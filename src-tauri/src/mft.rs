//! Pemindai kilat: baca Master File Table (MFT) NTFS langsung dari volume (`\\.\C:`).
//!
//! Satu record MFT (biasanya 1 KB) berisi nama, folder induk, dan ukuran sebuah file, jadi
//! seluruh drive cukup dibaca sebagai satu file besar yang berurutan: beberapa detik, bukan
//! menit seperti menelusuri jutaan folder satu per satu. Butuh hak Administrator.
//!
//! Format yang dipakai (semua little-endian):
//! - Boot sector: "NTFS    " di offset 3, byte/sektor @0x0B, sektor/cluster @0x0D,
//!   LCN awal $MFT @0x30, ukuran record @0x40.
//! - Record: "FILE", update sequence array (fixup per 512 byte), flag @0x16 (1 = dipakai,
//!   2 = folder), base record @0x20 (bukan 0 = record lanjutan), atribut mulai @0x14.
//! - Atribut: $STANDARD_INFORMATION (0x10), $ATTRIBUTE_LIST (0x20), $FILE_NAME (0x30),
//!   $DATA (0x80, tanpa nama = isi file).

use std::fs::File;
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Nomor record folder root di setiap volume NTFS.
pub const ROOT: u32 = 5;
pub const NONE: u32 = u32::MAX;

pub const F_DIR: u8 = 1;
pub const F_CLOUD: u8 = 2;
pub const F_USED: u8 = 4;
/// File punya lebih dari satu nama (hardlink).
pub const F_LINKS: u8 = 8;

const CHUNK: usize = 4 * 1024 * 1024;
const REF_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
/// File cloud (OneDrive dll.) yang belum diunduh: ukurannya bukan pemakaian disk.
/// Sengaja TANPA 0x40000 (RECALL_ON_OPEN): di $STANDARD_INFORMATION bit itu juga berarti
/// "punya extended attribute", yang dimiliki semua file aplikasi Store (WindowsApps).
const CLOUD_ATTRS: u32 = 0x0040_0000 | 0x0000_1000;

/// Isi MFT dalam bentuk kolom (hemat memori untuk jutaan record).
pub struct Mft {
    pub parent: Vec<u32>,
    pub size: Vec<u64>,
    pub flags: Vec<u8>,
    /// Indeks ke `names`, atau NONE. Nama hanya disimpan untuk folder dan file besar.
    pub name: Vec<u32>,
    pub names: Vec<String>,
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// Kembalikan 2 byte terakhir tiap blok 512 byte yang ditimpa NTFS saat menulis.
fn fixup(r: &mut [u8]) -> bool {
    let (Some(off), Some(cnt)) = (u16_at(r, 4), u16_at(r, 6)) else { return false };
    let (off, cnt) = (off as usize, cnt as usize);
    if cnt < 2 || off + cnt * 2 > r.len() {
        return false;
    }
    let usn = [r[off], r[off + 1]];
    for i in 1..cnt {
        let end = i * 512;
        if end > r.len() {
            return false;
        }
        if r[end - 2..end] != usn {
            return false;
        }
        r[end - 2] = r[off + i * 2];
        r[end - 1] = r[off + i * 2 + 1];
    }
    true
}

/// Data run sebuah atribut non-resident: daftar (LCN awal, jumlah cluster); LCN None = sparse.
fn data_runs(b: &[u8]) -> Vec<(Option<u64>, u64)> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut lcn: i64 = 0;
    while let Some(&h) = b.get(i) {
        if h == 0 {
            break;
        }
        let (ln, on) = ((h & 0x0F) as usize, (h >> 4) as usize);
        i += 1;
        let Some(lb) = b.get(i..i + ln) else { break };
        let len = lb.iter().rev().fold(0u64, |a, &x| (a << 8) | x as u64);
        i += ln;
        if on == 0 {
            out.push((None, len));
            continue;
        }
        let Some(ob) = b.get(i..i + on) else { break };
        let mut delta = ob.iter().rev().fold(0i64, |a, &x| (a << 8) | x as i64);
        if ob[on - 1] & 0x80 != 0 {
            delta -= 1i64 << (on * 8); // angka bertanda
        }
        i += on;
        lcn += delta;
        out.push((Some(lcn as u64), len));
    }
    out
}

