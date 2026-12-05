//! Lettura dei sensori: carico CPU, watt GPU, monitor collegati, stato acceso/spento
//! degli schermi, memoria. La parte comune sta qui; `win.rs` e `linux.rs` hanno il resto.

use serde::Serialize;
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

/// Una lettura della CPU: carico (su Windows può superare 100 con il boost), % della
/// frequenza base e, dove il sistema li misura (RAPL su Linux), i watt veri del pacchetto.
pub struct CpuReading {
    pub util: f64,
    pub perf: Option<f64>,
    pub watts: Option<f64>,
}

// ---------------------------------------------------------------- Stima CPU dal nome

/// Stima di (watt a riposo, watt a pieno carico) dal nome del processore.
/// È un punto di partenza: nelle impostazioni si può correggere.
pub fn cpu_defaults(name: &str, logical: usize) -> (f64, f64) {
    let n = name.to_lowercase();
    let cores = (logical / 2).max(1) as f64;
    let re_mobile = regex::Regex::new(r"\d{4,5}(u|h|hs|hx|p|qm|m)\b").unwrap();
    if let Some(c) = re_mobile.captures(&n) {
        return match &c[1] {
            "u" => (3.0, 25.0),
            "p" => (4.0, 40.0),
            "hx" => (6.0, 120.0),
            "m" => (4.0, 35.0),
            "qm" => (6.0, 45.0),
            _ => (5.0, 60.0),
        };
    }
    if n.contains("ryzen") {
        let re = regex::Regex::new(r"ryzen\s+\d\s+(?:pro\s+)?\d{4}(x3d|xt|x|g|ge|f)?\b").unwrap();
        let suffix = re.captures(&n).and_then(|c| c.get(1)).map(|m| m.as_str().to_string()).unwrap_or_default();
        let (idle, tdp) = match suffix.as_str() {
            "x3d" => (25.0, 120.0),
            "x" | "xt" if cores >= 8.0 => (25.0, 105.0),
            "x" | "xt" => (22.0, 65.0),
            "g" => (10.0, 65.0),
            "ge" => (8.0, 35.0),
            _ => (22.0, 65.0),
        };
        // PPT dei Ryzen desktop = 1,35 x TDP
        return (idle, (tdp * 1.35_f64).round());
    }
    if n.contains("intel") {
        let re = regex::Regex::new(r"(?:i[3579]-\d{4,5}|ultra\s+\d\s+\d{3})(ks|kf|k|f|t)?\b").unwrap();
        let suffix = re.captures(&n).and_then(|c| c.get(1)).map(|m| m.as_str().to_string()).unwrap_or_default();
        return match suffix.as_str() {
            "k" | "kf" | "ks" => (12.0, if cores >= 12.0 { 250.0 } else { 180.0 }),
            "t" => (8.0, 70.0),
            _ => (10.0, 120.0),
        };
    }
    (15.0, (15.0 + cores * 10.0).round())
}

// ---------------------------------------------------------------- GPU

/// GPU NVIDIA con NVML (watt, carico e temperatura veri: la libreria si carica a runtime, su
/// Windows e su Linux). Dove manca, su Linux si prova la scheda AMD (sysfs).
pub struct GpuSensor {
    nvml: Option<nvml_wrapper::Nvml>,
    sysfs: bool,
    pub name: String,
}

impl GpuSensor {
    pub fn new() -> Self {
        match nvml_wrapper::Nvml::init() {
            Ok(nvml) => {
                let name = nvml
                    .device_by_index(0)
                    .and_then(|d| d.name())
                    .unwrap_or_else(|_| "GPU NVIDIA".into());
                Self { nvml: Some(nvml), sysfs: false, name }
            }
            Err(_) => Self {
                nvml: None,
                sysfs: gpu_sysfs_watts().is_some(),
                name: gpu_name_fallback().unwrap_or_else(|| "GPU".into()),
            },
        }
    }

    pub fn measured(&self) -> bool {
        self.nvml.is_some() || self.sysfs
    }

    /// Watt reali della scheda video (somma di tutte le GPU NVIDIA).
    pub fn read_watts(&self) -> Option<f64> {
        let Some(nvml) = self.nvml.as_ref() else {
            return if self.sysfs { gpu_sysfs_watts() } else { None };
        };
        let count = nvml.device_count().ok()?;
        let mut mw: u64 = 0;
        for i in 0..count {
            if let Ok(d) = nvml.device_by_index(i) {
                if let Ok(p) = d.power_usage() {
                    mw += p as u64;
                }
            }
        }
        Some(mw as f64 / 1000.0)
    }

