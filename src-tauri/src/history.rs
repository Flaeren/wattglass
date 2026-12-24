//! Storico giornaliero in %APPDATA%\Wattglass\history.json.

use crate::config::{data_dir, Tariff};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct DayRecord {
    pub wh: f64,
    pub cost: f64,
    pub cpu_wh: f64,
    pub gpu_wh: f64,
    pub monitors_wh: f64,
    pub rest_wh: f64,
    /// Secondi misurati in totale e di questi quanti con la presa.
    pub seconds: f64,
    pub precise_seconds: f64,
    /// Wh per fascia ARERA, registrati sempre: servono a ricalcolare gli euro con la tariffa
    /// caricata dopo (prezzo unico o per fasce). I giorni salvati prima del 16/11/2026 non li hanno.
    pub wh_f1: f64,
    pub wh_f2: f64,
    pub wh_f3: f64,
    /// Wh consumati con gli schermi spenti (PC acceso senza nessuno davanti): il costo di
    /// tenerlo acceso. Registrato dal 18/11/2026.
    pub unattended_wh: f64,
}

impl DayRecord {
    /// Euro del giorno con la tariffa data. I Wh senza fascia (giorni vecchi) vanno al prezzo
    /// unico, o alla media delle tre fasce.
    pub fn cost_with(&self, t: &Tariff) -> f64 {
        let banded = self.wh_f1 + self.wh_f2 + self.wh_f3;
        let rest = (self.wh - banded).max(0.0);
        let eur = if t.bands {
            self.wh_f1 * t.f1 + self.wh_f2 * t.f2 + self.wh_f3 * t.f3 + rest * (t.f1 + t.f2 + t.f3) / 3.0
        } else {
            self.wh * t.price
        };
        eur / 1000.0
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct History {
    /// chiave "AAAA-MM-GG"
    pub days: BTreeMap<String, DayRecord>,
}

impl History {
    pub fn load() -> Self {
        fs::read_to_string(data_dir().join("history.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = data_dir().join("history.json");
        let tmp = path.with_extension("json.tmp");
        if let Ok(s) = serde_json::to_string(self) {
            if fs::write(&tmp, s).is_ok() {
                let _ = fs::rename(&tmp, &path);
            }
        }
    }

    pub fn day_mut(&mut self, key: &str) -> &mut DayRecord {
        self.days.entry(key.to_string()).or_default()
    }

    pub fn day(&self, key: &str) -> DayRecord {
        self.days.get(key).cloned().unwrap_or_default()
    }

    /// Totali del mese "AAAA-MM": (Wh, €)
    pub fn month(&self, prefix: &str) -> (f64, f64) {
        self.days
            .range(format!("{prefix}-00")..format!("{prefix}-99"))
            .fold((0.0, 0.0), |(w, c), (_, d)| (w + d.wh, c + d.cost))
    }

    /// Il mese in corso segue la tariffa caricata adesso (la bolletta nuova vale per tutto il
    /// mese); i mesi chiusi restano con il prezzo di allora.
    pub fn reprice_month(&mut self, prefix: &str, t: &Tariff) {
        for (_, d) in self.days.range_mut(format!("{prefix}-00")..format!("{prefix}-99")) {
            d.cost = d.cost_with(t);
        }
    }

    /// Proiezione a fine mese: quanto è già stato consumato (oggi compreso) più la media dei
    /// giorni completi per i giorni che restano. Serve almeno un giorno completo con dati.
    /// `today` = giorno del mese in corso (1..), `days_in_month` = lunghezza del mese.
    pub fn month_projection(&self, prefix: &str, today: u32, days_in_month: u32) -> Option<(f64, f64)> {
        let range = format!("{prefix}-00")..format!("{prefix}-99");
        let today_key = format!("{prefix}-{today:02}");
        let (mut n, mut wh, mut eur) = (0u32, 0.0, 0.0);
        let (mut all_wh, mut all_eur) = (0.0, 0.0);
        for (k, d) in self.days.range(range) {
            all_wh += d.wh;
            all_eur += d.cost;
            if *k != today_key && d.seconds > 0.0 {
                n += 1;
                wh += d.wh;
                eur += d.cost;
            }
        }
        if n == 0 {
            return None;
        }
        let left = days_in_month.saturating_sub(today) as f64;
        Some((all_wh + wh / n as f64 * left, all_eur + eur / n as f64 * left))
    }

    /// Il giorno con più consumo del mese "AAAA-MM": (data, Wh).
    pub fn peak_day(&self, prefix: &str) -> Option<(String, f64)> {
        self.days
            .range(format!("{prefix}-00")..format!("{prefix}-99"))
            .filter(|(_, d)| d.wh > 0.0)
            .max_by(|a, b| a.1.wh.total_cmp(&b.1.wh))
            .map(|(k, d)| (k.clone(), d.wh))
    }

    /// CSV per Excel, nel formato della lingua: in italiano separatore `;` e virgola decimale,
    /// in inglese `,` e punto.
    pub fn to_csv(&self) -> String {
        self.csv(crate::lang::en())
    }

    fn csv(&self, english: bool) -> String {
        let f = |v: f64, dec: usize| {
            let s = format!("{v:.dec$}");
            if english { s } else { s.replace('.', ",") }
        };
        let sep = if english { "," } else { ";" };
        let header = if english {
            "date;kWh;euro;cpu_kWh;gpu_kWh;monitor_kWh;other_kWh;screens_off_kWh;F1_kWh;F2_kWh;F3_kWh;hours;hours_with_plug"
        } else {
            "data;kWh;euro;cpu_kWh;gpu_kWh;monitor_kWh;resto_kWh;schermi_spenti_kWh;F1_kWh;F2_kWh;F3_kWh;ore;ore_con_presa"
        };
        let mut out = header.replace(';', sep) + "\n";
        for (k, d) in &self.days {
            let cells = [
                f(d.wh / 1000.0, 3),
                f(d.cost, 2),
                f(d.cpu_wh / 1000.0, 3),
                f(d.gpu_wh / 1000.0, 3),
                f(d.monitors_wh / 1000.0, 3),
                f(d.rest_wh / 1000.0, 3),
                f(d.unattended_wh / 1000.0, 3),
                f(d.wh_f1 / 1000.0, 3),
                f(d.wh_f2 / 1000.0, 3),
                f(d.wh_f3 / 1000.0, 3),
                f(d.seconds / 3600.0, 2),
                f(d.precise_seconds / 3600.0, 2),
            ];
            out.push_str(&format!("{k}{sep}{}\n", cells.join(sep)));
        }
        out
    }

    pub fn last_days(&self, n: usize) -> Vec<(String, DayRecord)> {
        let v: Vec<_> = self.days.iter().rev().take(n).map(|(k, d)| (k.clone(), d.clone())).collect();
        v.into_iter().rev().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_sum() {
        let mut h = History::default();
        h.day_mut("2026-10-31").wh = 100.0;
        h.day_mut("2026-11-01").wh = 200.0;
        h.day_mut("2026-11-16").wh = 300.0;
        h.day_mut("2026-12-01").wh = 400.0;
        assert_eq!(h.month("2026-11").0, 500.0);
    }

    #[test]
    fn reprice_current_month_only() {
        let mut t = Tariff { price: 0.40, ..Default::default() };
        let mut h = History::default();
        let old = h.day_mut("2026-10-31");
        old.wh = 1000.0;
        old.cost = 0.40;
        let d = h.day_mut("2026-11-16");
        d.wh = 1000.0;
        d.wh_f1 = 500.0;
        d.wh_f3 = 500.0;
        d.cost = 0.40;
        // carico la bolletta nuova: 0,25 €/kWh
        t.price = 0.25;
        h.reprice_month("2026-11", &t);
        assert!((h.day("2026-11-16").cost - 0.25).abs() < 1e-9);
        assert_eq!(h.day("2026-10-31").cost, 0.40); // mese chiuso: invariato
        // poi passo alle fasce
        t.bands = true;
        t.f1 = 0.30;
        t.f3 = 0.20;
        h.reprice_month("2026-11", &t);
        assert!((h.day("2026-11-16").cost - 0.25).abs() < 1e-9); // 0,5×0,30 + 0,5×0,20
    }

    #[test]
    fn projection_uses_completed_days() {
        let mut h = History::default();
        for (day, wh, eur) in [("2026-11-01", 1000.0, 0.25), ("2026-11-02", 3000.0, 0.75)] {
            let d = h.day_mut(day);
            d.wh = wh;
            d.cost = eur;
            d.seconds = 86400.0;
        }
        let t = h.day_mut("2026-11-03"); // oggi, a metà
        t.wh = 500.0;
        t.cost = 0.125;
        t.seconds = 3600.0;
        // già fatto 4500 Wh; media completi 2000 Wh/giorno × 27 giorni rimasti (30 − 3)
        let (wh, eur) = h.month_projection("2026-11", 3, 30).unwrap();
        assert!((wh - (4500.0 + 2000.0 * 27.0)).abs() < 1e-6);
        assert!((eur - (1.125 + 0.5 * 27.0)).abs() < 1e-6);
        // nessun giorno completo: niente proiezione
        let mut h2 = History::default();
        h2.day_mut("2026-11-03").wh = 500.0;
        assert!(h2.month_projection("2026-11", 3, 30).is_none());
    }

    #[test]
    fn peak_and_csv() {
        let mut h = History::default();
        h.day_mut("2026-11-01").wh = 1500.0;
        let d = h.day_mut("2026-11-02");
        d.wh = 2500.0;
        d.cost = 0.64;
        d.unattended_wh = 300.0;
        d.seconds = 7200.0;
        assert_eq!(h.peak_day("2026-11"), Some(("2026-11-02".to_string(), 2500.0)));
        assert_eq!(h.peak_day("2026-10"), None);
        let csv = h.to_csv();
        let lines: Vec<_> = csv.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[2].starts_with("2026-11-02;2,500;0,64;"));
        assert!(lines[2].contains(";0,300;")); // schermi spenti
        assert_eq!(lines[0].split(';').count(), lines[2].split(';').count());
    }
}
