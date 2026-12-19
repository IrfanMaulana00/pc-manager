//! Penganalisis ruang disk: ukuran tiap folder (dipindai paralel), file terbesar,
//! dan saran penghematan (hibernasi, komponen Windows, node_modules, cache developer).
//!
//! Hasil pindai disimpan sebagai peta "folder → ukuran" untuk folder ≥ DIR_CACHE_MIN,
//! jadi masuk ke subfolder terasa instan. Folder yang lebih kecil dihitung ulang
//! saat dibuka (cepat karena kecil).

use std::collections::HashMap;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::win;

const MB: u64 = 1024 * 1024;
const DIR_CACHE_MIN: u64 = 8 * MB;
const BIG_FILE_MIN: u64 = 100 * MB;
const BIG_FILE_KEEP: usize = 40;
/// File cloud (OneDrive dll.) yang belum diunduh: ukurannya bukan pemakaian disk.
const CLOUD_ATTRS: u32 = 0x0040_0000 | 0x0004_0000 | 0x0000_1000;

#[derive(Default)]
pub struct Cache {
    pub root: PathBuf,
    sizes: HashMap<PathBuf, (u64, u64)>,
    big: Vec<(PathBuf, u64)>,
    nm: (u64, u64),
    denied: u64,
    at: u64,
    elapsed_ms: u64,
    /// "mft" (baca MFT langsung) atau "walk" (telusuri folder).
    method: &'static str,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub files: u64,
    pub dir: bool,
    /// Folder sistem / folder utama pengguna: tidak bisa dihapus dari sini.
    pub protected: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Insight {
    /// hiberfil | winsxs | windows_old | downloads | node_modules | npm | yarn | pip | gradle | cargo | nuget | docker
    pub id: String,
    pub path: String,
    pub size: u64,
    pub count: u64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub root: String,
    pub size: u64,
    pub files: u64,
    pub denied: u64,
    pub scanned_at: u64,
    pub elapsed_ms: u64,
    pub method: String,
    pub big: Vec<Entry>,
    pub insights: Vec<Insight>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub files: u64,
    pub bytes: u64,
    /// node_modules yang sudah terhitung sejauh ini.
    pub nm_size: u64,
    pub nm_count: u64,
    /// Folder level 1 (dan file besar di root) dengan ukuran sementara, terbesar dulu.
    pub top: Vec<Partial>,
}

#[derive(Default)]
struct Local {
    sizes: HashMap<PathBuf, (u64, u64)>,
    big: Vec<(PathBuf, u64)>,
    nm: (u64, u64),
    denied: u64,
}

impl Local {
    fn push_big(&mut self, p: PathBuf, s: u64) {
        self.big.push((p, s));
        if self.big.len() > BIG_FILE_KEEP * 4 {
            prune_big(&mut self.big);
        }
    }
}

fn prune_big(v: &mut Vec<(PathBuf, u64)>) {
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v.truncate(BIG_FILE_KEEP);
}

fn file_size(m: &std::fs::Metadata) -> u64 {
    if m.file_attributes() & CLOUD_ATTRS != 0 { 0 } else { m.len() }
}

fn is_nm(name: &std::ffi::OsStr) -> bool {
    name.eq_ignore_ascii_case("node_modules")
}

/// Ukuran rekursif sebuah folder tanpa mengikuti symlink/junction.
fn walk(dir: &Path, in_nm: bool, out: &mut Local) -> (u64, u64) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        out.denied += 1;
        return (0, 0);
    };
    let (mut size, mut files) = (0u64, 0u64);
    let (mut own_size, mut own_files) = (0u64, 0u64);
    for e in rd.flatten() {
        // Di Windows, metadata DirEntry berasal dari data FindNextFile: tidak membuka file,
        // jadi file yang terkunci (pagefile.sys, dll.) tetap terbaca ukurannya.
        let Ok(m) = e.metadata() else { continue };
        let ft = m.file_type();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            let p = e.path();
            let nm = !in_nm && is_nm(&e.file_name());
            let (s, f) = walk(&p, in_nm || nm, out);
            if nm {
                out.nm.0 += s;
                out.nm.1 += 1;
            }
            if s >= DIR_CACHE_MIN {
                out.sizes.insert(p, (s, f));
            }
            size += s;
            files += f;
        } else {
            let s = file_size(&m);
            own_size += s;
            own_files += 1;
            if s >= BIG_FILE_MIN {
                out.push_big(e.path(), s);
            }
        }
    }
    (size + own_size, files + own_files)
}

