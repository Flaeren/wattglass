//! Configurazione persistente in %APPDATA%\Wattglass\config.json (Linux: ~/.config/Wattglass/).

use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::PathBuf};

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct BillInfo {
    pub total_eur: f64,
    pub kwh: f64,
    pub period: Option<String>,
    pub loaded_at: String,
    /// quota consumi senza imposte, €/kWh (0 = non letta: prezzo = media con quote fisse)
    pub energy_price: f64,
    pub excise: f64,
    pub vat_pct: f64,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Tariff {
    /// true = prezzi diversi per fascia F1/F2/F3
    pub bands: bool,
    /// €/kWh tutto compreso (tariffa unica)
    pub price: f64,
    pub f1: f64,
    pub f2: f64,
    pub f3: f64,
    pub bill: Option<BillInfo>,
}

impl Default for Tariff {
    fn default() -> Self {
        Self { bands: false, price: 0.25, f1: 0.27, f2: 0.25, f3: 0.23, bill: None }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    /// Modalità precisa (presa smart). Spenta finché non c'è la presa.
    pub precise_enabled: bool,
    pub shelly_host: String,
    /// La presa alimenta anche i monitor (ciabatta unica)?
    pub shelly_includes_monitors: bool,

    pub tariff: Tariff,

    /// Parametri della stima. Se `cpu_auto`, idle/max vengono dal nome della CPU.
    pub cpu_auto: bool,
    pub cpu_idle_w: f64,
    pub cpu_max_w: f64,
    /// Watt della GPU se non è NVIDIA (niente lettura diretta).
    pub gpu_fallback_w: f64,
    /// Scheda madre, RAM, dischi, ventole, USB.
    pub base_w: f64,
    /// Rendimento dell'alimentatore (0.80 - 0.95).
    pub psu_efficiency: f64,
    /// Watt per monitor, chiave = InstanceName WMI. Senza voce: stima dalla diagonale.
    pub monitor_overrides: HashMap<String, f64>,
    pub monitor_standby_w: f64,
    /// Budget mensile in euro per l'avviso di spesa (None = nessun avviso).
    pub month_budget_eur: Option<f64>,

    pub widget_x: Option<i32>,
    pub widget_y: Option<i32>,
    pub always_on_top: bool,
    pub autostart: bool,
    /// "auto" (lingua del sistema), "it" o "en".
    pub language: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            precise_enabled: false,
            shelly_host: String::new(),
            shelly_includes_monitors: false,
            tariff: Tariff::default(),
            cpu_auto: true,
            cpu_idle_w: 25.0,
            cpu_max_w: 120.0,
            gpu_fallback_w: 20.0,
            base_w: 35.0,
            psu_efficiency: 0.87,
            monitor_overrides: HashMap::new(),
            monitor_standby_w: 0.5,
            month_budget_eur: None,
            widget_x: None,
            widget_y: None,
            always_on_top: false,
            autostart: false,
            language: "auto".into(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    let dir = crate::platform::config_base().join("Wattglass");
    let _ = fs::create_dir_all(&dir);
    dir
}

impl Config {
    pub fn load() -> Self {
        let path = data_dir().join("config.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = data_dir().join("config.json");
        let tmp = path.with_extension("json.tmp");
        if let Ok(s) = serde_json::to_string_pretty(self) {
            if fs::write(&tmp, s).is_ok() {
                let _ = fs::rename(&tmp, &path);
            }
        }
    }

    /// Valori sensati, così un file modificato a mano non rompe i conti.
    pub fn sanitize(&mut self) {
        self.psu_efficiency = self.psu_efficiency.clamp(0.5, 0.99);
        self.cpu_idle_w = self.cpu_idle_w.clamp(0.0, 500.0);
        self.cpu_max_w = self.cpu_max_w.clamp(self.cpu_idle_w, 600.0);
        self.base_w = self.base_w.clamp(0.0, 500.0);
        self.gpu_fallback_w = self.gpu_fallback_w.clamp(0.0, 800.0);
        self.monitor_standby_w = self.monitor_standby_w.clamp(0.0, 10.0);
        let t = &mut self.tariff;
        for p in [&mut t.price, &mut t.f1, &mut t.f2, &mut t.f3] {
            *p = p.clamp(0.0, 5.0);
        }
        self.month_budget_eur = self.month_budget_eur.filter(|b| b.is_finite() && *b > 0.0).map(|b| b.min(100_000.0));
        self.shelly_host = self.shelly_host.trim().to_string();
        if !matches!(self.language.as_str(), "it" | "en") {
            self.language = "auto".into();
        }
    }
}
