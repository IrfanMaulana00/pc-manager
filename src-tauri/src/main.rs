// Sembunyikan jendela konsol di build rilis.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cleaner;
mod events;
mod focus;
mod guard;
mod leaks;
mod mft;
mod monitor;
mod pdh;
mod power;
mod space;
mod startup;
mod win;

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

pub struct AppState {
    pub snapshot: Mutex<Option<monitor::Snapshot>>,
    pub info: monitor::StaticInfo,
    pub settings: Mutex<guard::Settings>,
    pub log: Mutex<VecDeque<guard::LogEntry>>,
    /// PID yang sedang dalam mode efisiensi.
    pub eco_pids: Mutex<HashSet<u32>>,
    /// Riwayat singkat untuk grafik, supaya tidak hilang saat UI dibuat ulang.
    pub history: Mutex<VecDeque<monitor::HistPoint>>,
    pub visible: AtomicBool,
    pub config_path: PathBuf,
    /// Riwayat lonjakan (disimpan di events.json).
    pub events: Mutex<VecDeque<events::LagEvent>>,
    pub events_path: PathBuf,
    /// Hasil pindai penganalisis ruang (dilepas saat masuk tray).
    pub space: Mutex<Option<space::Cache>>,
    pub space_busy: AtomicBool,
    pub space_cancel: AtomicBool,
    /// Proses yang terdeteksi kemungkinan bocor memori (diperbarui tiap menit).
    pub leaks: Mutex<Vec<leaks::Leak>>,
    pub focus: Mutex<focus::FocusState>,
}

type Res<T> = Result<T, String>;

/// Tampilkan jendela utama; buat ulang kalau sebelumnya dihancurkan saat masuk tray.
fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        app.state::<AppState>().visible.store(true, Ordering::Relaxed);
        return;
    }
    // Membuat WebView dari event handler di thread utama bisa deadlock di Windows
    // (WebView2), jadi dibuat dari thread terpisah.
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = create_main(&app) {
            eprintln!("gagal membuat jendela: {e}");
        }
    });
}

/// Buat jendela utama dari konfigurasi (tauri.conf.json memakai "create": false).
fn create_main(app: &AppHandle) -> tauri::Result<()> {
    let cfg = app
        .config()
        .app
        .windows
        .iter()
        .find(|c| c.label == "main")
        .cloned()
        .ok_or_else(|| tauri::Error::WindowNotFound)?;
    let w = tauri::WebviewWindowBuilder::from_config(app, &cfg)?.build()?;
    let _ = w.set_focus();
    app.state::<AppState>().visible.store(true, Ordering::Relaxed);
    Ok(())
}

/// Masuk tray: hancurkan WebView (hemat ±100–300 MB), proses Rust + Guard tetap jalan.
fn hide_main(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.visible.store(false, Ordering::Relaxed);
    if !state.space_busy.load(Ordering::Relaxed) {
        *state.space.lock().unwrap() = None;
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.destroy();
    }
}

fn find_group(state: &AppState, name: &str) -> Res<monitor::AppGroup> {
    let key = guard::normalize(name);
    state
        .snapshot
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|s| s.apps.iter().find(|g| g.key == key).cloned())
        .ok_or_else(|| format!("ERR_NOT_RUNNING|{name}"))
}

// Error dikirim sebagai kode (ERR_xxx|param); UI menerjemahkannya sesuai bahasa.
const ERR_ACCESS: &str = "ERR_ACCESS";

// ---------------------------------------------------------------- commands

#[tauri::command]
fn get_info(state: State<AppState>) -> monitor::StaticInfo {
    state.info.clone()
}

#[tauri::command]
fn get_snapshot(state: State<AppState>) -> Option<monitor::Snapshot> {
    state.snapshot.lock().unwrap().clone()
}

#[tauri::command]
fn get_history(state: State<AppState>) -> Vec<monitor::HistPoint> {
    state.history.lock().unwrap().iter().cloned().collect()
}

#[tauri::command]
fn kill_process(pid: u32) -> Res<()> {
    if win::kill(pid) { Ok(()) } else { Err(ERR_ACCESS.into()) }
}

#[tauri::command]
fn kill_group(state: State<AppState>, name: String) -> Res<usize> {
    let g = find_group(&state, &name)?;
    if guard::is_critical(&g.key) {
        return Err(format!("ERR_CRITICAL|{}", g.name));
    }
    let n = g.procs.iter().filter(|p| win::kill(p.pid)).count();
    if n == 0 { Err(ERR_ACCESS.into()) } else { Ok(n) }
}

#[tauri::command]
fn trim_process(app: AppHandle, pid: u32) -> Res<u64> {
    let freed = win::trim(pid).ok_or(ERR_ACCESS)?;
    guard::push_log(&app, guard::LogEntry { kind: "manual_pid".into(), pid, freed, ..Default::default() });
    Ok(freed)
}

