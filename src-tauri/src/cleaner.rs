//! Pembersih file sementara & cache yang aman dihapus.
//! File yang sedang dipakai (terkunci) dilewati begitu saja.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::win;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub id: String,
    pub size: u64,
    pub files: u64,
    pub admin: bool,
    pub selected: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct CleanResult {
    pub freed: u64,
    pub deleted: u64,
    pub skipped: u64,
}

struct Def {
    id: &'static str,
    admin: bool,
    selected: bool,
    /// Hanya hapus file yang lebih tua dari ini (jam). Melindungi installer yang sedang berjalan.
    min_age_h: u64,
}

const DEFS: &[Def] = &[
    Def { id: "user_temp", admin: false, selected: true, min_age_h: 24 },
    Def { id: "win_temp", admin: true, selected: true, min_age_h: 24 },
    Def { id: "crash", admin: false, selected: true, min_age_h: 0 },
    Def { id: "shader", admin: false, selected: false, min_age_h: 0 },
    Def { id: "browser", admin: false, selected: false, min_age_h: 0 },
    Def { id: "wu", admin: true, selected: false, min_age_h: 0 },
    Def { id: "recycle", admin: false, selected: false, min_age_h: 0 },
];

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

fn paths_for(id: &str) -> Vec<PathBuf> {
    let local = env_path("LOCALAPPDATA");
    let windir = env_path("SystemRoot").unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let mut v = Vec::new();
    match id {
        "user_temp" => v.extend(env_path("TEMP")),
        "win_temp" => v.push(windir.join("Temp")),
        "crash" => {
            if let Some(l) = &local {
                v.push(l.join("CrashDumps"));
                v.push(l.join("Microsoft\\Windows\\WER\\ReportArchive"));
                v.push(l.join("Microsoft\\Windows\\WER\\ReportQueue"));
            }
        }
        "shader" => {
            if let Some(l) = &local {
                for p in ["D3DSCache", "NVIDIA\\DXCache", "NVIDIA\\GLCache", "AMD\\DxCache", "AMD\\GLCache"] {
                    v.push(l.join(p));
                }
            }
        }
        "browser" => {
            if let Some(l) = &local {
                for base in ["Google\\Chrome\\User Data", "Microsoft\\Edge\\User Data", "BraveSoftware\\Brave-Browser\\User Data"] {
                    let base = l.join(base);
                    v.push(base.join("ShaderCache"));
                    v.push(base.join("GrShaderCache"));
                    let Ok(rd) = std::fs::read_dir(&base) else { continue };
                    for e in rd.flatten() {
                        let p = e.path();
                        if p.join("Preferences").is_file() {
                            for c in ["Cache", "Code Cache", "GPUCache", "Service Worker\\CacheStorage"] {
                                v.push(p.join(c));
                            }
                        }
                    }
                }
            }
        }
        "wu" => v.push(windir.join("SoftwareDistribution\\Download")),
        _ => {}
    }
    v.into_iter().filter(|p| p.is_dir()).collect()
}

fn old_enough(meta: &std::fs::Metadata, min_age: Duration) -> bool {
    if min_age.is_zero() {
        return true;
    }
    meta.modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .is_some_and(|age| age >= min_age)
}

/// Telusuri folder tanpa mengikuti symlink/junction.
fn walk(dir: &Path, f: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        let p = e.path();
        if ft.is_dir() {
            walk(&p, f);
        } else {
            f(&p, &meta);
        }
    }
}

/// Hapus folder kosong di bawah `root` (tidak termasuk `root`).
fn prune_dirs(root: &Path) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            let p = e.path();
            prune_dirs(&p);
            let _ = std::fs::remove_dir(&p);
        }
    }
}

/// Pindai semua kategori secara paralel (folder cache bisa berisi puluhan ribu file).
pub fn scan() -> Vec<Target> {
    std::thread::scope(|sc| {
        let handles: Vec<_> = DEFS.iter().map(|d| sc.spawn(move || scan_one(d))).collect();
        handles.into_iter().zip(DEFS).map(|(h, d)| h.join().unwrap_or_else(|_| empty_target(d))).collect()
    })
}

fn empty_target(d: &Def) -> Target {
    Target { id: d.id.into(), size: 0, files: 0, admin: d.admin, selected: d.selected }
}

fn scan_one(d: &Def) -> Target {
    let mut t = empty_target(d);
    if d.id == "recycle" {
        (t.size, t.files) = win::recycle_bin();
        return t;
    }
    let min_age = Duration::from_secs(d.min_age_h * 3600);
    for root in paths_for(d.id) {
        walk(&root, &mut |_, m| {
            if old_enough(m, min_age) {
                t.size += m.len();
                t.files += 1;
            }
        });
    }
    t
}

pub fn clean(ids: &[String]) -> CleanResult {
    let mut r = CleanResult::default();
    for d in DEFS.iter().filter(|d| ids.iter().any(|i| i == d.id)) {
        if d.id == "recycle" {
            let (size, n) = win::recycle_bin();
            if win::empty_recycle_bin() {
                r.freed += size;
                r.deleted += n;
            }
            continue;
        }
        let min_age = Duration::from_secs(d.min_age_h * 3600);
        for root in paths_for(d.id) {
            walk(&root, &mut |p, m| {
                if !old_enough(m, min_age) {
                    return;
                }
                match std::fs::remove_file(p) {
                    Ok(_) => {
                        r.freed += m.len();
                        r.deleted += 1;
                    }
                    Err(_) => r.skipped += 1,
                }
            });
            prune_dirs(&root);
        }
    }
    r
}
