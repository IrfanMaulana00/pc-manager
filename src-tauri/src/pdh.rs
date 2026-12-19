//! Performance counter Windows (PDH) untuk data yang tidak disediakan sysinfo:
//! utilisasi & memori GPU, serta throughput disk fisik.
//! Dipakai hanya dari thread sampler (handle PDH tidak dibagi antar-thread).

use std::collections::HashMap;

use windows::Win32::System::Performance::{
    PDH_FMT, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue,
};
use windows::core::{PCWSTR, w};

/// PDH_FMT_NOCAP100: jangan potong nilai di 100.
const FMT_NOCAP100: u32 = 0x0000_8000;
/// CStatus valid: PDH_CSTATUS_VALID_DATA (0) atau PDH_CSTATUS_NEW_DATA (1).
fn valid(status: u32) -> bool {
    status <= 1
}

pub struct Pdh {
    query: PDH_HQUERY,
    gpu_engine: Option<PDH_HCOUNTER>,
    gpu_dedicated: Option<PDH_HCOUNTER>,
    gpu_shared: Option<PDH_HCOUNTER>,
    disk_read: Option<PDH_HCOUNTER>,
    disk_write: Option<PDH_HCOUNTER>,
    cpu_perf: Option<PDH_HCOUNTER>,
    pages_in: Option<PDH_HCOUNTER>,
    pagefile_pct: Option<PDH_HCOUNTER>,
    disk_idle: Option<PDH_HCOUNTER>,
    perf_limit: Option<PDH_HCOUNTER>,
    thermal_temp: Option<PDH_HCOUNTER>,
    thermal_passive: Option<PDH_HCOUNTER>,
    luid: Option<String>,
}

#[derive(Default, Clone, Copy)]
pub struct GpuSample {
    pub usage: f32,
    pub dedicated_used: u64,
    pub shared_used: u64,
}

impl Pdh {
    pub fn new(luid: Option<String>) -> Option<Self> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if windows::Win32::System::Performance::PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let add = |path: PCWSTR| {
                let mut c = PDH_HCOUNTER::default();
                (PdhAddEnglishCounterW(query, path, 0, &mut c) == 0).then_some(c)
            };
            let me = Pdh {
                query,
                gpu_engine: add(w!("\\GPU Engine(*)\\Utilization Percentage")),
                gpu_dedicated: add(w!("\\GPU Adapter Memory(*)\\Dedicated Usage")),
                gpu_shared: add(w!("\\GPU Adapter Memory(*)\\Shared Usage")),
                disk_read: add(w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec")),
                disk_write: add(w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec")),
                cpu_perf: add(w!("\\Processor Information(_Total)\\% Processor Performance")),
                pages_in: add(w!("\\Memory\\Pages Input/sec")),
                pagefile_pct: add(w!("\\Paging File(_Total)\\% Usage")),
                disk_idle: add(w!("\\PhysicalDisk(_Total)\\% Idle Time")),
                perf_limit: add(w!("\\Processor Information(_Total)\\% Performance Limit")),
                thermal_temp: add(w!("\\Thermal Zone Information(*)\\Temperature")),
                thermal_passive: add(w!("\\Thermal Zone Information(*)\\% Passive Limit")),
                luid: luid.map(|l| l.to_lowercase()),
            };
            PdhCollectQueryData(me.query);
            Some(me)
        }
    }

    pub fn collect(&mut self) {
        unsafe {
            PdhCollectQueryData(self.query);
        }
    }

    fn single(&self, c: Option<PDH_HCOUNTER>) -> f64 {
        self.single_opt(c).unwrap_or(0.0)
    }

    /// `None` kalau counter tidak ada atau sampelnya belum valid (mis. sampel pertama).
    fn single_opt(&self, c: Option<PDH_HCOUNTER>) -> Option<f64> {
        let c = c?;
        let mut v = PDH_FMT_COUNTERVALUE::default();
        unsafe {
            (PdhGetFormattedCounterValue(c, PDH_FMT(PDH_FMT_DOUBLE.0 | FMT_NOCAP100), None, &mut v) == 0
                && valid(v.CStatus))
            .then(|| v.Anonymous.doubleValue.max(0.0))
        }
    }