/// Hasil membaca satu record.
#[derive(Default)]
struct Rec {
    dir: bool,
    links: u16,
    base: Option<u32>,
    parent: Option<u32>,
    /// Posisi & panjang (karakter) nama UTF-16 di dalam buffer record.
    name: Option<(usize, usize, u8)>,
    data: Option<u64>,
    attrs: u32,
    attr_list: bool,
    /// $DATA tanpa nama dalam bentuk non-resident (untuk $MFT sendiri): (offset runlist, akhir atribut).
    runs: Option<(usize, usize)>,
}

fn parse(r: &[u8]) -> Option<Rec> {
    if r.get(0..4)? != b"FILE" {
        return None;
    }
    let flags = u16_at(r, 0x16)?;
    if flags & 1 == 0 {
        return None;
    }
    let mut rec = Rec { dir: flags & 2 != 0, links: u16_at(r, 0x12)?, ..Default::default() };
    let base = u64_at(r, 0x20)? & REF_MASK;
    if base != 0 {
        rec.base = Some(u32::try_from(base).ok()?);
    }
    let mut off = u16_at(r, 0x14)? as usize;
    while off + 16 <= r.len() {
        let ty = u32_at(r, off)?;
        if ty == 0xFFFF_FFFF {
            break;
        }
        let len = u32_at(r, off + 4)? as usize;
        if len < 16 || off + len > r.len() {
            break;
        }
        let nonres = r[off + 8] != 0;
        let unnamed = r[off + 9] == 0;
        match ty {
            0x10 if !nonres => {
                let v = off + u16_at(r, off + 0x14)? as usize;
                rec.attrs = u32_at(r, v + 0x20).unwrap_or(0);
            }
            0x20 => rec.attr_list = true,
            0x30 if !nonres => {
                let v = off + u16_at(r, off + 0x14)? as usize;
                let parent = u64_at(r, v)? & REF_MASK;
                let nl = *r.get(v + 0x40)? as usize;
                let ns = *r.get(v + 0x41)?;
                // Namespace 2 = nama pendek DOS (PROGRA~1): hanya dipakai kalau tidak ada yang lain.
                let better = match rec.name {
                    None => true,
                    Some((_, _, cur)) => cur == 2 && ns != 2,
                };
                if better && v + 0x42 + nl * 2 <= off + len {
                    rec.name = Some((v + 0x42, nl, ns));
                    rec.parent = u32::try_from(parent).ok();
                }
            }
            0x80 if unnamed => {
                if !nonres {
                    rec.data = Some(u32_at(r, off + 0x10)? as u64);
                } else if u64_at(r, off + 0x10)? == 0 {
                    // Ukuran asli hanya tercatat di potongan pertama (VCN 0).
                    rec.data = Some(u64_at(r, off + 0x30)?);
                    rec.runs = Some((off + u16_at(r, off + 0x20)? as usize, off + len));
                }
            }
            _ => {}
        }
        off += len;
    }
    Some(rec)
}

fn name_of(r: &[u8], pos: usize, chars: usize) -> String {
    let u: Vec<u16> = r[pos..pos + chars * 2].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&u)
}

/// `C:\` → `\\.\C:`. Hanya root drive yang bisa dibaca lewat MFT.
fn volume_path(root: &Path) -> Option<String> {
    let s = root.to_str()?;
    let b = s.as_bytes();
    let ok = (b.len() == 2 || (b.len() == 3 && (b[2] == b'\\' || b[2] == b'/'))) && b[0].is_ascii_alphabetic() && b[1] == b':';
    ok.then(|| format!(r"\\.\{}:", b[0] as char))
}