#[tauri::command]
fn trim_group(app: AppHandle, state: State<AppState>, name: String) -> Res<u64> {
    let g = find_group(&state, &name)?;
    let (freed, n) = guard::trim_group(&g);
    if n == 0 {
        return Err(ERR_ACCESS.into());
    }
    guard::push_log(
        &app,
        guard::LogEntry { kind: "manual_trim".into(), app: g.name.clone(), count: n as u32, freed, ..Default::default() },
    );
    Ok(freed)
}

#[tauri::command]
fn set_eco_group(state: State<AppState>, name: String, on: bool) -> Res<usize> {
    let g = find_group(&state, &name)?;
    if guard::is_critical(&g.key) {
        return Err(format!("ERR_CRITICAL|{}", g.name));
    }
    let n = guard::eco_group(&state, &g, on, false);
    if n == 0 { Err(ERR_ACCESS.into()) } else { Ok(n) }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OptimizeResult {
    freed: u64,
    processes: usize,
    available_before: u64,
    available_after: u64,
}

#[tauri::command]
async fn optimize_memory(app: AppHandle) -> Res<OptimizeResult> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let snap = state.snapshot.lock().unwrap().clone().ok_or("ERR_NOT_READY")?;
        let protect = state.settings.lock().unwrap().protect_foreground;
        let before = win::mem_available();
        let (freed, n) = guard::optimize_all(&snap, protect);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let after = win::mem_available();
        guard::push_log(&app, guard::LogEntry { kind: "optimize".into(), count: n as u32, freed, ..Default::default() });
        Ok(OptimizeResult { freed, processes: n, available_before: before, available_after: after })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> guard::Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<AppState>, settings: guard::Settings) -> Res<guard::Settings> {
    let mut settings = settings;
    for r in settings.rules.iter_mut() {
        r.process = guard::normalize(&r.process);
        r.limit_mb = r.limit_mb.clamp(64, 1024 * 1024);
    }
    settings.auto_threshold = settings.auto_threshold.clamp(50, 98);
    if settings.language != "en" {
        settings.language = "id".into();
    }
    if !["light", "dark"].contains(&settings.theme.as_str()) {
        settings.theme = "system".into();
    }

    let prev = state.settings.lock().unwrap().clone();
    if prev.start_with_windows != settings.start_with_windows {
        startup::set_self(settings.start_with_windows)?;
    }
    settings.save(&state.config_path)?;
    *state.settings.lock().unwrap() = settings.clone();
    if prev.theme != settings.theme {
        apply_theme(&app, &settings.theme);
    }
    if prev.language != settings.language {
        refresh_tray(&app);
    }
    Ok(settings)
}

#[tauri::command]
fn get_guard_log(state: State<AppState>) -> Vec<guard::LogEntry> {
    state.log.lock().unwrap().iter().cloned().collect()
}

#[tauri::command]
fn clear_guard_log(state: State<AppState>) {
    state.log.lock().unwrap().clear();
}

