//! Pembungkus kecil di atas Windows API: trim RAM, mode efisiensi, kill,
//! jendela aktif, baterai, info GPU, recycle bin, dan relaunch sebagai admin.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::Command;

use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA,
    PROCESS_TERMINATE, ProcessPowerThrottling, IDLE_PRIORITY_CLASS, IO_COUNTERS, NORMAL_PRIORITY_CLASS,
    THREAD_PRIORITY_BELOW_NORMAL, GetCurrentThread, GetProcessIoCounters, SetPriorityClass, SetProcessInformation,
    SetThreadPriority, TerminateProcess,
};
use windows::Win32::UI::Shell::{
    IsUserAnAdmin, SHEmptyRecycleBinW, SHFILEOPSTRUCTW, SHFileOperationW, SHQueryRecycleBinW,
    SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHQUERYRBINFO, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsHungAppWindow, IsWindowVisible, SW_HIDE,
};
use windows::core::{BOOL, GUID, HSTRING, PCSTR, PCWSTR, s, w};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Handle proses yang otomatis ditutup.
struct Proc(HANDLE);

impl Proc {
    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Self> {
        unsafe { OpenProcess(access, false, pid).ok().map(Proc) }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn working_set(h: &Proc) -> Option<u64> {
    let mut pmc = PROCESS_MEMORY_COUNTERS::default();
    let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    unsafe { GetProcessMemoryInfo(h.0, &mut pmc, cb).ok()? };
    Some(pmc.WorkingSetSize as u64)
}

/// Kosongkan working set proses (halaman pindah ke standby list, aplikasi tetap jalan).
/// Mengembalikan jumlah byte RAM fisik yang dilepas, atau `None` kalau akses ditolak.
pub fn trim(pid: u32) -> Option<u64> {
    let h = Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA)?;
    let before = working_set(&h).unwrap_or(0);
    unsafe { EmptyWorkingSet(h.0).ok()? };
    let after = working_set(&h).unwrap_or(before);
    Some(before.saturating_sub(after))
}

/// Mode efisiensi ala Task Manager: prioritas Idle + EcoQoS. `on = false` mengembalikan normal.
pub fn set_eco(pid: u32, on: bool) -> bool {
    let Some(h) = Proc::open(pid, PROCESS_SET_INFORMATION) else { return false };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    unsafe {
        let a = SetProcessInformation(
            h.0,
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
        .is_ok();
        let b = SetPriorityClass(h.0, if on { IDLE_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS }).is_ok();
        a || b
    }
}

pub fn kill(pid: u32) -> bool {
    match Proc::open(pid, PROCESS_TERMINATE) {
        Some(h) => unsafe { TerminateProcess(h.0, 1).is_ok() },
        None => false,
    }
}

/// Total operasi I/O (baca + tulis + lainnya, mis. membaca daftar isi folder) dan byte-nya
/// sejak proses berjalan. "Lainnya" penting: pemindai file & antivirus membuat disk sibuk
/// lewat ribuan operasi kecil yang tidak terlihat di byte baca/tulis.
pub fn io_counters(pid: u32) -> Option<(u64, u64)> {
    let h = Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut c = IO_COUNTERS::default();
    unsafe { GetProcessIoCounters(h.0, &mut c).ok()? };
    // Hanya baca/tulis: "Other" berisi panggilan kontrol & IPC (bisa jutaan per detik) yang bukan I/O disk.
    Some((c.ReadOperationCount + c.WriteOperationCount, c.ReadTransferCount + c.WriteTransferCount))
}

/// Turunkan prioritas CPU thread ini sedikit (I/O tetap normal), untuk pekerjaan berat seperti
/// memindai disk supaya aplikasi di depan tetap lancar.
pub fn below_normal_thread() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// PID pemilik jendela yang sedang aktif (foreground).
pub fn foreground_pid() -> u32 {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return 0;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid
    }
}

pub fn mem_available() -> u64 {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        if GlobalMemoryStatusEx(&mut m).is_ok() { m.ullAvailPhys } else { 0 }
    }
}

/// Commit charge sistem: (terpakai, batas). Batas = RAM fisik + ukuran pagefile.
pub fn commit() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            (m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile), m.ullTotalPageFile)
        } else {
            (0, 0)
        }
    }
}

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin().as_bool() }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Battery {
    pub present: bool,
    pub percent: u8,
    pub ac: bool,
    pub charging: bool,
    pub secs_left: Option<u32>,
    /// Penghemat baterai Windows sedang aktif.
    pub saver: bool,
}