/// Baca seluruh MFT volume `root`. `progress(file, byte)` dipanggil tiap potongan 4 MB.
pub fn read(root: &Path, cancel: &AtomicBool, keep_name_min: u64, mut progress: impl FnMut(u64, u64)) -> Result<Mft, String> {
    let vol = volume_path(root).ok_or("ERR_MFT_ROOT")?;
    let f = File::open(&vol).map_err(|_| "ERR_MFT_ACCESS".to_string())?;

    // Baca 4 KB supaya tetap kelipatan sektor di disk 4Kn.
    let mut boot = vec![0u8; 4096];
    f.seek_read(&mut boot, 0).map_err(|_| "ERR_MFT_READ".to_string())?;
    if &boot[3..11] != b"NTFS    " {
        return Err("ERR_MFT_NOT_NTFS".into());
    }
    let bps = u16_at(&boot, 0x0B).unwrap_or(512) as u64;
    let spc_raw = boot[0x0D];
    let spc = if spc_raw > 0x80 { 1u64 << (256 - spc_raw as u32) } else { spc_raw as u64 };
    let cluster = bps * spc;
    let mft_lcn = u64_at(&boot, 0x30).unwrap_or(0);
    let cpr = boot[0x40] as i8;
    let rec_size = if cpr < 0 { 1u64 << (-(cpr as i32)) } else { cpr as u64 * cluster } as usize;
    if cluster == 0 || rec_size < 512 || rec_size > 65536 || bps == 0 {
        return Err("ERR_MFT_READ".into());
    }

    // Record 0 = $MFT sendiri: dari $DATA-nya kita tahu letak & ukuran seluruh MFT.
    let first_len = rec_size.max(bps as usize);
    let mut first = vec![0u8; first_len.div_ceil(bps as usize) * bps as usize];
    f.seek_read(&mut first, mft_lcn * cluster).map_err(|_| "ERR_MFT_READ".to_string())?;
    let r0 = &mut first[..rec_size];
    if !fixup(r0) {
        return Err("ERR_MFT_READ".into());
    }
    let rec0 = parse(r0).ok_or("ERR_MFT_READ")?;
    let (Some(mft_bytes), Some((rs, re))) = (rec0.data, rec0.runs) else { return Err("ERR_MFT_READ".into()) };
    let runs = data_runs(&r0[rs..re]);
    let n = (mft_bytes / rec_size as u64) as usize;
    if n < 16 || n > 200_000_000 {
        return Err("ERR_MFT_READ".into());
    }

    let mut m = Mft {
        parent: vec![NONE; n],
        size: vec![0; n],
        flags: vec![0; n],
        name: vec![NONE; n],
        names: Vec::new(),
    };
    let (mut files, mut bytes) = (0u64, 0u64);
    let chunk = (CHUNK / cluster as usize).max(1) * cluster as usize;
    let mut buf = vec![0u8; chunk];
    let mut vbyte: u64 = 0; // posisi di dalam $MFT (byte)
    'runs: for (lcn, clusters) in runs {
        let run_bytes = clusters * cluster;
        let Some(lcn) = lcn else {
            vbyte += run_bytes;
            continue;
        };
        let mut done = 0u64;
        while done < run_bytes {
            if cancel.load(Ordering::Relaxed) {
                return Err("ERR_CANCELLED".into());
            }
            let len = (run_bytes - done).min(chunk as u64) as usize;
            let b = &mut buf[..len];
            f.seek_read(b, lcn * cluster + done).map_err(|_| "ERR_MFT_READ".to_string())?;
            for k in 0..len / rec_size {
                let idx = ((vbyte + done) as usize + k * rec_size) / rec_size;
                if idx >= n {
                    break 'runs;
                }
                let r = &mut b[k * rec_size..(k + 1) * rec_size];
                if r[0..4] != *b"FILE" || !fixup(r) {
                    continue;
                }
                let Some(rec) = parse(r) else { continue };
                let target = rec.base.map(|x| x as usize).unwrap_or(idx);
                if target >= n {
                    continue;
                }
                if rec.base.is_none() {
                    m.flags[idx] |= F_USED;
                    if rec.dir {
                        m.flags[idx] |= F_DIR;
                    }
                    if rec.attrs & CLOUD_ATTRS != 0 {
                        m.flags[idx] |= F_CLOUD;
                    }
                    if rec.links > 1 {
                        m.flags[idx] |= F_LINKS;
                    }
                }
                if let Some(d) = rec.data {
                    m.size[target] = d;
                    if !rec.dir && m.flags[target] & F_CLOUD == 0 {
                        files += 1;
                        bytes += d;
                    }
                }
                if let (Some((pos, chars, _)), Some(p)) = (rec.name, rec.parent) {
                    if m.parent[target] == NONE {
                        m.parent[target] = p;
                        // Nama disimpan untuk folder, file besar, dan file yang ukurannya mungkin
                        // ada di record lanjutan (punya $ATTRIBUTE_LIST).
                        if rec.dir || rec.attr_list || rec.data.is_some_and(|d| d >= keep_name_min) || rec.base.is_some() {
                            m.name[target] = m.names.len() as u32;
                            m.names.push(name_of(r, pos, chars));
                        }
                    }
                }
            }
            done += len as u64;
            progress(files, bytes);
        }
        vbyte += run_bytes;
    }
    Ok(m)
}