#[tauri::command]
async fn scan_cleanup() -> Res<Vec<cleaner::Target>> {
    tauri::async_runtime::spawn_blocking(cleaner::scan).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_cleanup(ids: Vec<String>) -> Res<cleaner::CleanResult> {
    tauri::async_runtime::spawn_blocking(move || cleaner::clean(&ids)).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_startup() -> Res<Vec<startup::Item>> {
    tauri::async_runtime::spawn_blocking(startup::list).await.map_err(|e| e.to_string())
}

#[tauri::command]
fn set_startup(id: String, enabled: bool) -> Res<()> {
    startup::set(&id, enabled)
}

#[tauri::command]
async fn list_power_plans() -> Res<Vec<power::Plan>> {
    tauri::async_runtime::spawn_blocking(power::list).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_power_plan(guid: String) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || power::set(&guid)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn flush_dns() -> Res<()> {
    tauri::async_runtime::spawn_blocking(power::flush_dns).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_location(path: String) -> Res<()> {
    use std::os::windows::process::CommandExt;
    if !std::path::Path::new(&path).exists() {
        return Err("ERR_NOT_FOUND".into());
    }
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_events(state: State<AppState>) -> Vec<events::LagEvent> {
    state.events.lock().unwrap().iter().cloned().collect()
}

#[tauri::command]
fn clear_events(state: State<AppState>) {
    let mut list = state.events.lock().unwrap();
    list.clear();
    events::save(&state.events_path, &list);
}

/// Reset flag "sibuk" walau pemindaian panik di tengah jalan.
struct BusyGuard<'a>(&'a AtomicBool);
impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

#[tauri::command]
async fn space_scan(app: AppHandle, root: String) -> Res<space::Summary> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if state.space_busy.swap(true, Ordering::Relaxed) {
            return Err("ERR_BUSY".into());
        }
        let _busy = BusyGuard(&state.space_busy);
        state.space_cancel.store(false, Ordering::Relaxed);
        let root = PathBuf::from(&root);
        if !root.is_dir() {
            return Err("ERR_NOT_FOUND".into());
        }
        // Jalur kilat lewat MFT kalau berjalan sebagai Admin; kalau gagal, telusuri folder biasa.
        let emit = |p: space::Progress| {
            let _ = app.emit("space-progress", p);
        };
        let mft = if win::is_admin() { space::scan_mft(&root, &state.space_cancel, emit) } else { Err("ERR_MFT_ACCESS".into()) };
        let cache = match mft {
            Ok(c) => c,
            Err(e) if e == "ERR_CANCELLED" => return Err(e),
            Err(_) => space::scan(&root, &state.space_cancel, emit),
        };
        if state.space_cancel.load(Ordering::Relaxed) {
            return Err("ERR_CANCELLED".into());
        }
        let sum = space::summary(&cache);
        *state.space.lock().unwrap() = Some(cache);
        Ok(sum)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn space_cancel(state: State<AppState>) {
    state.space_cancel.store(true, Ordering::Relaxed);
}

#[tauri::command]
fn space_summary(state: State<AppState>) -> Option<space::Summary> {
    state.space.lock().unwrap().as_ref().map(space::summary)
}

#[tauri::command]
async fn space_list(app: AppHandle, path: String) -> Res<Vec<space::Entry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let cache = state.space.lock().unwrap();
        space::list(cache.as_ref(), std::path::Path::new(&path))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn space_delete(app: AppHandle, path: String) -> Res<u64> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut cache = state.space.lock().unwrap();
        space::delete(cache.as_mut(), std::path::Path::new(&path))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn hibernate_off() -> Res<()> {
    tauri::async_runtime::spawn_blocking(space::hibernate_off).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn component_cleanup() -> Res<()> {
    tauri::async_runtime::spawn_blocking(space::component_cleanup).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_cleanmgr() -> Res<()> {
    win::hidden_command("cleanmgr.exe").spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Buka folder di Explorer (bukan memilihnya di folder induk).
#[tauri::command]
fn open_folder(path: String) -> Res<()> {
    if !std::path::Path::new(&path).is_dir() {
        return Err("ERR_NOT_FOUND".into());
    }
    std::process::Command::new("explorer.exe").arg(&path).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_leaks(state: State<AppState>) -> Vec<leaks::Leak> {
    state.leaks.lock().unwrap().clone()
}

#[tauri::command]
async fn battery_health() -> Res<win::BatteryReport> {
    tauri::async_runtime::spawn_blocking(win::battery_report).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_focus(app: AppHandle, on: bool) -> Res<focus::FocusResult> {
    tauri::async_runtime::spawn_blocking(move || {
        let r = if on { focus::enable(&app) } else { Ok(focus::disable(&app)) };
        refresh_tray(&app);
        r
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn restart_as_admin(app: AppHandle) -> Res<()> {
    win::relaunch_as_admin()?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
fn hide_to_tray(app: AppHandle) {
    hide_main(&app);
}

// ---------------------------------------------------------------- main

/// Warna title bar jendela mengikuti tema aplikasi ("system" = ikut Windows).
fn apply_theme(app: &AppHandle, theme: &str) {
    app.set_theme(match theme {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    });
}

fn tray_menu<R: tauri::Runtime, M: Manager<R>>(app: &M, en: bool) -> tauri::Result<Menu<R>> {
    let t = |id: &str, en_text: &str| if en { en_text.to_string() } else { id.to_string() };
    let focus_on = app.state::<AppState>().focus.lock().unwrap().active;
    let show = MenuItem::with_id(app, "show", t("Buka PC Manager", "Open PC Manager"), true, None::<&str>)?;
    let boost = MenuItem::with_id(app, "boost", t("Optimasi RAM sekarang", "Optimize RAM now"), true, None::<&str>)?;
    let focus = MenuItem::with_id(
        app,
        "focus",
        if focus_on { t("Matikan Mode Fokus", "Turn off Focus mode") } else { t("Nyalakan Mode Fokus", "Turn on Focus mode") },
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", t("Keluar", "Quit"), true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    Menu::with_items(app, &[&show, &boost, &focus, &sep, &quit])
}

/// Bangun ulang menu tray (bahasa atau status Mode Fokus berubah).
fn refresh_tray(app: &AppHandle) {
    let en = app.state::<AppState>().settings.lock().unwrap().is_en();
    if let (Some(tray), Ok(menu)) = (app.tray_by_id("main"), tray_menu(app, en)) {
        let _ = tray.set_menu(Some(menu));
    }
}

fn build_tray(app: &tauri::App, en: bool) -> tauri::Result<()> {
    let menu = tray_menu(app, en)?;

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("PC Manager")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main(app),
            "boost" => {
                let app = app.clone();
                std::thread::spawn(move || {
                    let state = app.state::<AppState>();
                    let snap = state.snapshot.lock().unwrap().clone();
                    if let Some(snap) = snap {
                        let protect = state.settings.lock().unwrap().protect_foreground;
                        let (freed, n) = guard::optimize_all(&snap, protect);
                        guard::push_log(
                            &app,
                            guard::LogEntry { kind: "optimize_tray".into(), count: n as u32, freed, ..Default::default() },
                        );
                    }
                });
            }
            "focus" => {
                let app = app.clone();
                std::thread::spawn(move || {
                    let on = app.state::<AppState>().focus.lock().unwrap().active;
                    if on {
                        focus::disable(&app);
                    } else if let Err(e) = focus::enable(&app) {
                        eprintln!("mode fokus gagal: {e}");
                    }
                    refresh_tray(&app);
                });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--mft-check") {
        let root = PathBuf::from(args.get(i + 1).map(String::as_str).unwrap_or("C:\\"));
        let out = PathBuf::from(args.get(i + 2).cloned().unwrap_or_else(|| std::env::temp_dir().join("pcm-mft-check.json").to_string_lossy().into_owned()));
        let samples: Vec<PathBuf> = args.iter().skip(i + 3).map(PathBuf::from).collect();
        space::mft_check(&root, &out, &samples);
        return;
    }
    let start_hidden = args.iter().any(|a| a == "--minimized");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            let dir = app.path().app_config_dir()?;
            std::fs::create_dir_all(&dir)?;
            let config_path = dir.join("settings.json");
            let events_path = dir.join("events.json");
            let events = events::load(&events_path);
            let settings = guard::Settings::load(&config_path);
            let (en, theme) = (settings.is_en(), settings.theme.clone());
            let info = monitor::static_info();
            let gpu = info.gpu.clone();

            app.manage(AppState {
                snapshot: Mutex::new(None),
                info,
                settings: Mutex::new(settings),
                log: Mutex::new(VecDeque::new()),
                eco_pids: Mutex::new(HashSet::new()),
                history: Mutex::new(VecDeque::new()),
                visible: AtomicBool::new(!start_hidden),
                config_path,
                events: Mutex::new(events),
                events_path,
                space: Mutex::new(None),
                space_busy: AtomicBool::new(false),
                space_cancel: AtomicBool::new(false),
                leaks: Mutex::new(Vec::new()),
                focus: Mutex::new(focus::FocusState::default()),
            });

            build_tray(app, en)?;
            apply_theme(app.handle(), &theme);
            if !start_hidden {
                // Di setup (thread utama, sebelum event loop) jendela dibuat langsung.
                create_main(app.handle())?;
            }
            monitor::spawn(app.handle().clone(), gpu);
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Jendela dibiarkan tertutup (WebView ikut dibebaskan); keputusan keluar/tetap
            // di tray diambil di RunEvent::ExitRequested di bawah.
            WindowEvent::Destroyed => {
                window.app_handle().state::<AppState>().visible.store(false, Ordering::Relaxed);
            }
            WindowEvent::Focused(true) => {
                window.app_handle().state::<AppState>().visible.store(true, Ordering::Relaxed);
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_info,
            get_snapshot,
            get_history,
            kill_process,
            kill_group,
            trim_process,
            trim_group,
            set_eco_group,
            optimize_memory,
            get_settings,
            save_settings,
            get_guard_log,
            clear_guard_log,
            scan_cleanup,
            run_cleanup,
            list_startup,
            set_startup,
            list_power_plans,
            set_power_plan,
            flush_dns,
            open_location,
            restart_as_admin,
            hide_to_tray,
            get_events,
            clear_events,
            space_scan,
            space_cancel,
            space_summary,
            space_list,
            space_delete,
            hibernate_off,
            component_cleanup,
            open_cleanmgr,
            open_folder,
            get_leaks,
            battery_health,
            set_focus,
        ])
        .build(tauri::generate_context!())
        .expect("gagal menjalankan PC Manager")
        .run(|app, event| {
            // Jendela terakhir ditutup pengguna (code = None): tetap hidup di tray kalau diatur begitu.
            // Keluar lewat menu tray memakai app.exit(0) (code = Some) dan selalu diizinkan.
            match event {
                tauri::RunEvent::ExitRequested { api, code: None, .. } => {
                    if app.state::<AppState>().settings.lock().unwrap().close_to_tray {
                        api.prevent_exit();
                    }
                }
                // Keluar sungguhan: kembalikan proses, mode daya & power plan yang diubah Mode Fokus.
                tauri::RunEvent::Exit => {
                    focus::disable(app);
                }
                _ => {}
            }
        });
}
