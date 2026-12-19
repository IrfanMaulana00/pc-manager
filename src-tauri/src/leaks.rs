//! Deteksi kebocoran memori: proses yang memori privatnya terus naik selama puluhan
//! menit sampai berjam-jam tanpa pernah turun. Contoh umum: tab browser, aplikasi
//! berbasis WebView/Electron, proses Node yang dibiarkan lama.
//!
//! Memakai private bytes (bukan working set), jadi trim dari RAM Guard tidak
//! mengacaukan hasilnya.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::AppState;
use crate::guard::{fmt_mb, is_critical};
use crate::monitor::Snapshot;

const MB: u64 = 1024 * 1024;
const SAMPLE_EVERY: Duration = Duration::from_secs(60);
/// Riwayat per proses: 6 jam dengan resolusi 1 menit.
const KEEP: usize = 360;
/// Minimal 30 menit data sebelum sebuah proses bisa dinilai.
const MIN_POINTS: usize = 30;
/// Proses kecil tidak dilacak (hemat memori & menghindari alarm palsu).
const TRACK_MIN: u64 = 150 * MB;
const NOTIFY_GROWTH: u64 = 1024 * MB;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Leak {
    pub pid: u32,
    pub name: String,
    pub key: String,
    pub exe: Option<String>,
    /// Memori privat terendah dalam jendela pengamatan dan saat ini (byte).
    pub low: u64,
    pub now: u64,
    pub growth: u64,
    pub per_hour: u64,
    pub minutes: u32,
    /// Riwayat memori (MB), diringkas jadi ≤ 48 titik untuk grafik kecil.
    pub series: Vec<u32>,
}

struct Series {
    name: String,
    key: String,
    exe: Option<String>,
    pts: VecDeque<u64>,
}

#[derive(Default)]
pub struct Tracker {
    series: HashMap<u32, Series>,
    last: Option<Instant>,
    notified: HashSet<u32>,
}

/// Nilai sebuah deret (1 titik per menit). `Some((per_jam, pertumbuhan, terendah))` kalau
/// polanya naik konsisten: tren linier kuat (R² ≥ 0.8), ≥ 100 MB/jam, total naik ≥ 300 MB,
/// dan nilai sekarang masih di dekat puncak (belum dilepas).
pub fn detect(pts: &[u64]) -> Option<(f64, u64, u64)> {
    let n = pts.len();
    if n < MIN_POINTS {
        return None;
    }
    let nf = n as f64;
    let mean_x = (nf - 1.0) / 2.0;
    let mean_y = pts.iter().map(|&v| v as f64).sum::<f64>() / nf;
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (i, &v) in pts.iter().enumerate() {
        let dx = i as f64 - mean_x;
        let dy = v as f64 - mean_y;
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    if sxx == 0.0 || syy == 0.0 {
        return None;
    }
    let slope = sxy / sxx; // byte per menit
    let r2 = (sxy * sxy) / (sxx * syy);
    let per_hour = slope * 60.0;
    let low = *pts.iter().min()?;
    let high = *pts.iter().max()?;
    let last = *pts.last()?;
    let growth = last.saturating_sub(low);
    let ok = r2 >= 0.8
        && per_hour >= 100.0 * MB as f64
        && growth >= 300 * MB
        && last as f64 >= high as f64 * 0.95;
    ok.then_some((per_hour, growth, low))
}

fn downsample(pts: &VecDeque<u64>, max: usize) -> Vec<u32> {
    let n = pts.len();
    let step = n.div_ceil(max).max(1);
    pts.iter().step_by(step).chain(std::iter::once(pts.back().unwrap_or(&0))).map(|v| (v / MB) as u32).collect()
}

impl Tracker {
    pub fn feed(&mut self, app: &AppHandle, snap: &Snapshot) {
        if self.last.is_some_and(|t| t.elapsed() < SAMPLE_EVERY) {
            return;
        }
        self.last = Some(Instant::now());

        let mut alive = HashSet::new();
        for g in snap.apps.iter().filter(|g| !is_critical(&g.key)) {
            for p in &g.procs {
                alive.insert(p.pid);
                if p.private < TRACK_MIN && !self.series.contains_key(&p.pid) {
                    continue;
                }
                let s = self.series.entry(p.pid).or_insert_with(|| Series {
                    name: g.name.clone(),
                    key: g.key.clone(),
                    exe: g.exe.clone(),
                    pts: VecDeque::new(),
                });
                s.pts.push_back(p.private);
                if s.pts.len() > KEEP {
                    s.pts.pop_front();
                }
            }
        }
        self.series.retain(|pid, _| alive.contains(pid));
        self.notified.retain(|pid| alive.contains(pid));

        let mut leaks: Vec<Leak> = self
            .series
            .iter()
            .filter_map(|(&pid, s)| {
                let pts: Vec<u64> = s.pts.iter().copied().collect();
                let (per_hour, growth, low) = detect(&pts)?;
                Some(Leak {
                    pid,
                    name: s.name.clone(),
                    key: s.key.clone(),
                    exe: s.exe.clone(),
                    low,
                    now: *pts.last()?,
                    growth,
                    per_hour: per_hour as u64,
                    minutes: pts.len() as u32,
                    series: downsample(&s.pts, 48),
                })
            })
            .collect();
        leaks.sort_by(|a, b| b.growth.cmp(&a.growth));

        let state = app.state::<AppState>();
        let (notify, en) = {
            let st = state.settings.lock().unwrap();
            (st.notify, st.is_en())
        };
        for l in leaks.iter().filter(|l| l.growth >= NOTIFY_GROWTH) {
            if notify && self.notified.insert(l.pid) {
                let hours = l.minutes as f64 / 60.0;
                let (title, body) = if en {
                    (
                        format!("{} keeps growing", l.name),
                        format!("+{} in {:.1} h without being released (PID {}). Restarting the app frees this memory.", fmt_mb(l.growth), hours, l.pid),
                    )
                } else {
                    (
                        format!("{} terus membengkak", l.name),
                        format!("Naik {} dalam {:.1} jam tanpa dilepas (PID {}). Restart aplikasinya untuk melepas memori ini.", fmt_mb(l.growth), hours, l.pid),
                    )
                };
                let _ = app.notification().builder().title(title).body(body).show();
            }
        }
        *state.leaks.lock().unwrap() = leaks.clone();
        let _ = app.emit("leaks", &leaks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_growth_is_a_leak() {
        // 40 menit, 600 MB → 1.6 GB (+25 MB/menit) dengan sedikit noise.
        let pts: Vec<u64> = (0..40).map(|i| (600 + i * 25 + (i % 3) * 4) * MB).collect();
        let (per_hour, growth, _) = detect(&pts).expect("harus terdeteksi");
        assert!(per_hour > 1000.0 * MB as f64);
        assert!(growth > 900 * MB);
    }

    #[test]
    fn flat_or_released_is_not_a_leak() {
        let flat: Vec<u64> = (0..60).map(|i| (800 + (i % 5) * 10) * MB).collect();
        assert!(detect(&flat).is_none());
        // Naik lalu dilepas (mis. setelah tab ditutup): bukan kebocoran.
        let released: Vec<u64> = (0..60).map(|i| if i < 50 { (500 + i * 20) * MB } else { 600 * MB }).collect();
        assert!(detect(&released).is_none());
        // Terlalu singkat untuk dinilai.
        let short: Vec<u64> = (0..10).map(|i| (500 + i * 100) * MB).collect();
        assert!(detect(&short).is_none());
    }
}