    fn array(&self, c: Option<PDH_HCOUNTER>) -> Vec<(String, f64)> {
        let Some(c) = c else { return Vec::new() };
        let fmt = PDH_FMT(PDH_FMT_DOUBLE.0 | FMT_NOCAP100);
        let mut size = 0u32;
        let mut count = 0u32;
        unsafe {
            if PdhGetFormattedCounterArrayW(c, fmt, &mut size, &mut count, None) != PDH_MORE_DATA || size == 0 {
                return Vec::new();
            }
            // Buffer berisi array item diikuti string nama; pakai Vec<u64> agar alignment aman.
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let ptr = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(c, fmt, &mut size, &mut count, Some(ptr)) != 0 {
                return Vec::new();
            }
            let items = std::slice::from_raw_parts(ptr, count as usize);
            items
                .iter()
                .filter(|it| valid(it.FmtValue.CStatus))
                .map(|it| (it.szName.to_string().unwrap_or_default(), it.FmtValue.Anonymous.doubleValue))
                .collect()
        }
    }

    fn matches_adapter(&self, instance: &str) -> bool {
        match &self.luid {
            Some(l) => instance.to_lowercase().contains(l.as_str()),
            None => true,
        }
    }

    /// Utilisasi GPU seperti Task Manager: jumlahkan per tipe engine (3D, Copy, VideoDecode, …),
    /// lalu ambil yang tertinggi.
    pub fn gpu(&self) -> GpuSample {
        let mut per_engine: HashMap<String, f64> = HashMap::new();
        for (name, val) in self.array(self.gpu_engine) {
            if !self.matches_adapter(&name) {
                continue;
            }
            let eng = name.rsplit("engtype_").next().unwrap_or("").to_string();
            *per_engine.entry(eng).or_default() += val;
        }
        let usage = per_engine.values().cloned().fold(0.0, f64::max).min(100.0) as f32;
        let sum = |c| -> u64 {
            self.array(c).into_iter().filter(|(n, _)| self.matches_adapter(n)).map(|(_, v)| v.max(0.0) as u64).sum()
        };
        GpuSample { usage, dedicated_used: sum(self.gpu_dedicated), shared_used: sum(self.gpu_shared) }
    }

    /// Performa prosesor relatif terhadap base clock (bisa > 100 saat turbo).
    pub fn cpu_perf(&self) -> f64 {
        self.single(self.cpu_perf)
    }

    pub fn disk_io(&self) -> (f64, f64) {
        (self.single(self.disk_read), self.single(self.disk_write))
    }

    /// Halaman yang dibaca dari disk untuk melayani hard fault, per detik.
    pub fn pages_in(&self) -> f64 {
        self.single(self.pages_in)
    }

    /// Persentase pagefile yang benar-benar terisi.
    pub fn pagefile_pct(&self) -> f64 {
        self.single(self.pagefile_pct).min(100.0)
    }

    /// Persentase performa CPU yang sedang ditahan oleh batasan (daya, panas, firmware).
    pub fn perf_limit(&self) -> f32 {
        self.single(self.perf_limit).min(100.0) as f32
    }

    /// (suhu zona termal ACPI tertinggi dalam °C, % passive limit terendah).
    /// Passive limit < 100 berarti firmware sedang memperlambat CPU karena panas.
    /// Tidak semua laptop menyediakan data ini; nilai yang tidak masuk akal dibuang.
    pub fn thermal(&self) -> (Option<f32>, Option<f32>) {
        let temp = self
            .array(self.thermal_temp)
            .into_iter()
            .map(|(_, k)| k - 273.15)
            .filter(|c| (5.0..=125.0).contains(c))
            .fold(None, |m: Option<f64>, c| Some(m.map_or(c, |m| m.max(c))));
        let passive = self
            .array(self.thermal_passive)
            .into_iter()
            .map(|(_, v)| v)
            .filter(|v| (0.0..=100.0).contains(v))
            .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.min(v))));
        (temp.map(|t| t as f32), passive.map(|p| p as f32))
    }

    /// Persentase waktu disk fisik sibuk (100 − % Idle Time).
    pub fn disk_busy(&self) -> f32 {
        self.single_opt(self.disk_idle).map(|idle| (100.0 - idle.min(100.0)) as f32).unwrap_or(0.0)
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}