pub fn battery() -> Option<Battery> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).ok()? };
    let present = s.BatteryFlag != 128 && s.BatteryFlag != 255 && s.BatteryLifePercent != 255;
    Some(Battery {
        present,
        percent: if present { s.BatteryLifePercent } else { 0 },
        ac: s.ACLineStatus == 1,
        charging: s.BatteryFlag & 8 != 0,
        secs_left: (s.BatteryLifeTime != u32::MAX).then_some(s.BatteryLifeTime),
        saver: s.SystemStatusFlag == 1,
    })
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GpuAdapter {
    pub name: String,
    pub dedicated: u64,
    pub shared: u64,
    /// Tag LUID dalam format nama instance PDH, mis. `luid_0x00000000_0x0000d1c3`.
    #[serde(skip)]
    pub luid: String,
}

/// Adapter GPU fisik utama (yang pertama di-enumerate DXGI, bukan software renderer).
pub fn gpu_adapter() -> Option<GpuAdapter> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = adapter.GetDesc1() else { continue };
            if d.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let len = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
            let name = String::from_utf16_lossy(&d.Description[..len]).trim().to_string();
            if name.contains("Basic Render") {
                continue;
            }
            return Some(GpuAdapter {
                name,
                dedicated: d.DedicatedVideoMemory as u64,
                shared: d.SharedSystemMemory as u64,
                luid: format!("luid_0x{:08x}_0x{:08x}", d.AdapterLuid.HighPart as u32, d.AdapterLuid.LowPart),
            });
        }
        None
    }
}

pub fn recycle_bin() -> (u64, u64) {
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    unsafe {
        if SHQueryRecycleBinW(PCWSTR::null(), &mut info).is_ok() {
            (info.i64Size.max(0) as u64, info.i64NumItems.max(0) as u64)
        } else {
            (0, 0)
        }
    }
}

pub fn empty_recycle_bin() -> bool {
    unsafe {
        SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND).is_ok()
    }
}

/// Pindahkan file/folder ke Recycle Bin (bisa dipulihkan). Kalau item terlalu besar untuk
/// Recycle Bin, Windows menampilkan peringatan dulu (FOF_WANTNUKEWARNING), tidak langsung hilang.
pub fn recycle(path: &std::path::Path) -> bool {
    const FO_DELETE: u32 = 3;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;
    const FOF_WANTNUKEWARNING: u16 = 0x4000;
    // pFrom harus diakhiri dua karakter null.
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

/// Jalankan ulang aplikasi dengan hak Administrator (muncul prompt UAC).
/// Lewat cmd tersembunyi dengan jeda singkat, supaya instance lama sempat keluar
/// sebelum instance baru dicek oleh plugin single-instance.
pub fn relaunch_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let params = format!("/c ping -n 2 127.0.0.1 >nul & start \"\" \"{}\"", exe.display());
    let params = HSTRING::from(params);
    let r = unsafe { ShellExecuteW(None, w!("runas"), w!("cmd.exe"), &params, PCWSTR::null(), SW_HIDE) };
    if r.0 as isize > 32 { Ok(()) } else { Err("ERR_UAC".into()) }
}

/// `Command` yang tidak memunculkan jendela konsol.
pub fn hidden_command(program: &str) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// Sesi Windows tempat proses berjalan (0 = layanan sistem).
pub fn session_id(pid: u32) -> Option<u32> {
    let mut sid = 0u32;
    unsafe { ProcessIdToSessionId(pid, &mut sid).ok()? };
    Some(sid)
}

/// Jendela utama yang sedang "Not Responding" (tidak memproses pesan ±5 detik): (pid, judul).
pub fn hung_windows() -> Vec<(u32, String)> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(lp.0 as *mut Vec<(u32, String)>);
            let top_level = GetWindow(hwnd, GW_OWNER).map_or(true, |o| o.0.is_null());
            // Jendela "Ghost" adalah pengganti buatan dwm.exe untuk jendela yang macet (judul + "(Not
            // Responding)"); pemiliknya dwm.exe, jadi jangan pernah dilaporkan (menutupnya = layar rusak).
            let mut cls = [0u16; 16];
            let n = GetClassNameW(hwnd, &mut cls).max(0) as usize;
            let ghost = String::from_utf16_lossy(&cls[..n]) == "Ghost";
            if !ghost && IsWindowVisible(hwnd).as_bool() && top_level && IsHungAppWindow(hwnd).as_bool() {
                let len = GetWindowTextLengthW(hwnd);
                if len > 0 {
                    let mut buf = vec![0u16; len as usize + 1];
                    let n = GetWindowTextW(hwnd, &mut buf);
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    out.push((pid, String::from_utf16_lossy(&buf[..n.max(0) as usize])));
                }
            }
        }
        BOOL(1)
    }
    let mut out: Vec<(u32, String)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

// ---- Mode daya Windows (slider "Power mode" di Settings) ----
// Fungsinya ada di powrprof.dll tapi tidak di header SDK, jadi dimuat dinamis.
pub const OVERLAY_BEST_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

