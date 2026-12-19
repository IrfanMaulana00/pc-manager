//! Thread sampler: satu-satunya tempat yang membaca metrik sistem.
//! Hasilnya (Snapshot) dipakai UI (event "snapshot") dan RAM Guard sekaligus.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::{DiskKind, Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tauri::{AppHandle, Emitter, Manager};

use crate::{AppState, events, guard, leaks, pdh, win};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StaticInfo {
    pub os: String,
    pub kernel: String,
    pub host: String,
    pub user: String,
    pub cpu_brand: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub total_memory: u64,
    pub gpu: Option<win::GpuAdapter>,
    pub is_admin: bool,
    pub app_version: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProcInfo {
    pub pid: u32,
    pub parent: Option<u32>,
    pub memory: u64,
    /// Private bytes (memori yang benar-benar milik proses; tidak turun saat di-trim).
    pub private: u64,
    pub cpu: f32,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct HungApp {
    pub pid: u32,
    pub name: String,
    pub title: String,
    /// Sudah berapa detik tidak merespons.
    pub secs: u64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AppGroup {
    pub name: String,
    /// Nama proses huruf kecil, kunci pengelompokan (mis. "chrome.exe").
    pub key: String,
    pub count: usize,
    pub memory: u64,
    pub cpu: f32,
    /// Baca + tulis disk (byte/detik).
    pub disk: f64,
    pub exe: Option<String>,
    pub eco: bool,
    pub procs: Vec<ProcInfo>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub mount: String,
    pub label: String,
    pub fs: String,
    pub kind: String,
    pub total: u64,
    pub available: u64,
    pub removable: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GpuStat {
    pub usage: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    /// true = memori dedicated (GPU diskrit), false = shared (iGPU).
    pub dedicated: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub ts: u64,
    pub cpu_usage: f32,
    pub cpu_freq: u64,
    pub per_core: Vec<f32>,
    pub mem_total: u64,
    pub mem_used: u64,
    pub mem_available: u64,
    /// Commit charge (memori yang dijanjikan ke aplikasi) dan batasnya (RAM + pagefile).
    pub commit_used: u64,
    pub commit_limit: u64,
    /// Isi pagefile yang sebenarnya (bukan commit − RAM seperti "swap" versi sysinfo).
    pub pagefile_used: u64,
    pub pagefile_total: u64,
    /// Laju baca halaman dari disk karena hard fault (byte/detik, dihaluskan).
    pub paging: f64,
    /// 0 = normal, 1 = waspada, 2 = kritis.
    pub mem_pressure: u8,
    /// Persentase waktu disk fisik sibuk.
    pub disk_busy: f32,
    /// Performa CPU relatif base clock (%; > 100 = turbo).
    pub cpu_perf: f32,
    /// % performa yang ditahan batasan daya/panas/firmware.
    pub perf_limit: f32,
    /// Suhu zona termal ACPI (°C) dan % passive limit, kalau tersedia.
    pub temp: Option<f32>,
    pub passive: Option<f32>,
    /// 0 = normal, 1 = dibatasi, 2 = sangat dibatasi.
    pub throttle: u8,
    /// thermal | saver | battery | power | unknown | "" (tidak dibatasi)
    pub throttle_reason: String,
    /// Jendela aplikasi yang sedang "Not Responding".
    pub hung: Vec<HungApp>,
    /// Mode Fokus sedang aktif.
    pub focus: bool,
    /// Mode daya Windows (overlay): efficiency | balanced | performance | "" (tidak didukung)
    pub power_mode: String,
    pub gpu: Option<GpuStat>,
    pub net_rx: f64,
    pub net_tx: f64,
    pub net_iface: String,
    pub disk_read: f64,
    pub disk_write: f64,
    pub disks: Vec<DiskInfo>,
    pub battery: Option<win::Battery>,
    pub uptime: u64,
    pub process_count: usize,
    pub fg_pid: u32,
    pub apps: Vec<AppGroup>,
}

/// Satu titik riwayat grafik (dikirim ke UI saat jendela dibuka ulang).
#[derive(Serialize, Clone, Debug)]
pub struct HistPoint {
    pub ts: u64,
    pub cpu: f32,
    pub mem: f64,
    pub gpu: f32,
    pub rx: f64,
    pub tx: f64,
    pub dr: f64,
    pub dw: f64,
    pub pg: f64,
    pub cores: Vec<f32>,
}

const HISTORY_LEN: usize = 60;

pub fn static_info() -> StaticInfo {
    let mut sys = System::new().ok();
    if let Some(s) = sys.as_mut() {
        s.refresh_cpu_all();
        s.refresh_memory();
    }
    let (brand, logical, total) = sys
        .as_ref()
        .map(|s| {
            (
                s.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default(),
                s.cpus().len(),
                s.total_memory(),
            )
        })
        .unwrap_or_default();
    StaticInfo {
        os: System::long_os_version().unwrap_or_else(|_| "Windows".into()),
        kernel: System::kernel_version().unwrap_or_default(),
        host: System::host_name().unwrap_or_default(),
        user: std::env::var("USERNAME").unwrap_or_default(),
        cpu_brand: brand,
        physical_cores: System::physical_core_count().unwrap_or(logical),
        logical_cores: logical,
        total_memory: total,
        gpu: win::gpu_adapter(),
        is_admin: win::is_admin(),
        app_version: env!("CARGO_PKG_VERSION").into(),
    }
}

/// Base clock CPU dari registry (MHz).
fn base_cpu_mhz() -> u64 {
    winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        .and_then(|k| k.get_value::<u32, _>("~MHz"))
        .map(|v| v as u64)
        .unwrap_or(0)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Antarmuka virtual/filter Windows yang menggandakan hitungan trafik.
fn skip_iface(name: &str) -> bool {
    let n = name.to_lowercase();
    ["loopback", "filter", "-wfp", "qos packet", "native mac", "pseudo", "isatap", "teredo"]
        .iter()
        .any(|k| n.contains(k))
}

pub fn spawn(app: AppHandle, gpu: Option<win::GpuAdapter>) {
    std::thread::Builder::new()
        .name("sampler".into())
        .spawn(move || run(app, gpu))
        .expect("gagal membuat thread sampler");
}

fn run(app: AppHandle, gpu: Option<win::GpuAdapter>) {
    let mut sys = match System::new() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sysinfo tidak tersedia: {e}");
            return;
        }
    };
    let mut nets = Networks::new_with_refreshed_list().ok();
    let mut disks = Disks::new_with_refreshed_list().ok();
    let mut pdh = pdh::Pdh::new(gpu.as_ref().map(|g| g.luid.clone()));
    let mut rt = guard::Runtime::default();
    let base_mhz = base_cpu_mhz();
    let refresh_kind =
        ProcessRefreshKind::nothing().with_cpu().with_memory().with_disk_usage().with_exe(UpdateKind::OnlyIfNotSet);
    let mut detector = events::Detector::default();
    let mut leak_tracker = leaks::Tracker::default();
    // pid → (waktu pertama terdeteksi macet, judul jendela)
    let mut hung_since: HashMap<u32, (u64, String)> = HashMap::new();
    let mut paging_ema = 0.0f64;

    sys.refresh_cpu_usage();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind);
    let mut last = Instant::now();
    std::thread::sleep(Duration::from_millis(700));

    let mut tick: u64 = 0;
    loop {
        let state = app.state::<AppState>();
        let dt = last.elapsed().as_secs_f64().max(0.2);
        last = Instant::now();

        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind);
        if let Some(n) = nets.as_mut() {
            n.refresh(true);
        }
        if tick % 15 == 0 {
            if let Some(d) = disks.as_mut() {
                d.refresh(true);
            }
        }
        if let Some(p) = pdh.as_mut() {
            p.collect();
        }

        let mut snap = {
            let eco = state.eco_pids.lock().unwrap();
            build(&sys, nets.as_ref(), disks.as_ref(), pdh.as_ref(), gpu.as_ref(), dt, &eco, base_mhz)
        };
        let raw_paging = pdh.as_ref().map(|p| p.pages_in() * 4096.0).unwrap_or(0.0);
        paging_ema = if tick == 0 { raw_paging } else { paging_ema * 0.6 + raw_paging * 0.4 };
        snap.paging = paging_ema;
        snap.mem_pressure = pressure(&snap);
        snap.power_mode = win::power_mode().into();
        (snap.throttle, snap.throttle_reason) = throttle(&snap);
        snap.focus = state.focus.lock().unwrap().active;
        snap.hung = hung_apps(&snap, &mut hung_since);

        guard::evaluate(&app, &snap, &mut rt);
        detector.feed(&app, &snap);
        leak_tracker.feed(&app, &snap);

        let visible = state.visible.load(Ordering::Relaxed);
        if visible {
            let _ = app.emit("snapshot", &snap);
        }
        if tick % 5 == 0 {
            if let Some(tray) = app.tray_by_id("main") {
                let pct = snap.mem_used as f64 / snap.mem_total.max(1) as f64 * 100.0;
                let _ = tray.set_tooltip(Some(format!(
                    "PC Manager\nCPU {:.0}% · RAM {:.0}%",
                    snap.cpu_usage, pct
                )));
            }
        }
        {
            let mut h = state.history.lock().unwrap();
            h.push_back(HistPoint {
                ts: snap.ts,
                cpu: snap.cpu_usage,
                mem: snap.mem_used as f64 / snap.mem_total.max(1) as f64 * 100.0,
                gpu: snap.gpu.as_ref().map(|g| g.usage).unwrap_or(0.0),
                rx: snap.net_rx,
                tx: snap.net_tx,
                dr: snap.disk_read,
                dw: snap.disk_write,
                pg: snap.paging,
                cores: snap.per_core.clone(),
            });
            while h.len() > HISTORY_LEN {
                h.pop_front();
            }
        }
        *state.snapshot.lock().unwrap() = Some(snap);
        tick = tick.wrapping_add(1);

        let interval = state.settings.lock().unwrap().refresh_ms.clamp(1000, 10_000);
        // Saat jendela tersembunyi cukup sampling jarang (Guard tetap jalan, CPU lebih hemat).
        let wait = if visible { interval } else { interval.max(4000) };
        std::thread::sleep(Duration::from_millis(wait));
    }
}

fn build(
    sys: &System,
    nets: Option<&Networks>,
    disks: Option<&Disks>,
    pdh: Option<&pdh::Pdh>,
    gpu: Option<&win::GpuAdapter>,
    dt: f64,
    eco: &std::collections::HashSet<u32>,
    base_mhz: u64,
) -> Snapshot {
    let cpus = sys.cpus();
    let logical = cpus.len().max(1) as f32;

    // Kelompokkan proses per nama aplikasi (chrome.exe punya puluhan proses).
    let mut groups: HashMap<String, AppGroup> = HashMap::new();
    for (pid, p) in sys.processes() {
        let pid = pid.as_u32();
        if pid == 0 {
            continue;
        }
        let name = p.name().to_string_lossy().to_string();
        if name.is_empty() {
            continue;
        }
        let key = name.to_lowercase();
        let cpu = p.cpu_usage() / logical;
        let du = p.disk_usage();
        let disk = (du.read_bytes + du.written_bytes) as f64 / dt;
        let g = groups.entry(key.clone()).or_insert_with(|| AppGroup {
            name,
            key,
            count: 0,
            memory: 0,
            cpu: 0.0,
            disk: 0.0,
            exe: None,
            eco: false,
            procs: Vec::new(),
        });
        g.count += 1;
        g.memory += p.memory();
        g.cpu += cpu;
        g.disk += disk;
        g.eco |= eco.contains(&pid);
        if g.exe.is_none() {
            g.exe = p.exe().map(|e| e.to_string_lossy().into_owned());
        }
        g.procs.push(ProcInfo {
            pid,
            parent: p.parent().map(|x| x.as_u32()),
            memory: p.memory(),
            private: p.virtual_memory(),
            cpu,
        });
    }
    let mut apps: Vec<AppGroup> = groups.into_values().collect();
    for a in apps.iter_mut() {
        a.procs.sort_by(|x, y| y.memory.cmp(&x.memory));
    }
    apps.sort_by(|a, b| b.memory.cmp(&a.memory));

    // Jaringan: jumlahkan antarmuka fisik, catat yang paling sibuk.
    let (mut rx, mut tx, mut iface, mut best) = (0u64, 0u64, String::new(), 0u64);
    if let Some(nets) = nets {
        for (name, data) in nets.iter() {
            let name = name.to_string_lossy();
            if skip_iface(&name) {
                continue;
            }
            rx += data.received();
            tx += data.transmitted();
            let total = data.total_received() + data.total_transmitted();
            if total > best {
                best = total;
                iface = name.into_owned();
            }
        }
    }

    let disks = disks
        .map(|d| {
            d.iter()
                .map(|d| DiskInfo {
                    mount: d.mount_point().to_string_lossy().into_owned(),
                    label: d.name().to_string_lossy().into_owned(),
                    fs: d.file_system().to_string_lossy().into_owned(),
                    kind: match d.kind() {
                        DiskKind::SSD => "SSD".into(),
                        DiskKind::HDD => "HDD".into(),
                        _ => "Disk".into(),
                    },
                    total: d.total_space(),
                    available: d.available_space(),
                    removable: d.is_removable(),
                })
                .collect()
        })
        .unwrap_or_default();

    let gpu_stat = match (pdh, gpu) {
        (Some(p), Some(g)) => {
            let s = p.gpu();
            let dedicated = g.dedicated >= 512 * 1024 * 1024;
            Some(GpuStat {
                usage: s.usage,
                mem_used: if dedicated { s.dedicated_used } else { s.shared_used },
                mem_total: if dedicated { g.dedicated } else { g.shared },
                dedicated,
            })
        }
        _ => None,
    };
    let (disk_read, disk_write) = pdh.map(|p| p.disk_io()).unwrap_or_default();
    let (commit_used, commit_limit) = win::commit();
    let cpu_perf = pdh.map(|p| p.cpu_perf()).unwrap_or(0.0);
    let (temp, passive) = pdh.map(|p| p.thermal()).unwrap_or_default();
    // sysinfo: total_swap = batas commit − RAM fisik = ukuran pagefile.
    let pagefile_total = sys.total_swap();
    let pagefile_used = pdh.map(|p| (pagefile_total as f64 * p.pagefile_pct() / 100.0) as u64).unwrap_or(0);

    Snapshot {
        ts: now_ms(),
        cpu_usage: sys.global_cpu_usage(),
        cpu_freq: match cpu_perf {
            perf if perf > 0.0 && base_mhz > 0 => (base_mhz as f64 * perf / 100.0) as u64,
            _ => cpus.first().map(|c| c.frequency()).unwrap_or(0),
        },
        per_core: cpus.iter().map(|c| c.usage()).collect(),
        mem_total: sys.total_memory(),
        mem_used: sys.used_memory(),
        mem_available: sys.available_memory(),
        commit_used,
        commit_limit,
        pagefile_used,
        pagefile_total,
        paging: 0.0,
        mem_pressure: 0,
        disk_busy: pdh.map(|p| p.disk_busy()).unwrap_or(0.0),
        cpu_perf: cpu_perf as f32,
        perf_limit: pdh.map(|p| p.perf_limit()).unwrap_or(0.0),
        temp,
        passive,
        throttle: 0,
        throttle_reason: String::new(),
        hung: Vec::new(),
        focus: false,
        power_mode: String::new(),
        gpu: gpu_stat,
        net_rx: rx as f64 / dt,
        net_tx: tx as f64 / dt,
        net_iface: iface,
        disk_read,
        disk_write,
        disks,
        battery: win::battery(),
        uptime: System::uptime().unwrap_or(0),
        process_count: sys.processes().len(),
        fg_pid: win::foreground_pid(),
        apps,
    }
}

/// Tingkat tekanan memori. Persen RAM saja menyesatkan: Windows sengaja memakai RAM
/// kosong untuk cache. Laptop baru terasa lag saat RAM tersedia menipis DAN Windows
/// terus membaca halaman dari disk (paging), atau saat commit mendekati batasnya.
pub fn pressure(s: &Snapshot) -> u8 {
    const MB: f64 = 1024.0 * 1024.0;
    let avail = s.mem_available as f64 / s.mem_total.max(1) as f64 * 100.0;
    let commit = s.commit_used as f64 / s.commit_limit.max(1) as f64 * 100.0;
    let paging = s.paging / MB;
    if avail < 5.0 || commit >= 95.0 || (avail < 10.0 && paging > 5.0) {
        2
    } else if avail < 15.0 || commit >= 85.0 || (avail < 25.0 && paging > 2.0) {
        1
    } else {
        0
    }
}

/// Apakah CPU sedang diperlambat, dan kenapa. Hanya dinilai saat CPU cukup sibuk:
/// clock rendah saat santai itu normal (hemat daya), bukan throttling.
pub fn throttle(s: &Snapshot) -> (u8, String) {
    let busy = s.cpu_usage >= 40.0;
    let thermal = s.passive.is_some_and(|p| p < 100.0) || s.temp.is_some_and(|t| t >= 95.0);
    let slow = busy && s.cpu_perf > 0.0 && s.cpu_perf < 80.0;
    // "% Performance Limit" juga naik saat turbo dibatasi (mis. batas daya multi-core). Selama CPU
    // masih di atas kecepatan dasarnya itu bukan perlambatan, jadi hanya dihitung di bawah 100%.
    let capped = busy && s.perf_limit >= 10.0 && s.cpu_perf > 0.0 && s.cpu_perf < 100.0;
    let limited = thermal || capped || slow;
    if !limited {
        return (0, String::new());
    }
    let heavy = s.passive.is_some_and(|p| p < 70.0) || (busy && s.cpu_perf > 0.0 && s.cpu_perf < 50.0);
    let on_battery = s.battery.as_ref().is_some_and(|b| b.present && !b.ac);
    let reason = if thermal {
        "thermal"
    } else if s.battery.as_ref().is_some_and(|b| b.saver) {
        "saver"
    } else if on_battery {
        "battery"
    } else if s.perf_limit >= 10.0 || s.power_mode == "efficiency" {
        "power"
    } else {
        "unknown"
    };
    (if heavy { 2 } else { 1 }, reason.into())
}

/// Jendela "Not Responding", dengan lama macetnya.
fn hung_apps(s: &Snapshot, since: &mut HashMap<u32, (u64, String)>) -> Vec<HungApp> {
    // Proses sistem penting (mis. dwm.exe) tidak pernah dilaporkan: tombol "tutup paksa" di sana berbahaya.
    let critical = |pid: u32| s.apps.iter().any(|g| guard::is_critical(&g.key) && g.procs.iter().any(|p| p.pid == pid));
    let now: HashMap<u32, String> = win::hung_windows().into_iter().filter(|(pid, _)| !critical(*pid)).collect();
    since.retain(|pid, _| now.contains_key(pid));
    for (pid, title) in &now {
        since.entry(*pid).or_insert_with(|| (s.ts, title.clone()));
    }
    let mut out: Vec<HungApp> = since
        .iter()
        .map(|(&pid, (t0, title))| HungApp {
            pid,
            name: s.apps.iter().find(|g| g.procs.iter().any(|p| p.pid == pid)).map(|g| g.name.clone()).unwrap_or_default(),
            title: title.clone(),
            secs: s.ts.saturating_sub(*t0) / 1000 + 5, // Windows baru menandai macet setelah ±5 detik
        })
        .collect();
    out.sort_by(|a, b| b.secs.cmp(&a.secs));
    out
}