/// Uraian mentah beberapa record (untuk diagnosis mode `--mft-check`): atribut, nama stream,
/// ukuran, tag reparse, dan isi $ATTRIBUTE_LIST. Record lanjutan ikut diuraikan.
pub fn dump(root: &Path, want: &[usize]) -> Vec<String> {
    let mut out = Vec::new();
    let Some(vol) = volume_path(root) else { return out };
    let Ok(f) = File::open(&vol) else { return out };
    let mut boot = vec![0u8; 4096];
    if f.seek_read(&mut boot, 0).is_err() {
        return out;
    }
    let bps = u16_at(&boot, 0x0B).unwrap_or(512) as u64;
    let spc_raw = boot[0x0D];
    let spc = if spc_raw > 0x80 { 1u64 << (256 - spc_raw as u32) } else { spc_raw as u64 };
    let cluster = bps * spc;
    let mft_lcn = u64_at(&boot, 0x30).unwrap_or(0);
    let cpr = boot[0x40] as i8;
    let rs = if cpr < 0 { 1u64 << (-(cpr as i32)) } else { cpr as u64 * cluster } as usize;
    let read_at = |disk: u64| -> Option<Vec<u8>> {
        // baca 1 cluster yang memuat record, lalu ambil record-nya
        let base = disk / cluster * cluster;
        let mut b = vec![0u8; cluster.max(rs as u64) as usize * 2];
        f.seek_read(&mut b, base).ok()?;
        let o = (disk - base) as usize;
        let mut r = b[o..o + rs].to_vec();
        fixup(&mut r).then_some(r)
    };
    let Some(r0) = read_at(mft_lcn * cluster) else { return out };
    let Some((s0, e0)) = parse(&r0).and_then(|x| x.runs) else { return out };
    let runs = data_runs(&r0[s0..e0]);
    let locate = |idx: usize| -> Option<u64> {
        let mut want = (idx * rs) as u64;
        for &(lcn, len) in &runs {
            let bytes = len * cluster;
            if want < bytes {
                return lcn.map(|l| l * cluster + want);
            }
            want -= bytes;
        }
        None
    };
    let mut queue: Vec<usize> = want.to_vec();
    let mut seen = std::collections::HashSet::new();
    while let Some(idx) = queue.pop() {
        if !seen.insert(idx) || seen.len() > 40 {
            continue;
        }
        let Some(r) = locate(idx).and_then(read_at) else {
            out.push(format!("#{idx}: tidak terbaca"));
            continue;
        };
        let mut line = format!(
            "#{idx}: flags={:#x} links={} base={} |",
            u16_at(&r, 0x16).unwrap_or(0),
            u16_at(&r, 0x12).unwrap_or(0),
            u64_at(&r, 0x20).unwrap_or(0) & REF_MASK
        );
        let mut off = u16_at(&r, 0x14).unwrap_or(0) as usize;
        while off + 16 <= r.len() {
            let ty = u32_at(&r, off).unwrap_or(0xFFFF_FFFF);
            if ty == 0xFFFF_FFFF {
                break;
            }
            let len = u32_at(&r, off + 4).unwrap_or(0) as usize;
            if len < 16 || off + len > r.len() {
                break;
            }
            let nonres = r[off + 8] != 0;
            let nl = r[off + 9] as usize;
            let no = u16_at(&r, off + 10).unwrap_or(0) as usize;
            let aflags = u16_at(&r, off + 12).unwrap_or(0);
            let name = if nl > 0 && off + no + nl * 2 <= r.len() { name_of(&r, off + no, nl) } else { String::new() };
            line += &format!(" {ty:#x}");
            if !name.is_empty() {
                line += &format!(":{name}");
            }
            if nonres {
                line += &format!(
                    "[nr vcn0={} size={} alloc={} f={aflags:#x}]",
                    u64_at(&r, off + 0x10).unwrap_or(0),
                    u64_at(&r, off + 0x30).unwrap_or(0),
                    u64_at(&r, off + 0x28).unwrap_or(0)
                );
            } else {
                let vl = u32_at(&r, off + 0x10).unwrap_or(0) as usize;
                let v = off + u16_at(&r, off + 0x14).unwrap_or(0) as usize;
                line += &format!("[res len={vl} f={aflags:#x}]");
                if ty == 0xC0 {
                    line += &format!("{{tag={:#x}}}", u32_at(&r, v).unwrap_or(0));
                }
                if ty == 0x30 {
                    line += &format!("{{ns={} {}}}", r.get(v + 0x41).copied().unwrap_or(9), name_of(&r, v + 0x42, r.get(v + 0x40).copied().unwrap_or(0) as usize));
                }
                if ty == 0x20 {
                    // entri: type, panjang, nama, vcn, record
                    let mut e = v;
                    line += "{";
                    while e + 0x1A <= v + vl {
                        let et = u32_at(&r, e).unwrap_or(0);
                        let el = u16_at(&r, e + 4).unwrap_or(0) as usize;
                        let rec = (u64_at(&r, e + 0x10).unwrap_or(0) & REF_MASK) as usize;
                        line += &format!("{et:#x}@{rec} ");
                        if rec != idx {
                            queue.push(rec);
                        }
                        if el == 0 {
                            break;
                        }
                        e += el;
                    }
                    line += "}";
                }
            }
            off += len;
        }
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runlist_decoding() {
        // 0x21: 1 byte panjang, 2 byte offset. Run 1: 0x18 cluster di LCN 0x5634.
        // Run 2: 0x10 cluster, offset relatif -0x10 (0xF0 bertanda 1 byte) → LCN 0x5624.
        // Run 3: sparse 5 cluster.
        let rl = [0x21, 0x18, 0x34, 0x56, 0x11, 0x10, 0xF0, 0x01, 0x05, 0x00];
        assert_eq!(data_runs(&rl), vec![(Some(0x5634), 0x18), (Some(0x5624), 0x10), (None, 5)]);
    }

    #[test]
    fn volume_paths() {
        assert_eq!(volume_path(Path::new("C:\\")).as_deref(), Some(r"\\.\C:"));
        assert_eq!(volume_path(Path::new("d:")).as_deref(), Some(r"\\.\d:"));
        assert_eq!(volume_path(Path::new("C:\\Users")), None);
    }

    /// Record buatan: folder "src" (namespace Win32) di root, plus fixup.
    #[test]
    fn parse_synthetic_record() {
        let mut r = vec![0u8; 1024];
        r[0..4].copy_from_slice(b"FILE");
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes()); // offset USA
        r[6..8].copy_from_slice(&3u16.to_le_bytes()); // 1 USN + 2 sektor
        r[0x14..0x16].copy_from_slice(&0x38u16.to_le_bytes()); // atribut pertama
        r[0x16..0x18].copy_from_slice(&3u16.to_le_bytes()); // dipakai + folder
        // USA: USN = 0xABCD, nilai asli akhir sektor = 0x1111 dan 0x2222
        r[0x30..0x32].copy_from_slice(&0xABCDu16.to_le_bytes());
        r[0x32..0x34].copy_from_slice(&0x1111u16.to_le_bytes());
        r[0x34..0x36].copy_from_slice(&0x2222u16.to_le_bytes());
        r[510..512].copy_from_slice(&0xABCDu16.to_le_bytes());
        r[1022..1024].copy_from_slice(&0xABCDu16.to_le_bytes());
        // $FILE_NAME resident
        let a = 0x38;
        let name: Vec<u16> = "src".encode_utf16().collect();
        let vlen = 0x42 + name.len() * 2;
        let alen = (0x18 + vlen).next_multiple_of(8);
        r[a..a + 4].copy_from_slice(&0x30u32.to_le_bytes());
        r[a + 4..a + 8].copy_from_slice(&(alen as u32).to_le_bytes());
        r[a + 0x10..a + 0x14].copy_from_slice(&(vlen as u32).to_le_bytes());
        r[a + 0x14..a + 0x16].copy_from_slice(&0x18u16.to_le_bytes());
        let v = a + 0x18;
        r[v..v + 8].copy_from_slice(&(5u64 | (5u64 << 48)).to_le_bytes()); // induk = root (+ nomor urut)
        r[v + 0x40] = name.len() as u8;
        r[v + 0x41] = 1;
        for (i, c) in name.iter().enumerate() {
            r[v + 0x42 + i * 2..v + 0x44 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        r[a + alen..a + alen + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

        assert!(fixup(&mut r));
        assert_eq!(u16_at(&r, 510), Some(0x1111));
        assert_eq!(u16_at(&r, 1022), Some(0x2222));
        let rec = parse(&r).unwrap();
        assert!(rec.dir);
        assert_eq!(rec.base, None);
        assert_eq!(rec.parent, Some(5));
        let (pos, chars, ns) = rec.name.unwrap();
        assert_eq!((name_of(&r, pos, chars).as_str(), ns), ("src", 1));
    }
}
