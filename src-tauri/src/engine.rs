//! Motore: ogni secondo legge i sensori, calcola i watt, integra kWh ed euro.

use crate::config::Config;
use crate::history::History;
use crate::sensors::{self, CpuSensor, GpuSensor, MonitorInfo};
use crate::shelly;
use crate::tariff::{self, Band};
use chrono::{Datelike, Local, NaiveDate};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

pub const SPARK_LEN: usize = 300; // 5 minuti a 1 campione/s

#[derive(Clone, Serialize, Debug, Default)]
pub struct MonitorLive {
    pub id: String,
    pub name: String,
    pub diagonal_in: f64,
    pub watts: f64,
    pub estimated_w: f64,
    pub overridden: bool,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct Snapshot {
    pub ts: i64,
    /// "estimate" | "precise" | "precise_offline"
    pub mode: String,
    pub total_w: f64,
    pub cpu_w: f64,
    pub gpu_w: f64,
    pub monitors_w: f64,
    pub rest_w: f64,
    pub cpu_util: f64,
    /// Pannello prestazioni: carico CPU 0..100 (come Gestione attività), GHz attuali,
    /// RAM in uso e totale in GB.
    pub cpu_load: f64,
    pub cpu_ghz: Option<f64>,
    pub mem_used_gb: f64,
    pub mem_total_gb: f64,
    /// Solo GPU NVIDIA (NVML). La temperatura della CPU non c'è: senza driver kernel
    /// Windows non la espone (su un PC Ryzen 7 5800X nessuna zona termica ACPI, 17/11/2026).
    pub gpu_load: Option<f64>,
    pub gpu_temp: Option<f64>,
    pub gpu_measured: bool,
    /// Watt della CPU letti dal sistema (RAPL su Linux) invece che stimati dal carico.
    pub cpu_measured: bool,
    pub displays_on: bool,
    pub monitors: Vec<MonitorLive>,
    pub price_now: f64,
    pub band: Option<Band>,
    pub price_from_bill: bool,
    pub cost_per_hour: f64,
    pub today_kwh: f64,
    pub today_eur: f64,
    pub month_kwh: f64,
    pub month_eur: f64,
    /// Stima a fine mese (None finché non c'è un giorno completo) e quanto del budget mensile
    /// è già speso, in % (None senza budget).
    pub month_proj_kwh: Option<f64>,
    pub month_proj_eur: Option<f64>,
    pub budget_pct: Option<f64>,
    /// Giorno di punta del mese ("AAAA-MM-GG") e i suoi kWh.
    pub month_peak_day: Option<String>,
    pub month_peak_kwh: Option<f64>,
    /// Wh di oggi consumati a schermi spenti (PC acceso senza nessuno davanti).
    pub today_unattended_wh: f64,
    pub shelly_error: Option<String>,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct HwInfo {
    pub cpu_name: String,
    pub gpu_name: String,
    pub gpu_measured: bool,
    pub cpu_auto_idle: f64,
    pub cpu_auto_max: f64,
}

pub struct Shared {
    pub cfg: Mutex<Config>,
    pub history: Mutex<History>,
    pub live: Mutex<Snapshot>,
    pub spark: Mutex<VecDeque<(i64, f32)>>,
    pub monitors: Arc<Mutex<Vec<MonitorInfo>>>,
    pub hw: Mutex<HwInfo>,
    pub shelly_cfg: Arc<Mutex<(String, bool)>>,
    pub shelly: Arc<Mutex<shelly::Reading>>,
    /// Angolo in alto a sinistra e centro del widget, in pixel fisici.
    pub widget_pos: Mutex<(i32, i32)>,
    pub widget_center: Arc<Mutex<(i32, i32)>>,
    pub backdrop: Arc<Mutex<Option<crate::backdrop::Backdrop>>>,
    pub update: Mutex<crate::updater::Status>,
    pub update_memory: Mutex<crate::updater::Memory>,
}

impl Shared {
    pub fn new(cfg: Config) -> Self {
        let shelly_cfg = Arc::new(Mutex::new((cfg.shelly_host.clone(), cfg.precise_enabled)));
        Self {
            cfg: Mutex::new(cfg),
            history: Mutex::new(History::load()),
            live: Mutex::new(Snapshot::default()),
            spark: Mutex::new(VecDeque::with_capacity(SPARK_LEN)),
            monitors: Arc::new(Mutex::new(Vec::new())),
            hw: Mutex::new(HwInfo::default()),
            shelly_cfg,
            shelly: Arc::new(Mutex::new(shelly::Reading::default())),
            widget_pos: Mutex::new((0, 0)),
            widget_center: Arc::new(Mutex::new((0, 0))),
            backdrop: Arc::new(Mutex::new(None)),
            update: Mutex::new(Default::default()),
            update_memory: Mutex::new(crate::updater::Memory::load()),
        }
    }
}

/// Scheda madre, RAM, SSD, ventola e Wi-Fi di un portatile (schermo escluso), in watt.
const LAPTOP_BASE_W: f64 = 7.0;

/// Parametri CPU effettivi (automatici o scelti a mano).
fn cpu_params(cfg: &Config, hw: &HwInfo) -> (f64, f64) {
    if cfg.cpu_auto {
        (hw.cpu_auto_idle, hw.cpu_auto_max)
    } else {
        (cfg.cpu_idle_w, cfg.cpu_max_w)
    }
}

/// Watt CPU dal carico. Su Windows "% Processor Utility" arriva a ~125% con tutti i core in boost:
/// lo riportiamo a 0..1 su quella scala (su Linux 100).
pub fn cpu_watts(util_pct: f64, idle: f64, max: f64) -> f64 {
    let x = (util_pct / sensors::UTIL_FULL_SCALE).clamp(0.0, 1.0);
    idle + (max - idle) * x
}

pub fn spawn(app: AppHandle, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        let defaults = Config::default();
        let mut cpu = CpuSensor::new();
        let gpu = GpuSensor::new();
        let cpu_name = sensors::cpu_name();
        let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8);
        let (ai, am) = sensors::cpu_defaults(&cpu_name, logical);
        *shared.hw.lock().unwrap() = HwInfo {
            cpu_name,
            gpu_name: gpu.name.clone(),
            gpu_measured: gpu.measured(),
            cpu_auto_idle: ai,
            cpu_auto_max: am,
        };

        let base_mhz = sensors::cpu_base_mhz() as f64;
        let mut last_tick = Instant::now();
        let mut last_save = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            let now_i = Instant::now();
            let dt = now_i.duration_since(last_tick).as_secs_f64();
            last_tick = now_i;

            let cfg = shared.cfg.lock().unwrap().clone();
            let hw = shared.hw.lock().unwrap().clone();
            let (idle, max) = cpu_params(&cfg, &hw);

            // --- stima componente per componente
            let reading = cpu.as_mut().and_then(|c| c.read());
            let util = reading.as_ref().map(|r| r.util).unwrap_or(0.0);
            let cpu_ghz = reading
                .as_ref()
                .and_then(|r| r.perf)
                .filter(|_| base_mhz > 0.0)
                .map(|p| base_mhz * p / 100.0 / 1000.0);
            let (mem_used, mem_total) = sensors::memory().unwrap_or((0, 0));
            const GB: f64 = 1024.0 * 1024.0 * 1024.0;
            let (gpu_load, gpu_temp) = gpu.read_stats();
            // Se il sistema misura i watt del processore (RAPL su Linux) valgono quelli.
            let cpu_measured = reading.as_ref().and_then(|r| r.watts).is_some();
            let cpu_w = reading.as_ref().and_then(|r| r.watts).unwrap_or_else(|| cpu_watts(util, idle, max));
            // Portatile: la grafica integrata è già nel pacchetto della CPU (RAPL) e scheda, RAM e
            // disco pesano poco. I valori da PC fisso valgono solo se non li ha cambiati lui.
            let batt = sensors::battery();
            let is_default = |v: f64, d: f64| (v - d).abs() < 1e-9;
            let gpu_w = gpu.read_watts().unwrap_or(if batt.present && is_default(cfg.gpu_fallback_w, defaults.gpu_fallback_w) {
                0.0
            } else {
                cfg.gpu_fallback_w
            });
            let base_w = if batt.present && is_default(cfg.base_w, defaults.base_w) { LAPTOP_BASE_W } else { cfg.base_w };

            let on = sensors::displays_on();
            let mons: Vec<MonitorLive> = shared
                .monitors
                .lock()
                .unwrap()
                .iter()
                .map(|m| {
                    let ov = cfg.monitor_overrides.get(&m.id).copied();
                    let full = ov.unwrap_or(m.estimated_w);
                    MonitorLive {
                        id: m.id.clone(),
                        name: m.name.clone(),
                        diagonal_in: m.diagonal_in,
                        watts: if on { full } else { cfg.monitor_standby_w },
                        estimated_w: m.estimated_w,
                        overridden: ov.is_some(),
                    }
                })
                .collect();
            // «+ 0.0»: la somma di un elenco vuoto di f64 vale -0.0 e il widget scriverebbe «-0 W»
            let monitors_w: f64 = mons.iter().map(|m| m.watts).sum::<f64>() + 0.0;

            // A batteria la misura vera c'è: è tutto il sistema, schermo incorporato compreso.
            // Altrimenti si stima dall'alimentatore.
            let (pc_wall, rest_w, battery_mode) = match batt.discharging_w {
                Some(bw) => {
                    let internal_w: f64 =
                        mons.iter().filter(|m| sensors::is_internal_connector(&m.id)).map(|m| m.watts).sum();
                    let pc = (bw - internal_w).max(cpu_w + gpu_w);
                    (pc, pc - cpu_w - gpu_w, true)
                }
                None => {
                    let dc = cpu_w + gpu_w + base_w;
                    let wall = dc / cfg.psu_efficiency;
                    (wall, base_w + (wall - dc), false)
                }
            };

            let mut snap = Snapshot {
                mode: if battery_mode { "battery" } else { "estimate" }.into(),
                cpu_w,
                gpu_w,
                monitors_w,
                rest_w,
                total_w: pc_wall + monitors_w,
                cpu_util: util,
                cpu_load: util.min(100.0),
                cpu_ghz,
                mem_used_gb: mem_used as f64 / GB,
                mem_total_gb: mem_total as f64 / GB,
                gpu_load,
                gpu_temp,
                gpu_measured: gpu.measured(),
                cpu_measured,
                displays_on: on,
                monitors: mons,
                ..Default::default()
            };

            // --- modalità precisa: la presa comanda, la stima serve solo a ripartire
            if cfg.precise_enabled {
                let r = shared.shelly.lock().unwrap().clone();
                let fresh = r.at.map(|t| t.elapsed() < Duration::from_secs(5)).unwrap_or(false);
                match (fresh, r.watts) {
                    (true, Some(plug_w)) => {
                        let (pc_part, mon_part) = if cfg.shelly_includes_monitors {
                            let share = if snap.total_w > 0.0 { pc_wall / snap.total_w } else { 1.0 };
                            (plug_w * share, plug_w * (1.0 - share))
                        } else {
                            (plug_w, monitors_w)
                        };
                        let k = if pc_wall > 0.0 { pc_part / pc_wall } else { 1.0 };
                        snap.cpu_w = cpu_w * k;
                        snap.gpu_w = gpu_w * k;
                        snap.rest_w = rest_w * k;
                        let mk = if monitors_w > 0.0 { mon_part / monitors_w } else { 0.0 };
                        snap.monitors_w = mon_part;
                        for m in &mut snap.monitors {
                            m.watts *= mk;
                        }
                        snap.total_w = pc_part + mon_part;
                        snap.mode = "precise".into();
                    }
                    _ => {
                        snap.mode = "precise_offline".into();
                        snap.shelly_error = Some(r.error.unwrap_or_else(|| crate::lang::tr("in attesa della presa", "waiting for the plug").into()));
                    }
                }
            }

            // --- prezzo e integrazione
            let now = Local::now();
            let (price, band) = tariff::price_at(&cfg.tariff, now.naive_local());
            snap.price_now = price;
            snap.band = band;
            snap.price_from_bill = cfg.tariff.bill.is_some() && !cfg.tariff.bands;
            snap.cost_per_hour = snap.total_w / 1000.0 * price;
            snap.ts = now.timestamp_millis();

            let day_key = now.format("%Y-%m-%d").to_string();
            let month_key = now.format("%Y-%m").to_string();
            {
                let mut h = shared.history.lock().unwrap();
                // Più di 5 s tra due letture = PC in sospensione: quel tempo non si conta.
                if dt > 0.0 && dt <= 5.0 {
                    let hrs = dt / 3600.0;
                    let d = h.day_mut(&day_key);
                    let wh = snap.total_w * hrs;
                    d.wh += wh;
                    match tariff::band_at(now.naive_local()) {
                        Band::F1 => d.wh_f1 += wh,
                        Band::F2 => d.wh_f2 += wh,
                        Band::F3 => d.wh_f3 += wh,
                    }
                    d.cpu_wh += snap.cpu_w * hrs;
                    d.gpu_wh += snap.gpu_w * hrs;
                    d.monitors_wh += snap.monitors_w * hrs;
                    d.rest_wh += snap.rest_w * hrs;
                    d.seconds += dt;
                    if !snap.displays_on {
                        d.unattended_wh += wh;
                    }
                    if snap.mode == "precise" {
                        d.precise_seconds += dt;
                    }
                }
                // euro di oggi e del mese sempre con la tariffa caricata adesso
                h.reprice_month(&month_key, &cfg.tariff);
                let today = h.day(&day_key);
                let (mwh, meur) = h.month(&month_key);
                snap.today_kwh = today.wh / 1000.0;
                snap.today_eur = today.cost;
                snap.today_unattended_wh = today.unattended_wh;
                snap.month_kwh = mwh / 1000.0;
                snap.month_eur = meur;
                let dim = days_in_month(now.year(), now.month());
                if let Some((pwh, peur)) = h.month_projection(&month_key, now.day(), dim) {
                    snap.month_proj_kwh = Some(pwh / 1000.0);
                    snap.month_proj_eur = Some(peur);
                }
                snap.budget_pct = cfg.month_budget_eur.filter(|b| *b > 0.0).map(|b| meur / b * 100.0);
                if let Some((day, pwh)) = h.peak_day(&month_key) {
                    snap.month_peak_day = Some(day);
                    snap.month_peak_kwh = Some(pwh / 1000.0);
                }
                if last_save.elapsed() > Duration::from_secs(60) {
                    h.save();
                    last_save = Instant::now();
                }
            }

            {
                let mut s = shared.spark.lock().unwrap();
                if s.len() >= SPARK_LEN {
                    s.pop_front();
                }
                s.push_back((snap.ts, snap.total_w as f32));
            }
            *shared.live.lock().unwrap() = snap.clone();
            let _ = app.emit("sample", &snap);
        }
    });
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    NaiveDate::from_ymd_opt(ny, nm, 1)
        .and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(30)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_lengths() {
        assert_eq!(days_in_month(2026, 11), 30);
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
    }

    #[test]
    fn cpu_curve() {
        assert_eq!(cpu_watts(0.0, 25.0, 142.0), 25.0);
        assert_eq!(cpu_watts(125.0, 25.0, 142.0), 142.0);
        assert_eq!(cpu_watts(300.0, 25.0, 142.0), 142.0);
    }
}
