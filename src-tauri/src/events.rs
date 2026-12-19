//! Riwayat lonjakan ("kenapa tadi lemot?"): saat CPU, disk, atau memori terbebani berat,
//! CPU diperlambat (throttling), atau aplikasi macet, catat kapan, berapa lama, dan
//! penyebabnya. Lag biasanya baru disadari setelah lewat, saat grafik 2 menit sudah
//! tidak menunjukkannya.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::AppState;
use crate::guard::fmt_mb;
use crate::monitor::Snapshot;

const MAX_EVENTS: usize = 200;
const MB: f64 = 1024.0 * 1024.0;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Culprit {
    pub name: String,
    /// cpu/throttle: % CPU rata-rata · disk: operasi I/O per detik · mem: byte (puncak)
    pub value: f64,
    /// disk: byte/detik rata-rata
    #[serde(default)]
    pub rate: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LagEvent {
    pub id: u64,
    /// cpu | disk | mem | throttle | hang
    pub kind: String,
    pub start: u64,
    pub end: u64,
    /// cpu/disk: % puncak · mem: % RAM saat puncak · throttle: % performa terendah
    pub peak: f32,
    pub culprits: Vec<Culprit>,
    pub ongoing: bool,
    /// throttle: penyebab (thermal | saver | battery | power | unknown) · hang: judul jendela
    #[serde(default)]
    pub reason: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Cpu,
    Disk,
    Mem,
    Throttle,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Cpu, Kind::Disk, Kind::Mem, Kind::Throttle];

    fn tag(self) -> &'static str {
        match self {
            Kind::Cpu => "cpu",
            Kind::Disk => "disk",
            Kind::Mem => "mem",
            Kind::Throttle => "throttle",
        }
    }

    /// Kondisi harus bertahan selama ini sebelum dicatat.
    fn hold_ms(self) -> u64 {
        match self {
            Kind::Throttle => 15_000,
            _ => 5_000,
        }
    }
}

#[derive(Default)]
struct Track {
    since: Option<u64>,
    last_true: u64,
    samples: u32,
    below: u32,
    peak: f32,
    reason: String,
    /// key → (nama tampilan, akumulasi nilai utama, akumulasi byte/detik)
    acc: HashMap<String, (String, f64, f64)>,
    open_id: Option<u64>,
}

impl Track {
    fn reset(&mut self) {
        *self = Track::default();
    }

    fn culprits(&self, kind: Kind) -> Vec<Culprit> {
        let n = self.samples.max(1) as f64;
        let mut v: Vec<Culprit> = self
            .acc
            .values()
            .map(|(name, a, r)| Culprit {
                name: name.clone(),
                value: if kind == Kind::Mem { *a } else { a / n },
                rate: r / n,
            })
            .filter(|c| match kind {
                Kind::Cpu | Kind::Throttle => c.value >= 1.0,
                Kind::Disk => c.value >= 20.0,
                Kind::Mem => c.value >= 50.0 * MB,
            })
            .collect();
        v.sort_by(|a, b| b.value.total_cmp(&a.value));
        v.truncate(3);
        v
    }

    fn event(&self, kind: Kind, id: u64, end: u64, ongoing: bool) -> LagEvent {
        LagEvent {
            id,
            kind: kind.tag().into(),
            start: self.since.unwrap_or(id),
            end,
            peak: self.peak,
            culprits: self.culprits(kind),
            ongoing,
            reason: self.reason.clone(),
        }
    }
}

struct Hang {
    id: u64,
    name: String,
    title: String,
    notified: bool,
}

#[derive(Default)]
pub struct Detector {
    tracks: [Track; 4],
    last_mem_notify: Option<Instant>,
    /// Penghitung I/O per PID dari sampel sebelumnya (hanya diisi selama disk sibuk).
    prev_io: HashMap<u32, (u64, u64)>,
    prev_io_ts: u64,
    hangs: HashMap<u32, Hang>,
    uptime_notified: bool,
}

fn ignored(key: &str) -> bool {
    matches!(key, "system idle process" | "idle")
}

