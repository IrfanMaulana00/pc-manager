//! Mode Fokus: satu klik untuk memberi semua tenaga ke aplikasi yang sedang dipakai.
//! - aplikasi latar belakang masuk mode efisiensi (EcoQoS + prioritas rendah) dan di-trim
//! - mode daya Windows → "Performa terbaik" (kalau didukung)
//! - power plan → High/Ultimate performance (kalau tersedia)
//!
//! Semua dikembalikan seperti semula saat Mode Fokus dimatikan atau aplikasi ditutup.

use serde::Serialize;
use tauri::{AppHandle, Manager};
use windows::core::GUID;

use crate::guard::{self, is_critical};
use crate::{AppState, power, win};

const HIGH_PERF: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
const ULTIMATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

/// Aplikasi yang tetap dibiarkan normal walau di latar belakang.
const KEEP: &[&str] = &["explorer.exe", "audiodg.exe", "searchhost.exe", "startmenuexperiencehost.exe", "shellexperiencehost.exe", "textinputhost.exe", "ctfmon.exe", "sihost.exe"];

#[derive(Default)]
pub struct FocusState {
    pub active: bool,
    eco_pids: Vec<u32>,
    prev_plan: Option<String>,
    prev_overlay: Option<GUID>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct FocusResult {
    pub active: bool,
    /// Jumlah proses yang dimasukkan ke mode efisiensi.
    pub processes: usize,
    pub freed: u64,
    pub plan_changed: bool,
    pub overlay_changed: bool,
}

fn self_key() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|f| f.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

pub fn enable(app: &AppHandle) -> Result<FocusResult, String> {
    let state = app.state::<AppState>();
    if state.focus.lock().unwrap().active {
        return Ok(FocusResult { active: true, ..Default::default() });
    }
    let snap = state.snapshot.lock().unwrap().clone().ok_or("ERR_NOT_READY")?;
    let me = self_key();
    let fg_key = snap.apps.iter().find(|g| g.procs.iter().any(|p| p.pid == snap.fg_pid)).map(|g| g.key.clone());
    let my_session = win::session_id(std::process::id());

    let mut fs = FocusState { active: true, ..Default::default() };
    {
        let mut eco = state.eco_pids.lock().unwrap();
        for g in &snap.apps {
            if is_critical(&g.key) || g.key == me || KEEP.contains(&g.key.as_str()) || fg_key.as_deref() == Some(g.key.as_str()) {
                continue;
            }
            for p in &g.procs {
                // Layanan sistem (sesi lain) tidak disentuh; yang sudah eco dibiarkan.
                if eco.contains(&p.pid) || win::session_id(p.pid) != my_session {
                    continue;
                }
                if win::set_eco(p.pid, true) {
                    eco.insert(p.pid);
                    fs.eco_pids.push(p.pid);
                }
            }
        }
    }
    let protect = state.settings.lock().unwrap().protect_foreground;
    let (freed, _) = guard::optimize_all(&snap, protect);

    let mut res = FocusResult { active: true, processes: fs.eco_pids.len(), freed, ..Default::default() };
    if let Some(cur) = win::power_overlay() {
        if cur != win::OVERLAY_BEST_PERFORMANCE && win::set_power_overlay(&win::OVERLAY_BEST_PERFORMANCE) {
            fs.prev_overlay = Some(cur);
            res.overlay_changed = true;
        }
    }
    if let Ok(plans) = power::list() {
        let active = plans.iter().find(|p| p.active).map(|p| p.guid.to_lowercase());
        let target = plans.iter().map(|p| p.guid.to_lowercase()).find(|g| g == ULTIMATE || g == HIGH_PERF);
        if let (Some(a), Some(t)) = (active, target) {
            if a != t && power::set(&t).is_ok() {
                fs.prev_plan = Some(a);
                res.plan_changed = true;
            }
        }
    }
    *state.focus.lock().unwrap() = fs;
    guard::push_log(app, guard::LogEntry { kind: "focus_on".into(), count: res.processes as u32, freed, ..Default::default() });
    Ok(res)
}

pub fn disable(app: &AppHandle) -> FocusResult {
    let state = app.state::<AppState>();
    let fs = std::mem::take(&mut *state.focus.lock().unwrap());
    if !fs.active {
        return FocusResult::default();
    }
    let mut n = 0;
    {
        let mut eco = state.eco_pids.lock().unwrap();
        for pid in &fs.eco_pids {
            if eco.remove(pid) && win::set_eco(*pid, false) {
                n += 1;
            }
        }
    }
    if let Some(g) = fs.prev_overlay {
        win::set_power_overlay(&g);
    }
    if let Some(p) = &fs.prev_plan {
        let _ = power::set(p);
    }
    guard::push_log(app, guard::LogEntry { kind: "focus_off".into(), count: n as u32, ..Default::default() });
    FocusResult { active: false, processes: n, plan_changed: fs.prev_plan.is_some(), overlay_changed: fs.prev_overlay.is_some(), freed: 0 }
}