fn powrprof(name: PCSTR) -> Option<unsafe extern "system" fn() -> isize> {
    unsafe {
        let lib = LoadLibraryW(w!("powrprof.dll")).ok()?;
        GetProcAddress(lib, name)
    }
}

/// Mode daya saat ini (GUID overlay). `None` kalau tidak didukung.
pub fn power_overlay() -> Option<GUID> {
    type F = unsafe extern "system" fn(*mut GUID) -> u32;
    let f = powrprof(s!("PowerGetActualOverlayScheme")).or_else(|| powrprof(s!("PowerGetEffectiveOverlayScheme")))?;
    let f: F = unsafe { std::mem::transmute(f) };
    let mut g = GUID::zeroed();
    (unsafe { f(&mut g) } == 0).then_some(g)
}

pub const OVERLAY_BEST_EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);

/// Nama mode daya yang sedang aktif, untuk ditampilkan.
pub fn power_mode() -> &'static str {
    match power_overlay() {
        Some(g) if g == OVERLAY_BEST_PERFORMANCE => "performance",
        Some(g) if g == OVERLAY_BEST_EFFICIENCY => "efficiency",
        Some(_) => "balanced",
        None => "",
    }
}

pub fn set_power_overlay(g: &GUID) -> bool {
    type F = unsafe extern "system" fn(*const GUID) -> u32;
    let Some(f) = powrprof(s!("PowerSetActiveOverlayScheme")) else { return false };
    let f: F = unsafe { std::mem::transmute(f) };
    unsafe { f(g) == 0 }
}

// ---- Kesehatan baterai (powercfg /batteryreport) ----
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct BatteryReport {
    pub name: String,
    pub manufacturer: String,
    pub chemistry: String,
    /// mWh
    pub design: u64,
    pub full: u64,
    pub cycles: Option<u64>,
    /// Estimasi waktu pakai (detik) saat baterai penuh vs saat masih baru.
    pub runtime_full: Option<u64>,
    pub runtime_design: Option<u64>,
}

fn xml_tag<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = s.find(&open)? + open.len();
    let end = s[start..].find(&format!("</{tag}>"))? + start;
    Some(s[start..end].trim())
}

/// "PT2H31M32S" → detik.
fn iso_duration(s: &str) -> Option<u64> {
    let s = s.strip_prefix("PT")?;
    let (mut total, mut num) = (0u64, String::new());
    for c in s.chars() {
        match c {
            '0'..='9' => num.push(c),
            '.' => num.push(c),
            'H' | 'M' | 'S' => {
                let v = num.parse::<f64>().ok()? as u64;
                total += v * match c { 'H' => 3600, 'M' => 60, _ => 1 };
                num.clear();
            }
            _ => return None,
        }
    }
    (total > 0).then_some(total)
}

pub fn battery_report() -> Result<BatteryReport, String> {
    let path = std::env::temp_dir().join(format!("pcm-battery-{}.xml", std::process::id()));
    let ok = hidden_command("powercfg.exe")
        .arg("/batteryreport")
        .arg("/xml")
        .arg("/output")
        .arg(&path)
        .status()
        .is_ok_and(|s| s.success());
    let xml = std::fs::read_to_string(&path).ok();
    let _ = std::fs::remove_file(&path);
    let xml = match (ok, xml) {
        (true, Some(x)) => x,
        _ => return Err("ERR_BATTERY_REPORT".into()),
    };
    let block = xml_tag(&xml, "Batteries").ok_or("ERR_NO_BATTERY")?;
    let mut r = BatteryReport::default();
    for part in block.split("<Battery>").skip(1) {
        let num = |t: &str| xml_tag(part, t).and_then(|v| v.parse::<u64>().ok());
        r.design += num("DesignCapacity").unwrap_or(0);
        r.full += num("FullChargeCapacity").unwrap_or(0);
        if let Some(c) = num("CycleCount") {
            r.cycles = Some(r.cycles.unwrap_or(0) + c);
        }
        if r.name.is_empty() {
            r.name = xml_tag(part, "Id").unwrap_or("").to_string();
            r.manufacturer = xml_tag(part, "Manufacturer").unwrap_or("").to_string();
            r.chemistry = xml_tag(part, "Chemistry").unwrap_or("").to_string();
        }
    }
    if r.design == 0 {
        return Err("ERR_NO_BATTERY".into());
    }
    if let Some(est) = xml_tag(&xml, "RuntimeEstimates") {
        let rt = |t: &str| xml_tag(est, t).and_then(|b| xml_tag(b, "ActiveRuntime")).and_then(iso_duration);
        r.runtime_full = rt("FullChargeCapacity");
        r.runtime_design = rt("DesignCapacity");
    }
    Ok(r)
}