fn settings(app: &AppHandle) -> (bool, bool) {
    let s = app.state::<AppState>().settings.lock().unwrap().clone();
    (s.notify, s.is_en())
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

impl Detector {
    /// Operasi & byte I/O per detik per aplikasi sejak sampel sebelumnya.
    fn disk_rates(&mut self, snap: &Snapshot) -> HashMap<String, (f64, f64)> {
        let mut out = HashMap::new();
        let dt = snap.ts.saturating_sub(self.prev_io_ts) as f64 / 1000.0;
        let mut now = HashMap::new();
        for a in &snap.apps {
            for p in &a.procs {
                let Some(c) = crate::win::io_counters(p.pid) else { continue };
                now.insert(p.pid, c);
                if let (Some(prev), true) = (self.prev_io.get(&p.pid), dt > 0.2) {
                    let e: &mut (f64, f64) = out.entry(a.key.clone()).or_default();
                    e.0 += c.0.saturating_sub(prev.0) as f64 / dt;
                    e.1 += c.1.saturating_sub(prev.1) as f64 / dt;
                }
            }
        }
        self.prev_io = now;
        self.prev_io_ts = snap.ts;
        out
    }

    pub fn feed(&mut self, app: &AppHandle, snap: &Snapshot) {
        let mem_pct = snap.mem_used as f32 / snap.mem_total.max(1) as f32 * 100.0;
        // Penghitung I/O per proses cukup mahal, jadi hanya dibaca saat disk sedang sibuk.
        let disk_rates = if snap.disk_busy >= 90.0 {
            self.disk_rates(snap)
        } else {
            self.prev_io.clear();
            HashMap::new()
        };

        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            let (cond, value) = match kind {
                Kind::Cpu => (snap.cpu_usage >= 90.0, snap.cpu_usage),
                Kind::Disk => (snap.disk_busy >= 90.0, snap.disk_busy),
                Kind::Mem => (snap.mem_pressure >= 2, mem_pct),
                Kind::Throttle => (snap.throttle >= 1 && snap.cpu_usage >= 40.0, snap.cpu_perf),
            };
            let track = &mut self.tracks[i];
            if cond {
                track.below = 0;
                if track.since.is_none() {
                    track.reset();
                    track.since = Some(snap.ts);
                }
                track.samples += 1;
                track.last_true = snap.ts;
                track.peak = match kind {
                    // Untuk throttling yang dicatat adalah performa terendah.
                    Kind::Throttle if track.samples > 1 => track.peak.min(value),
                    Kind::Throttle => value,
                    _ => track.peak.max(value),
                };
                if kind == Kind::Throttle {
                    track.reason = snap.throttle_reason.clone();
                }
                for a in snap.apps.iter().filter(|a| !ignored(&a.key)) {
                    let (v, rate) = match kind {
                        Kind::Cpu | Kind::Throttle => (a.cpu as f64, 0.0),
                        Kind::Disk => disk_rates.get(&a.key).copied().unwrap_or((0.0, a.disk)),
                        Kind::Mem => (a.memory as f64, 0.0),
                    };
                    let e = track.acc.entry(a.key.clone()).or_insert_with(|| (a.name.clone(), 0.0, 0.0));
                    if kind == Kind::Mem {
                        e.1 = e.1.max(v);
                    } else {
                        e.1 += v;
                        e.2 += rate;
                    }
                }
                let since = track.since.unwrap_or(snap.ts);
                if track.open_id.is_none() && snap.ts.saturating_sub(since) >= kind.hold_ms() {
                    let ev = track.event(kind, snap.ts, snap.ts, true);
                    track.open_id = Some(ev.id);
                    if kind == Kind::Mem {
                        notify_mem(app, &ev, &mut self.last_mem_notify);
                    }
                    upsert(app, ev, false);
                }
            } else if track.since.is_some() {
                // Butuh 2 sampel normal berturut-turut supaya satu sampel turun tidak memecah satu lonjakan.
                track.below += 1;
                if track.below >= 2 {
                    if let Some(id) = track.open_id {
                        let ev = track.event(kind, id, track.last_true, false);
                        upsert(app, ev, true);
                    }
                    track.reset();
                }
            }
        }

        self.feed_hangs(app, snap);
        self.check_uptime(app, snap);
    }

    /// Aplikasi "Not Responding": catat sebagai kejadian, beri notifikasi kalau macet ≥ 15 detik.
    fn feed_hangs(&mut self, app: &AppHandle, snap: &Snapshot) {
        let now: HashSet<u32> = snap.hung.iter().map(|h| h.pid).collect();
        let ended: Vec<u32> = self.hangs.keys().filter(|p| !now.contains(p)).copied().collect();
        for pid in ended {
            if let Some(h) = self.hangs.remove(&pid) {
                upsert(app, hang_event(&h, snap.ts, false), true);
            }
        }
        for hung in &snap.hung {
            let h = self.hangs.entry(hung.pid).or_insert_with(|| Hang {
                id: snap.ts.saturating_sub(hung.secs * 1000),
                name: if hung.name.is_empty() { format!("PID {}", hung.pid) } else { hung.name.clone() },
                title: hung.title.clone(),
                notified: false,
            });
            if !h.notified && hung.secs >= 15 {
                h.notified = true;
                let (on, en) = settings(app);
                if on {
                    let (title, body) = if en {
                        (format!("{} is not responding", h.name), format!("\"{}\" has been frozen for {} s. Open PC Manager to force-close it.", h.title, hung.secs))
                    } else {
                        (format!("{} tidak merespons", h.name), format!("\"{}\" macet sejak {} dtk. Buka PC Manager untuk menutup paksa.", h.title, hung.secs))
                    };
                    notify(app, &title, &body);
                }
            }
            upsert(app, hang_event(h, snap.ts, true), false);
        }
    }

    /// Ingatkan restart sekali per sesi aplikasi kalau Windows sudah menyala > 7 hari.
    fn check_uptime(&mut self, app: &AppHandle, snap: &Snapshot) {
        const WEEK: u64 = 7 * 86_400;
        if self.uptime_notified || snap.uptime < WEEK {
            return;
        }
        self.uptime_notified = true;
        let (on, en) = settings(app);
        if !on {
            return;
        }
        let days = snap.uptime / 86_400;
        let (title, body) = if en {
            ("Time to restart", format!("Windows has been running for {days} days. A restart clears memory and finishes pending updates. Note: a normal Shut down (Fast Startup) does not reset Windows; use Restart."))
        } else {
            ("Saatnya restart", format!("Windows sudah menyala {days} hari. Restart membersihkan memori dan menyelesaikan update. Catatan: Shut down biasa (Fast Startup) tidak mereset Windows, pakai Restart."))
        };
        notify(app, title, &body);
    }
}

