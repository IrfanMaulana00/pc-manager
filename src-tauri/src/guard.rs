//! RAM Guard: aturan batas RAM per aplikasi + optimasi otomatis saat RAM sistem penuh.
//!
//! Windows tidak punya "batas keras" yang aman untuk aplikasi multi-proses seperti
//! browser (batas commit via Job Object membuat tab crash acak). Jadi Guard bekerja
//! bertahap: trim working set → turunkan prioritas proses anak (EcoQoS) → opsional
//! tutup proses anak terbesar. Proses utama aplikasi tidak pernah ditutup.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::monitor::{AppGroup, Snapshot};
use crate::{AppState, win};

const MB: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Trim,
    TrimEco,
    KillLargest,
    Notify,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Rule {
    pub id: String,
    pub process: String,
    pub limit_mb: u64,
    pub action: Action,
    pub enabled: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Rule { id: String::new(), process: String::new(), limit_mb: 2048, action: Action::TrimEco, enabled: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub guard_enabled: bool,
    pub rules: Vec<Rule>,
    pub auto_optimize: bool,
    pub auto_threshold: u8,
    pub protect_foreground: bool,
    pub close_to_tray: bool,
    pub start_with_windows: bool,
    pub notify: bool,
    pub refresh_ms: u64,
    /// "id" | "en"
    pub language: String,
    /// "system" | "light" | "dark"
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            guard_enabled: true,
            rules: vec![Rule {
                id: "chrome".into(),
                process: "chrome.exe".into(),
                limit_mb: 2048,
                action: Action::TrimEco,
                enabled: true,
            }],
            auto_optimize: true,
            auto_threshold: 85,
            protect_foreground: true,
            close_to_tray: true,
            start_with_windows: false,
            notify: true,
            refresh_ms: 2000,
            language: "id".into(),
            theme: "system".into(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn is_en(&self) -> bool {
        self.language == "en"
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }
}

/// Entri riwayat terstruktur; kalimatnya disusun di UI sesuai bahasa yang dipilih.
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub ts: u64,
    /// trim | eco | kill | kill_fallback | notify | auto | manual_trim | manual_pid | optimize | optimize_tray
    pub kind: String,
    pub app: String,
    pub used: u64,
    pub limit: u64,
    pub count: u32,
    pub pid: u32,
    pub freed: u64,
    pub pct: f32,
    pub threshold: u8,
}

/// State runtime Guard (hanya hidup di thread sampler).
#[derive(Default)]
pub struct Runtime {
    over_count: HashMap<String, u32>,
    last_action: HashMap<String, Instant>,
    last_auto: Option<Instant>,
}

/// Proses sistem yang tidak boleh disentuh sama sekali.
pub fn is_critical(key: &str) -> bool {
    const LIST: &[&str] = &[
        "system",
        "registry",
        "memory compression",
        "secure system",
        "system idle process",
        "smss.exe",
        "csrss.exe",
        "wininit.exe",
        "winlogon.exe",
        "services.exe",
        "lsass.exe",
        "lsaiso.exe",
        "fontdrvhost.exe",
        "dwm.exe",
        "msmpeng.exe",
        "audiodg.exe",
    ];
    LIST.contains(&key)
}

/// Normalisasi nama proses dari input pengguna: "Chrome" → "chrome.exe".
pub fn normalize(name: &str) -> String {
    let n = name.trim().to_lowercase();
    if n.is_empty() || n.contains('.') { n } else { format!("{n}.exe") }
}

fn self_key() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|f| f.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

/// PID proses utama dalam grup (induknya bukan proses dengan nama yang sama).
pub fn root_pids(g: &AppGroup) -> HashSet<u32> {
    let all: HashSet<u32> = g.procs.iter().map(|p| p.pid).collect();
    g.procs.iter().filter(|p| p.parent.is_none_or(|pp| !all.contains(&pp))).map(|p| p.pid).collect()
}

/// Trim semua proses dalam grup. Mengembalikan (byte dilepas, jumlah proses berhasil).
pub fn trim_group(g: &AppGroup) -> (u64, usize) {
    let mut freed = 0;
    let mut n = 0;
    for p in &g.procs {
        if let Some(f) = win::trim(p.pid) {
            freed += f;
            n += 1;
        }
    }
    (freed, n)
}

/// Aktif/nonaktifkan mode efisiensi. Saat menyalakan, proses utama dilewati supaya
/// jendela aplikasi tetap responsif; yang diperlambat hanya proses anak (tab, ekstensi, GPU helper…).
pub fn eco_group(state: &AppState, g: &AppGroup, on: bool, children_only: bool) -> usize {
    let roots = if children_only { root_pids(g) } else { HashSet::new() };
    let mut eco = state.eco_pids.lock().unwrap();
    let mut n = 0;
    for p in &g.procs {
        if on && roots.contains(&p.pid) {
            continue;
        }
        if win::set_eco(p.pid, on) {
            n += 1;
            if on {
                eco.insert(p.pid);
            } else {
                eco.remove(&p.pid);
            }
        }
    }
    n
}

/// Trim semua aplikasi latar belakang. Dipakai tombol "Optimasi RAM" dan optimasi otomatis.
pub fn optimize_all(snap: &Snapshot, protect_foreground: bool) -> (u64, usize) {
    let me = self_key();
    let fg_key = snap.apps.iter().find(|g| g.procs.iter().any(|p| p.pid == snap.fg_pid)).map(|g| g.key.clone());
    let mut freed = 0;
    let mut n = 0;
    for g in &snap.apps {
        if is_critical(&g.key) || g.key == me || (protect_foreground && fg_key.as_deref() == Some(g.key.as_str())) {
            continue;
        }
        for p in g.procs.iter().filter(|p| p.memory > 8 * MB) {
            if let Some(f) = win::trim(p.pid) {
                freed += f;
                n += 1;
            }
        }
    }
    (freed, n)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn push_log(app: &AppHandle, mut entry: LogEntry) {
    entry.ts = now_ms();
    {
        let state = app.state::<AppState>();
        let mut log = state.log.lock().unwrap();
        log.push_front(entry.clone());
        log.truncate(300);
    }
    let _ = app.emit("guard-log", &entry);
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

pub fn fmt_mb(b: u64) -> String {
    if b >= 1024 * MB { format!("{:.1} GB", b as f64 / (1024 * MB) as f64) } else { format!("{} MB", b / MB) }
}

fn cooldown(a: Action) -> Duration {
    match a {
        Action::Trim | Action::TrimEco => Duration::from_secs(30),
        Action::KillLargest => Duration::from_secs(20),
        Action::Notify => Duration::from_secs(300),
    }
}

/// Dipanggil tiap sampel dari thread sampler.
pub fn evaluate(app: &AppHandle, snap: &Snapshot, rt: &mut Runtime) {
    let state = app.state::<AppState>();
    let settings = state.settings.lock().unwrap().clone();

    // Bersihkan PID efisiensi yang prosesnya sudah tidak ada.
    {
        let alive: HashSet<u32> = snap.apps.iter().flat_map(|g| g.procs.iter().map(|p| p.pid)).collect();
        state.eco_pids.lock().unwrap().retain(|p| alive.contains(p));
    }

    if !settings.guard_enabled {
        rt.over_count.clear();
        return;
    }

    for rule in settings.rules.iter().filter(|r| r.enabled && !r.process.trim().is_empty()) {
        let key = normalize(&rule.process);
        let limit = rule.limit_mb.max(64) * MB;
        let Some(g) = snap.apps.iter().find(|g| g.key == key) else {
            rt.over_count.remove(&rule.id);
            continue;
        };
        if g.memory <= limit || is_critical(&g.key) {
            rt.over_count.remove(&rule.id);
            continue;
        }
        // Harus melewati batas 2 sampel berturut-turut, supaya lonjakan sesaat diabaikan.
        let c = rt.over_count.entry(rule.id.clone()).or_insert(0);
        *c += 1;
        if *c < 2 {
            continue;
        }
        if rt.last_action.get(&rule.id).is_some_and(|t| t.elapsed() < cooldown(rule.action)) {
            continue;
        }
        rt.last_action.insert(rule.id.clone(), Instant::now());
        apply_rule(app, &state, &settings, rule, g, limit);
    }

    if settings.auto_optimize {
        let pct = snap.mem_used as f64 / snap.mem_total.max(1) as f64 * 100.0;
        let ready = rt.last_auto.is_none_or(|t| t.elapsed() > Duration::from_secs(90));
        if pct >= settings.auto_threshold as f64 && ready {
            rt.last_auto = Some(Instant::now());
            let (freed, n) = optimize_all(snap, settings.protect_foreground);
            push_log(
                app,
                LogEntry {
                    kind: "auto".into(),
                    count: n as u32,
                    freed,
                    pct: pct as f32,
                    threshold: settings.auto_threshold,
                    ..Default::default()
                },
            );
        }
    }
}

fn apply_rule(app: &AppHandle, state: &AppState, settings: &Settings, rule: &Rule, g: &AppGroup, limit: u64) {
    let base = LogEntry { app: g.name.clone(), used: g.memory, limit, ..Default::default() };
    let en = settings.is_en();
    match rule.action {
        Action::Trim => {
            let (freed, n) = trim_group(g);
            push_log(app, LogEntry { kind: "trim".into(), freed, count: n as u32, ..base });
        }
        Action::TrimEco => {
            let (freed, _) = trim_group(g);
            let n = eco_group(state, g, true, true);
            push_log(app, LogEntry { kind: "eco".into(), freed, count: n as u32, ..base });
        }
        Action::KillLargest => {
            let roots = root_pids(g);
            match g.procs.iter().filter(|p| !roots.contains(&p.pid)).max_by_key(|p| p.memory) {
                Some(p) if win::kill(p.pid) => {
                    if settings.notify {
                        let body = if en {
                            format!("{} > limit {}: child process PID {} ({}) was closed", fmt_mb(g.memory), fmt_mb(limit), p.pid, fmt_mb(p.memory))
                        } else {
                            format!("{} > batas {}: proses anak PID {} ({}) ditutup", fmt_mb(g.memory), fmt_mb(limit), p.pid, fmt_mb(p.memory))
                        };
                        notify(app, &format!("RAM Guard: {}", g.name), &body);
                    }
                    push_log(app, LogEntry { kind: "kill".into(), pid: p.pid, freed: p.memory, ..base });
                }
                _ => {
                    // Aplikasi satu proses atau akses ditolak: cukup trim.
                    let (freed, n) = trim_group(g);
                    push_log(app, LogEntry { kind: "kill_fallback".into(), freed, count: n as u32, ..base });
                }
            }
        }
        Action::Notify => {
            if settings.notify {
                let body = if en {
                    format!("{} is using {} (limit {})", g.name, fmt_mb(g.memory), fmt_mb(limit))
                } else {
                    format!("{} memakai {} (batas {})", g.name, fmt_mb(g.memory), fmt_mb(limit))
                };
                notify(app, "RAM Guard", &body);
            }
            push_log(app, LogEntry { kind: "notify".into(), ..base });
        }
    }
}