/// Satu folder yang ditemukan saat memindai. Indeks anak selalu lebih besar dari induknya,
/// jadi total rekursif cukup dihitung dengan satu putaran dari belakang.
struct Node {
    parent: u32,
    /// Indeks folder level 1 (anak langsung root) yang menaungi folder ini.
    top: u32,
    name: std::ffi::OsString,
    own: (u64, u64),
}

#[derive(Default)]
struct Shared {
    nodes: Vec<Node>,
    /// Tumpukan pekerjaan: (indeks node, path lengkap).
    stack: Vec<(u32, PathBuf, bool)>,
    /// Folder yang sudah masuk tumpukan tapi belum selesai dibaca.
    pending: usize,
    /// Per folder level 1: ukuran yang sudah terhitung & jumlah folder yang belum selesai.
    top_live: HashMap<u32, (u64, u64, usize)>,
}

/// Ukuran sementara folder level 1 selama pemindaian (untuk ditampilkan langsung).
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Partial {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub files: u64,
    pub dir: bool,
    pub done: bool,
}

const ROOT: u32 = 0;
const NONE: u32 = u32::MAX;

/// Pindai `root`. Setiap folder adalah satu pekerjaan di tumpukan bersama, jadi semua thread
/// tetap sibuk sampai akhir (folder raksasa seperti profil pengguna tidak jatuh ke satu thread).
pub fn scan(root: &Path, cancel: &AtomicBool, progress: impl Fn(Progress)) -> Cache {
    let started = Instant::now();
    let files = AtomicU64::new(0);
    let bytes = AtomicU64::new(0);
    let nm_size = AtomicU64::new(0);
    let nm_count = AtomicU64::new(0);
    let denied = AtomicU64::new(0);
    let root_files: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

    let shared = Mutex::new(Shared {
        nodes: vec![Node { parent: NONE, top: NONE, name: Default::default(), own: (0, 0) }],
        stack: vec![(ROOT, root.to_path_buf(), false)],
        pending: 1,
        ..Default::default()
    });
    let locals: Mutex<Vec<Local>> = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
    let done = AtomicUsize::new(0);

    std::thread::scope(|sc| {
        for _ in 0..workers {
            sc.spawn(|| {
                // CPU sedikit di bawah normal supaya aplikasi lain tetap lancar. Prioritas I/O
                // dibiarkan normal: mode "background" Windows membuat baca disk sangat lambat.
                win::below_normal_thread();
                let mut loc = Local::default();
                let mut subdirs: Vec<(std::ffi::OsString, PathBuf, bool)> = Vec::new();
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let job = {
                        let mut sh = shared.lock().unwrap();
                        match sh.stack.pop() {
                            Some(j) => Some(j),
                            None if sh.pending == 0 => break,
                            None => None,
                        }
                    };
                    let Some((idx, dir, in_nm)) = job else {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    subdirs.clear();
                    let (mut size, mut count) = (0u64, 0u64);
                    match std::fs::read_dir(&dir) {
                        Ok(rd) => {
                            for e in rd.flatten() {
                                let Ok(m) = e.metadata() else { continue };
                                let ft = m.file_type();
                                if ft.is_symlink() {
                                    continue;
                                }
                                if ft.is_dir() {
                                    let name = e.file_name();
                                    let nm = in_nm || is_nm(&name);
                                    if !in_nm && nm {
                                        nm_count.fetch_add(1, Ordering::Relaxed);
                                    }
                                    subdirs.push((name, e.path(), nm));
                                } else {
                                    let s = file_size(&m);
                                    size += s;
                                    count += 1;
                                    if s >= BIG_FILE_MIN {
                                        loc.push_big(e.path(), s);
                                    }
                                    if idx == ROOT && s >= MB {
                                        root_files.lock().unwrap().push((e.file_name().to_string_lossy().into_owned(), s));
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            denied.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    files.fetch_add(count, Ordering::Relaxed);
                    bytes.fetch_add(size, Ordering::Relaxed);
                    if in_nm {
                        nm_size.fetch_add(size, Ordering::Relaxed);
                    }

                    let mut sh = shared.lock().unwrap();
                    sh.nodes[idx as usize].own = (size, count);
                    let top = sh.nodes[idx as usize].top;
                    for (name, path, nm) in subdirs.drain(..) {
                        let child = sh.nodes.len() as u32;
                        let child_top = if idx == ROOT { child } else { top };
                        sh.nodes.push(Node { parent: idx, top: child_top, name, own: (0, 0) });
                        sh.stack.push((child, path, nm));
                        sh.pending += 1;
                        sh.top_live.entry(child_top).or_default().2 += 1;
                    }
                    if top != NONE {
                        let t = sh.top_live.entry(top).or_default();
                        t.0 += size;
                        t.1 += count;
                        t.2 -= 1;
                    }
                    sh.pending -= 1;
                }
                locals.lock().unwrap().push(loc);
                done.fetch_add(1, Ordering::Relaxed);
            });
        }
        while done.load(Ordering::Relaxed) < workers {
            let top = {
                let sh = shared.lock().unwrap();
                let mut v: Vec<Partial> = sh
                    .top_live
                    .iter()
                    .map(|(&i, &(size, files, left))| {
                        let name = sh.nodes[i as usize].name.to_string_lossy().into_owned();
                        Partial { path: root.join(&name).to_string_lossy().into_owned(), name, size, files, dir: true, done: left == 0 }
                    })
                    .collect();
                v.extend(root_files.lock().unwrap().iter().map(|(n, s)| Partial {
                    name: n.clone(),
                    path: root.join(n).to_string_lossy().into_owned(),
                    size: *s,
                    files: 1,
                    dir: false,
                    done: true,
                }));
                v.sort_by(|a, b| b.size.cmp(&a.size));
                v.truncate(40);
                v
            };
            progress(Progress {
                files: files.load(Ordering::Relaxed),
                bytes: bytes.load(Ordering::Relaxed),
                nm_size: nm_size.load(Ordering::Relaxed),
                nm_count: nm_count.load(Ordering::Relaxed),
                top,
            });
            std::thread::sleep(Duration::from_millis(300));
        }
    });

    let sh = shared.into_inner().unwrap();
    let mut cache = Cache { root: root.to_path_buf(), method: "walk", ..Default::default() };
    for loc in locals.into_inner().unwrap() {
        cache.big.extend(loc.big);
    }
    cache.nm = (nm_size.load(Ordering::Relaxed), nm_count.load(Ordering::Relaxed));
    cache.denied = denied.load(Ordering::Relaxed);

    // Total rekursif: anak selalu setelah induknya, jadi jumlahkan dari belakang.
    let n = sh.nodes.len();
    let mut tot: Vec<(u64, u64)> = sh.nodes.iter().map(|x| x.own).collect();
    for i in (1..n).rev() {
        let p = sh.nodes[i].parent as usize;
        tot[p].0 += tot[i].0;
        tot[p].1 += tot[i].1;
    }
    // Simpan folder besar (dan semua folder level 1) dengan path lengkapnya.
    let mut names: Vec<&std::ffi::OsStr> = Vec::new();
    for i in 1..n {
        if tot[i].0 < DIR_CACHE_MIN && sh.nodes[i].parent != ROOT {
            continue;
        }
        names.clear();
        let mut j = i;
        while j != ROOT as usize {
            names.push(&sh.nodes[j].name);
            j = sh.nodes[j].parent as usize;
        }
        let mut path = root.to_path_buf();
        for nm in names.iter().rev() {
            path.push(nm);
        }
        cache.sizes.insert(path, tot[i]);
    }
    cache.sizes.insert(root.to_path_buf(), tot[0]);
    prune_big(&mut cache.big);
    cache.at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    cache.elapsed_ms = started.elapsed().as_millis() as u64;
    cache
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Pindai lewat MFT (butuh Admin + NTFS + root drive). Hasilnya sama bentuknya dengan `scan`.
/// Bedanya: folder yang biasanya "akses ditolak" ikut terhitung, dan hardlink (mis. WinSxS ↔
/// System32) dihitung sekali, jadi angkanya lebih dekat ke pemakaian disk sebenarnya.
pub fn scan_mft(root: &Path, cancel: &AtomicBool, progress: impl Fn(Progress)) -> Result<Cache, String> {
    use crate::mft::{F_CLOUD, F_DIR, F_USED, NONE, ROOT};
    let started = Instant::now();
    let mut last = Instant::now();
    let m = crate::mft::read(root, cancel, BIG_FILE_MIN, |files, bytes| {
        if last.elapsed() >= Duration::from_millis(200) {
            last = Instant::now();
            progress(Progress { files, bytes, nm_size: 0, nm_count: 0, top: Vec::new() });
        }
    })?;
    let n = m.parent.len();
    let r = ROOT as usize;
    if r >= n || m.flags[r] & F_DIR == 0 {
        return Err("ERR_MFT_READ".into());
    }
    let is_dir = |i: usize| m.flags[i] & (F_DIR | F_USED) == (F_DIR | F_USED);

    // Folder diberi indeks rapat supaya array total tidak sebesar jumlah record.
    let mut dix = vec![NONE; n];
    let mut dirs: Vec<u32> = Vec::new();
    for i in 0..n {
        if is_dir(i) {
            dix[i] = dirs.len() as u32;
            dirs.push(i as u32);
        }
    }
    // Rantai induk sampai root? (record yatim / metadata rusak diabaikan)
    let mut reach = vec![0u8; dirs.len()]; // 0 = belum dicek, 1 = ya, 2 = tidak
    let mut chain: Vec<usize> = Vec::new();
    for d in 0..dirs.len() {
        if reach[d] != 0 {
            continue;
        }
        chain.clear();
        let mut cur = dirs[d] as usize;
        let ok = loop {
            if cur == r {
                break true;
            }
            let di = dix[cur];
            if di == NONE || chain.len() > 512 {
                break false;
            }
            if reach[di as usize] != 0 {
                break reach[di as usize] == 1;
            }
            chain.push(di as usize);
            let p = m.parent[cur];
            if p == NONE || p as usize >= n {
                break false;
            }
            cur = p as usize;
        };
        for &c in &chain {
            reach[c] = if ok { 1 } else { 2 };
        }
    }
    reach[dix[r] as usize] = 1;

    // Ukuran & jumlah file langsung per folder.
    let mut tot = vec![(0u64, 0u64); dirs.len()];
    let mut big: Vec<(usize, u64)> = Vec::new();
    for i in 0..n {
        if m.flags[i] & F_USED == 0 || m.flags[i] & F_DIR != 0 {
            continue;
        }
        let p = m.parent[i];
        if p == NONE || p as usize >= n || dix[p as usize] == NONE || reach[dix[p as usize] as usize] != 1 {
            continue;
        }
        let s = if m.flags[i] & F_CLOUD != 0 { 0 } else { m.size[i] };
        let t = &mut tot[dix[p as usize] as usize];
        t.0 += s;
        t.1 += 1;
        if s >= BIG_FILE_MIN && m.name[i] != NONE {
            big.push((i, s));
        }
    }
    // Jadikan rekursif: tambahkan isi tiap folder ke semua leluhurnya.
    let own = tot.clone();
    for d in 0..dirs.len() {
        if reach[d] != 1 || dirs[d] as usize == r || own[d] == (0, 0) {
            continue;
        }
        let mut cur = m.parent[dirs[d] as usize] as usize;
        for _ in 0..512 {
            let t = &mut tot[dix[cur] as usize];
            t.0 += own[d].0;
            t.1 += own[d].1;
            if cur == r {
                break;
            }
            cur = m.parent[cur] as usize;
        }
    }

    let name_of = |i: usize| (m.name[i] != NONE).then(|| m.names[m.name[i] as usize].as_str());
    let path_of = |mut i: usize| -> Option<PathBuf> {
        let mut parts: Vec<&str> = Vec::new();
        while i != r {
            parts.push(name_of(i)?);
            i = m.parent[i] as usize;
            if parts.len() > 512 {
                return None;
            }
        }
        let mut p = root.to_path_buf();
        for s in parts.iter().rev() {
            p.push(s);
        }
        Some(p)
    };

    let mut cache = Cache { root: root.to_path_buf(), method: "mft", ..Default::default() };
    for d in 0..dirs.len() {
        let i = dirs[d] as usize;
        if reach[d] != 1 || i == r {
            continue;
        }
        let top = m.parent[i] == ROOT;
        if tot[d].0 >= DIR_CACHE_MIN || top {
            if let Some(p) = path_of(i) {
                cache.sizes.insert(p, tot[d]);
            }
        }
        // node_modules terluar saja (yang tidak berada di dalam node_modules lain).
        if name_of(i).is_some_and(|s| s.eq_ignore_ascii_case("node_modules")) {
            let mut cur = m.parent[i] as usize;
            let mut nested = false;
            while cur != r && dix[cur] != NONE {
                if name_of(cur).is_some_and(|s| s.eq_ignore_ascii_case("node_modules")) {
                    nested = true;
                    break;
                }
                cur = m.parent[cur] as usize;
            }
            if !nested {
                cache.nm.0 += tot[d].0;
                cache.nm.1 += 1;
            }
        }
    }
    cache.sizes.insert(root.to_path_buf(), tot[dix[r] as usize]);
    big.sort_by(|a, b| b.1.cmp(&a.1));
    for (i, s) in big.into_iter().take(BIG_FILE_KEEP * 2) {
        if let (Some(dir), Some(nm)) = (path_of(m.parent[i] as usize), name_of(i)) {
            cache.big.push((dir.join(nm), s));
        }
    }
    prune_big(&mut cache.big);
    cache.at = now_ms();
    cache.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(cache)
}

/// Mode uji (`pc-manager.exe --mft-check C:\ hasil.json [folder...]`): bandingkan MFT dengan
/// penelusuran biasa untuk beberapa folder sampai ke tingkat file, tulis hasilnya ke JSON.
/// Dipakai untuk verifikasi karena MFT hanya bisa dibaca sebagai Admin.
pub fn mft_check(root: &Path, out: &Path, samples: &[PathBuf]) {
    use crate::mft::{F_CLOUD, F_DIR, F_LINKS, F_USED, NONE, ROOT};
    let cancel = AtomicBool::new(false);
    let t = Instant::now();
    let summary = match scan_mft(root, &cancel, |_| {}) {
        Err(e) => serde_json::json!({ "ok": false, "error": e, "admin": win::is_admin() }),
        Ok(c) => {
            let (size, files) = c.sizes.get(&c.root).copied().unwrap_or_default();
            serde_json::json!({ "ok": true, "size": size, "files": files, "nodeModules": c.nm, "cachedDirs": c.sizes.len() })
        }
    };
    let elapsed = t.elapsed().as_millis() as u64;

    // Diagnosis per file: baca MFT lagi dengan semua nama disimpan.
    let mut diag = Vec::new();
    if let Ok(m) = crate::mft::read(root, &cancel, 0, |_, _| {}) {
        let n = m.parent.len();
        let name_of = |i: usize| (m.name[i] != NONE).then(|| m.names[m.name[i] as usize].as_str());
        let path_of = |mut i: usize| -> Option<PathBuf> {
            let mut parts: Vec<&str> = Vec::new();
            while i != ROOT as usize {
                parts.push(name_of(i)?);
                i = m.parent[i] as usize;
                if parts.len() > 512 || i >= n {
                    return None;
                }
            }
            let mut p = root.to_path_buf();
            for s in parts.iter().rev() {
                p.push(s);
            }
            Some(p)
        };
        for sample in samples {
            let low = sample.to_string_lossy().to_lowercase();
            // path (huruf kecil) → (ukuran, flags) untuk semua file MFT di bawah folder sampel
            let mut mft_files: HashMap<String, (u64, u8, usize)> = HashMap::new();
            for i in 0..n {
                let f = m.flags[i];
                if f & F_USED == 0 || f & F_DIR != 0 || m.parent[i] == NONE {
                    continue;
                }
                if let Some(p) = path_of(i) {
                    let pl = p.to_string_lossy().to_lowercase();
                    if pl.starts_with(&low) {
                        mft_files.insert(pl, (if f & F_CLOUD != 0 { 0 } else { m.size[i] }, f, i));
                    }
                }
            }
            // Telusuri biasa: daftar file + ukuran.
            let mut walk_files: Vec<(String, u64)> = Vec::new();
            let mut stack = vec![sample.clone()];
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    let Ok(md) = e.metadata() else { continue };
                    if md.file_type().is_symlink() {
                        continue;
                    }
                    if md.is_dir() {
                        stack.push(e.path());
                    } else {
                        walk_files.push((e.path().to_string_lossy().to_lowercase(), file_size(&md)));
                    }
                }
            }
            let (mut missing, mut missing_b, mut linked, mut linked_b, mut diff, mut diff_b) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
            let mut examples = Vec::new();
            let mut dump_idx: Vec<usize> = Vec::new();
            let mut by_dir: HashMap<String, u64> = HashMap::new();
            for (p, ws) in &walk_files {
                match mft_files.get(p) {
                    None => {
                        // Tidak ada di bawah folder ini menurut MFT: biasanya hardlink yang "induk
                        // utamanya" di folder lain.
                        missing += 1;
                        missing_b += ws;
                        let sub = p[low.len()..].trim_start_matches('\\').split('\\').next().unwrap_or("").to_string();
                        *by_dir.entry(sub).or_default() += ws;
                        if examples.len() < 15 {
                            examples.push(serde_json::json!({ "path": p, "walk": ws, "mft": null }));
                        }
                    }
                    Some(&(ms, f, idx)) => {
                        if f & F_LINKS != 0 {
                            linked += 1;
                            linked_b += ws;
                        }
                        if ms != *ws {
                            diff += 1;
                            diff_b += ws.abs_diff(ms);
                            if dump_idx.len() < 4 && (dump_idx.is_empty() || ws > &1_000_000) {
                                dump_idx.push(idx);
                            }
                            if examples.len() < 30 {
                                examples.push(serde_json::json!({ "path": p, "walk": ws, "mft": ms, "links": f & F_LINKS != 0 }));
                            }
                        }
                    }
                }
            }
            let mut by_dir: Vec<_> = by_dir.into_iter().collect();
            by_dir.sort_by(|a, b| b.1.cmp(&a.1));
            by_dir.truncate(10);
            diag.push(serde_json::json!({
                "path": sample,
                "walkFiles": walk_files.len(), "walkBytes": walk_files.iter().map(|x| x.1).sum::<u64>(),
                "mftFiles": mft_files.len(), "mftBytes": mft_files.values().map(|x| x.0).sum::<u64>(),
                "missingInMft": missing, "missingBytes": missing_b,
                "hardlinkedFound": linked, "hardlinkedBytes": linked_b,
                "sizeDiff": diff, "sizeDiffBytes": diff_b,
                "missingBySubdir": by_dir, "examples": examples, "dump": crate::mft::dump(root, &dump_idx),
            }));
        }
    }
    let json = serde_json::json!({ "elapsedMs": elapsed, "summary": summary, "diag": diag });
    let _ = std::fs::write(out, serde_json::to_string_pretty(&json).unwrap_or_default());
}

fn entry(p: &Path, size: u64, files: u64, dir: bool) -> Entry {
    Entry {
        name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned()),
        path: p.to_string_lossy().into_owned(),
        size,
        files,
        dir,
        protected: protected(p),
    }
}

/// Isi folder `path`, diurutkan dari yang terbesar.
pub fn list(cache: Option<&Cache>, path: &Path) -> Result<Vec<Entry>, String> {
    let rd = std::fs::read_dir(path).map_err(|_| "ERR_ACCESS".to_string())?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Ok(m) = e.metadata() else { continue };
        let ft = m.file_type();
        if ft.is_symlink() {
            continue;
        }
        let p = e.path();
        if ft.is_dir() {
            let (s, f) = match cache.and_then(|c| c.sizes.get(&p)) {
                Some(v) => *v,
                None => walk(&p, false, &mut Local::default()),
            };
            out.push(entry(&p, s, f, true));
        } else {
            out.push(entry(&p, file_size(&m), 1, false));
        }
    }
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out.truncate(400);
    Ok(out)
}

fn env(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

fn insights(c: &Cache) -> Vec<Insight> {
    let mut v = Vec::new();
    let mut add = |id: &str, p: PathBuf, size: u64, count: u64, min: u64| {
        if size >= min {
            v.push(Insight { id: id.into(), path: p.to_string_lossy().into_owned(), size, count });
        }
    };
    let sized = |p: &Path| c.sizes.get(p).map(|s| s.0).unwrap_or(0);
    let sys_root = env("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let sys_drive = sys_root.ancestors().last().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(r"C:\"));

    if c.root == sys_drive {
        let hib = sys_drive.join("hiberfil.sys");
        let hib_size = std::fs::read_dir(&sys_drive)
            .ok()
            .and_then(|rd| rd.flatten().find(|e| e.file_name().eq_ignore_ascii_case("hiberfil.sys")))
            .and_then(|e| e.metadata().ok())
            .map(|m| m.len())
            .unwrap_or(0);
        add("hiberfil", hib, hib_size, 0, 512 * MB);
        let winsxs = sys_root.join("WinSxS");
        add("winsxs", winsxs.clone(), sized(&winsxs), 0, 4 * 1024 * MB);
        let old = sys_drive.join("Windows.old");
        add("windows_old", old.clone(), sized(&old), 0, 100 * MB);
    }
    if let Some(home) = env("USERPROFILE") {
        let dl = home.join("Downloads");
        add("downloads", dl.clone(), sized(&dl), 0, 1024 * MB);
    }
    if c.nm.1 > 0 {
        add("node_modules", c.root.clone(), c.nm.0, c.nm.1, 500 * MB);
    }
    let local = env("LOCALAPPDATA");
    let home = env("USERPROFILE");
    let caches: [(&str, Option<PathBuf>); 7] = [
        ("npm", local.as_ref().map(|l| l.join("npm-cache"))),
        ("yarn", local.as_ref().map(|l| l.join(r"Yarn\Cache"))),
        ("pip", local.as_ref().map(|l| l.join(r"pip\Cache"))),
        ("gradle", home.as_ref().map(|h| h.join(r".gradle\caches"))),
        ("cargo", home.as_ref().map(|h| h.join(r".cargo\registry"))),
        ("nuget", home.as_ref().map(|h| h.join(r".nuget\packages"))),
        ("docker", local.as_ref().map(|l| l.join("Docker"))),
    ];
    for (id, p) in caches {
        if let Some(p) = p {
            let s = sized(&p);
            add(id, p, s, 0, 300 * MB);
        }
    }
    v.sort_by(|a, b| b.size.cmp(&a.size));
    v
}

pub fn summary(c: &Cache) -> Summary {
    let (size, files) = c.sizes.get(&c.root).copied().unwrap_or_default();
    Summary {
        root: c.root.to_string_lossy().into_owned(),
        size,
        files,
        denied: c.denied,
        scanned_at: c.at,
        elapsed_ms: c.elapsed_ms,
        method: c.method.to_string(),
        big: c.big.iter().filter(|(p, _)| p.exists()).map(|(p, s)| entry(p, *s, 1, false)).collect(),
        insights: insights(c),
    }
}

/// Folder/file yang tidak boleh dihapus dari penganalisis.
fn protected(p: &Path) -> bool {
    if p.parent().is_none() || p.components().count() <= 1 {
        return true;
    }
    let lower = p.to_string_lossy().to_lowercase();
    let starts = |var: &str| env(var).is_some_and(|v| lower.starts_with(&v.to_string_lossy().to_lowercase()));
    if starts("SystemRoot") || starts("ProgramFiles") || starts("ProgramFiles(x86)") || starts("ProgramData") {
        return true;
    }
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ["pagefile.sys", "hiberfil.sys", "swapfile.sys", "dumpstack.log", "system volume information", "$recycle.bin", "users"]
        .contains(&name.as_str())
    {
        return true;
    }
    // Metadata NTFS di root ($MFT, $Extend, $Secure, …) yang terlihat lewat pemindaian MFT.
    let at_root = p.parent().is_some_and(|q| q.parent().is_none());
    if at_root && name.starts_with('$') {
        return true;
    }
    if let Some(home) = env("USERPROFILE") {
        let keep = ["", "Desktop", "Documents", "Downloads", "Pictures", "Videos", "Music", "AppData", "OneDrive"];
        if keep.iter().any(|k| if k.is_empty() { p == home } else { p == home.join(k) }) {
            return true;
        }
    }
    false
}

/// Pindahkan ke Recycle Bin, lalu kurangi ukurannya dari semua folder induk di cache.
pub fn delete(cache: Option<&mut Cache>, path: &Path) -> Result<u64, String> {
    if protected(path) {
        return Err("ERR_PROTECTED".into());
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| "ERR_NOT_FOUND".to_string())?;
    let (size, files) = if meta.is_dir() {
        cache
            .as_ref()
            .and_then(|c| c.sizes.get(path).copied())
            .unwrap_or_else(|| walk(path, false, &mut Local::default()))
    } else {
        (meta.len(), 1)
    };
    if !win::recycle(path) {
        return Err("ERR_DELETE".into());
    }
    if let Some(c) = cache {
        c.sizes.retain(|k, _| !k.starts_with(path));
        c.big.retain(|(k, _)| !k.starts_with(path));
        for a in path.ancestors().skip(1) {
            if let Some(v) = c.sizes.get_mut(a) {
                v.0 = v.0.saturating_sub(size);
                v.1 = v.1.saturating_sub(files);
            }
        }
    }
    Ok(size)
}

/// Matikan hibernasi (menghapus hiberfil.sys). Butuh Admin.
pub fn hibernate_off() -> Result<(), String> {
    if !win::is_admin() {
        return Err("ERR_NEED_ADMIN_ACTION".into());
    }
    let ok = win::hidden_command("powercfg.exe").args(["/hibernate", "off"]).status().is_ok_and(|s| s.success());
    if ok { Ok(()) } else { Err("ERR_ACTION".into()) }
}

/// Bersihkan komponen Windows lama di WinSxS (DISM). Butuh Admin, bisa 5–15 menit.
pub fn component_cleanup() -> Result<(), String> {
    if !win::is_admin() {
        return Err("ERR_NEED_ADMIN_ACTION".into());
    }
    let ok = win::hidden_command("dism.exe")
        .args(["/Online", "/Cleanup-Image", "/StartComponentCleanup", "/Quiet"])
        .status()
        .is_ok_and(|s| s.success());
    if ok { Ok(()) } else { Err("ERR_ACTION".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pemindaian paralel harus menghasilkan total yang sama dengan penghitungan rekursif biasa.
    #[test]
    fn scan_matches_walk() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let cache = scan(&root, &AtomicBool::new(false), |_| {});
        let expect = walk(&root, false, &mut Local::default());
        assert_eq!(cache.sizes.get(&root).copied(), Some(expect));
        assert!(expect.1 > 5, "folder uji harus berisi beberapa file");
        let listed = list(Some(&cache), &root).unwrap();
        assert_eq!(listed.iter().map(|e| e.size).sum::<u64>(), expect.0);
    }
}