fn hang_event(h: &Hang, now: u64, ongoing: bool) -> LagEvent {
    LagEvent {
        id: h.id,
        kind: "hang".into(),
        start: h.id,
        end: now,
        peak: 0.0,
        culprits: vec![Culprit { name: h.name.clone(), value: 0.0, rate: 0.0 }],
        ongoing,
        reason: h.title.clone(),
    }
}

/// Tambah/perbarui event di state, kirim ke UI, simpan ke disk saat event selesai.
fn upsert(app: &AppHandle, ev: LagEvent, persist: bool) {
    let state = app.state::<AppState>();
    let changed = {
        let mut list = state.events.lock().unwrap();
        let changed = match list.iter_mut().find(|e| e.id == ev.id && e.kind == ev.kind) {
            Some(e) => {
                let changed = e.ongoing != ev.ongoing || e.end / 1000 != ev.end / 1000;
                *e = ev.clone();
                changed
            }
            None => {
                list.push_front(ev.clone());
                list.truncate(MAX_EVENTS);
                true
            }
        };
        if persist {
            save(&state.events_path, &list);
        }
        changed
    };
    if changed {
        let _ = app.emit("lag-event", &ev);
    }
}

fn notify_mem(app: &AppHandle, ev: &LagEvent, last: &mut Option<Instant>) {
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(15 * 60)) {
        return;
    }
    let (on, en) = settings(app);
    if !on {
        return;
    }
    *last = Some(Instant::now());
    let top = ev.culprits.iter().map(|c| format!("{} ({})", c.name, fmt_mb(c.value as u64))).collect::<Vec<_>>().join(", ");
    let (title, body) = if en {
        ("Memory is almost full", format!("Windows is using the disk as RAM, so things may lag. Biggest users: {top}"))
    } else {
        ("Memori hampir habis", format!("Windows mulai memakai disk sebagai RAM, laptop bisa lag. Pemakan terbesar: {top}"))
    };
    notify(app, title, &body);
}

pub fn load(path: &Path) -> VecDeque<LagEvent> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<VecDeque<LagEvent>>(&s).ok())
        .map(|mut v| {
            // Event yang masih "berjalan" saat aplikasi ditutup dianggap selesai.
            v.iter_mut().for_each(|e| e.ongoing = false);
            v
        })
        .unwrap_or_default()
}

pub fn save(path: &Path, list: &VecDeque<LagEvent>) {
    if let Ok(json) = serde_json::to_string(list) {
        let _ = std::fs::write(path, json);
    }
}
