//! Modalità precisa: lettura dei watt da una presa Shelly in rete locale.
//! Gen2/Gen3 (Plus Plug S, Plug S Gen3): GET /rpc/Switch.GetStatus?id=0 -> "apower" (W)
//! Mini PM:                                GET /rpc/PM1.GetStatus?id=0    -> "apower" (W)
//! Gen1 (Plug, Plug S):                    GET /meter/0                   -> "power"  (W)

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flavor {
    Switch,
    Pm1,
    Gen1,
}

impl Flavor {
    fn path(self) -> (&'static str, &'static str) {
        match self {
            Flavor::Switch => ("/rpc/Switch.GetStatus?id=0", "apower"),
            Flavor::Pm1 => ("/rpc/PM1.GetStatus?id=0", "apower"),
            Flavor::Gen1 => ("/meter/0", "power"),
        }
    }
}

fn normalize_host(host: &str) -> String {
    host.trim()
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .to_string()
}

/// Errori di rete in parole semplici (finiscono nel tooltip del widget).
fn friendly(e: ureq::Error) -> String {
    let s = e.to_string().to_lowercase();
    if s.contains("timeout") || s.contains("timed out") {
        crate::lang::tr("non risponde", "does not answer").into()
    } else if s.contains("refused") || s.contains("rifiutat") {
        crate::lang::tr("rifiuta la connessione", "refuses the connection").into()
    } else if s.contains("dns") || s.contains("resolve") || s.contains("host") {
        crate::lang::tr("indirizzo non trovato", "address not found").into()
    } else if s.contains("status") {
        crate::lang::tr("risposta inattesa (non è una presa Shelly?)", "unexpected answer (is it a Shelly plug?)").into()
    } else {
        crate::lang::tr("non raggiungibile", "unreachable").into()
    }
}

fn fetch(host: &str, f: Flavor) -> Result<f64, String> {
    let (path, field) = f.path();
    let url = format!("http://{host}{path}");
    let mut resp = ureq::get(&url)
        .config()
        .timeout_global(Some(Duration::from_millis(1500)))
        .build()
        .call()
        .map_err(friendly)?;
    let body = resp.body_mut().read_to_string().map_err(|_| crate::lang::tr("risposta illeggibile", "unreadable answer").to_string())?;
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| crate::lang::tr("risposta inattesa (non è una presa Shelly?)", "unexpected answer (is it a Shelly plug?)").to_string())?;
    v.get(field)
        .and_then(|x| x.as_f64())
        .filter(|w| w.is_finite() && *w >= 0.0 && *w < 10_000.0)
        .ok_or_else(|| crate::lang::tr("non riporta i watt", "does not report watts").to_string())
}

/// Prova i tre tipi di presa e restituisce i watt del primo che risponde.
pub fn probe(host: &str) -> Result<(f64, &'static str), String> {
    let host = normalize_host(host);
    if host.is_empty() {
        return Err(crate::lang::tr("Indirizzo della presa vuoto.", "The plug address is empty.").into());
    }
    let mut last = String::new();
    for f in [Flavor::Switch, Flavor::Pm1, Flavor::Gen1] {
        match fetch(&host, f) {
            Ok(w) => {
                let label = match f {
                    Flavor::Switch | Flavor::Pm1 => "Shelly Gen2/Gen3",
                    Flavor::Gen1 => "Shelly Gen1",
                };
                return Ok((w, label));
            }
            Err(e) => last = e,
        }
    }
    Err(crate::lang::trf!("La presa: {last}.", "The plug: {last}."))
}

#[derive(Clone, Default)]
pub struct Reading {
    pub watts: Option<f64>,
    pub at: Option<Instant>,
    pub error: Option<String>,
}

/// Thread che legge la presa ogni secondo, solo se la modalità precisa è accesa.
pub fn spawn_poller(host_and_enabled: Arc<Mutex<(String, bool)>>, out: Arc<Mutex<Reading>>) {
    std::thread::spawn(move || {
        let mut flavor: Option<Flavor> = None;
        let mut last_host = String::new();
        loop {
            let (host, enabled) = host_and_enabled.lock().unwrap().clone();
            let host = normalize_host(&host);
            if !enabled || host.is_empty() {
                flavor = None;
                std::thread::sleep(Duration::from_millis(1000));
                continue;
            }
            if host != last_host {
                flavor = None;
                last_host = host.clone();
            }
            let result = match flavor {
                Some(f) => fetch(&host, f),
                None => {
                    let mut r = Err(String::new());
                    for f in [Flavor::Switch, Flavor::Pm1, Flavor::Gen1] {
                        r = fetch(&host, f);
                        if r.is_ok() {
                            flavor = Some(f);
                            break;
                        }
                    }
                    r
                }
            };
            {
                let mut o = out.lock().unwrap();
                match result {
                    Ok(w) => *o = Reading { watts: Some(w), at: Some(Instant::now()), error: None },
                    Err(e) => {
                        flavor = None;
                        o.error = Some(if e.is_empty() { crate::lang::tr("nessuna risposta", "no answer").into() } else { e });
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    });
}