    /// Carico (%) e temperatura (°C) della prima GPU.
    pub fn read_stats(&self) -> (Option<f64>, Option<f64>) {
        use nvml_wrapper::enum_wrappers::device::TemperatureSensor;
        let Some(d) = self.nvml.as_ref().and_then(|n| n.device_by_index(0).ok()) else {
            return if self.sysfs { gpu_sysfs_stats() } else { (None, None) };
        };
        let util = d.utilization_rates().ok().map(|u| u.gpu as f64);
        let temp = d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f64);
        (util, temp)
    }
}

// ---------------------------------------------------------------- Monitor

#[derive(Clone, Serialize, Debug)]
pub struct MonitorInfo {
    pub id: String,
    pub name: String,
    pub width_cm: u32,
    pub height_cm: u32,
    pub diagonal_in: f64,
    /// Stima dalla superficie dello schermo (LCD/IPS moderni).
    pub estimated_w: f64,
}

/// ~0,0147 W per cm² di schermo: 27" (60x34 cm) ≈ 30 W, 24" ≈ 23 W.
pub fn estimate_monitor_w(w_cm: u32, h_cm: u32) -> f64 {
    if w_cm == 0 || h_cm == 0 {
        return 25.0;
    }
    ((w_cm * h_cm) as f64 * 0.0147).clamp(8.0, 120.0).round()
}

/// Costruisce la scheda di un monitor dalle misure in cm.
pub fn monitor_info(id: String, name: String, w_cm: u32, h_cm: u32) -> MonitorInfo {
    let diag = ((w_cm * w_cm + h_cm * h_cm) as f64).sqrt() / 2.54;
    MonitorInfo {
        id,
        name,
        width_cm: w_cm,
        height_cm: h_cm,
        diagonal_in: (diag * 10.0).round() / 10.0,
        estimated_w: estimate_monitor_w(w_cm, h_cm),
    }
}

/// Lo schermo incorporato di un portatile (LVDS, eDP, DSI): i suoi watt sono già dentro quelli
/// che la batteria eroga, quindi non vanno sommati due volte.
pub fn is_internal_connector(id: &str) -> bool {
    let u = id.to_ascii_uppercase();
    u.contains("LVDS") || u.contains("EDP") || u.contains("DSI")
}

// ---------------------------------------------------------------- Batteria

/// Batteria del portatile. `discharging_w` è la potenza che sta erogando a tutto il sistema
/// (CPU, scheda, RAM, disco, schermo incorporato): una misura vera, ma solo a batteria.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Battery {
    pub present: bool,
    pub discharging_w: Option<f64>,
}

// ---------------------------------------------------------------- Schermi accesi/spenti

/// 0 = spenti, 1 = accesi, 2 = attenuati. Parte da "accesi".
pub static DISPLAY_STATE: AtomicU8 = AtomicU8::new(1);

pub fn displays_on() -> bool {
    DISPLAY_STATE.load(Ordering::Relaxed) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_defaults_ryzen_5800x() {
        let (idle, max) = cpu_defaults("AMD Ryzen 7 5800X 8-Core Processor", 16);
        assert_eq!(idle, 25.0);
        assert_eq!(max, 142.0);
    }

    #[test]
    fn internal_connectors() {
        assert!(is_internal_connector("card1-LVDS-1"));
        assert!(is_internal_connector("card0-eDP-1"));
        assert!(!is_internal_connector("card1-HDMI-A-1"));
        assert!(!is_internal_connector("card1-DP-2"));
    }

    #[test]
    fn cpu_defaults_laptop() {
        let (_, max) = cpu_defaults("13th Gen Intel(R) Core(TM) i7-1355U", 12);
        assert_eq!(max, 25.0);
    }

    #[test]
    fn cpu_defaults_old_laptop_m_suffix() {
        // MacBook Pro 2012: i5-3210M, 35 W
        let (_, max) = cpu_defaults("Intel(R) Core(TM) i5-3210M CPU @ 2.50GHz", 4);
        assert_eq!(max, 35.0);
        let (_, max) = cpu_defaults("Intel(R) Core(TM) i7-3720QM CPU @ 2.60GHz", 8);
        assert_eq!(max, 45.0);
    }

    #[test]
    fn monitor_estimate_27() {
        assert_eq!(estimate_monitor_w(60, 34), 30.0);
    }

    #[test]
    fn monitor_info_diagonal() {
        let m = monitor_info("x".into(), "Test".into(), 60, 34);
        assert_eq!(m.diagonal_in, 27.2);
    }
}
