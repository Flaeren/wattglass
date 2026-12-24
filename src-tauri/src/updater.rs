//! Aggiornamenti automatici dalle release pubbliche su GitHub.
//!
//! Si controlla poco dopo l'avvio, poi ogni sei ore, e quando lo si chiede dalle Impostazioni. Se
//! c'è una versione nuova la si scarica, si verifica la firma (chiave pubblica in tauri.conf.json),
//! si installa e il widget riparte. Se qualcosa va storto si tiene la versione che c'è, si scrive
//! com'è andata in `update.json` e si riprova al giro dopo. L'unica richiesta che parte verso
//! l'esterno è la lettura di latest.json (più il download, quando c'è una versione nuova).
//!
//! `update.json` sta a parte rispetto a config.json: le Impostazioni salvano tutta la
//! configurazione e riscriverebbero sopra questi dati.

use crate::config::data_dir;
use crate::engine::Shared;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error, UpdaterExt};

const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Dopo quanti giorni di fallimenti di fila lo si dice nel widget.
const STALE_DAYS: i64 = 7;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Com'è andato l'ultimo controllo.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    #[default]
    Never,
    Checking,
    UpToDate,
    Downloading { version: String },
    CheckFailed,
    BadSignature { version: String },
    InstallFailed { version: String },
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Record {
    /// La versione che girava l'ultima volta: se cambia, c'è stato un aggiornamento.
    pub version: String,
    pub outcome: Outcome,
    /// Quando è arrivato quell'esito, in millisecondi dal 1970.
    pub at: Option<i64>,
    /// Inizio della serie di fallimenti in corso.
    pub failing_since: Option<i64>,
}

impl Record {
    /// All'avvio: dice se si è appena stati aggiornati e chiude un'installazione rimasta a metà.
    /// `used_before` = Wattglass era già stato usato su questo PC (serve a chi arriva da una
    /// versione che non scriveva ancora update.json).
    pub fn start(&mut self, current: &str, used_before: bool) -> bool {
        let updated = if self.version.is_empty() { used_before } else { self.version != current };
        self.version = current.to_string();
        match &self.outcome {
            // si stava installando proprio questa: è andata
            Outcome::Downloading { version } if version == current => {
                self.outcome = Outcome::UpToDate;
                self.failing_since = None;
            }
            // si stava installando un'altra e invece è ripartita la vecchia
            Outcome::Downloading { version } => {
                let version = version.clone();
                let at = self.at.unwrap_or_default();
                self.set(Outcome::InstallFailed { version }, at);
            }
            Outcome::Checking => self.outcome = Outcome::Never,
            _ => {}
        }
        updated
    }

    pub fn set(&mut self, outcome: Outcome, now: i64) {
        match outcome {
            Outcome::UpToDate => self.failing_since = None,
            Outcome::CheckFailed | Outcome::BadSignature { .. } | Outcome::InstallFailed { .. } => {
                self.failing_since.get_or_insert(now);
            }
            _ => {}
        }
        self.outcome = outcome;
        self.at = Some(now);
    }

    /// Da quanti giorni non si riesce ad aggiornare, se sono abbastanza da dirlo.
    pub fn stale_days(&self, now: i64) -> Option<i64> {
        let days = (now - self.failing_since?) / DAY_MS;
        (days >= STALE_DAYS).then_some(days)
    }

    fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join("update.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self, dir: &Path) {
        let path = dir.join("update.json");
        let tmp = path.with_extension("json.tmp");
        if let Ok(s) = serde_json::to_string(self) {
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }
}

/// Cosa mostrare nel widget, nella riga sotto i watt, per pochi secondi.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Notice {
    Updated { version: String },
    Stale { days: i64 },
}

#[derive(serde::Serialize, Clone)]
pub struct Status {
    pub current: &'static str,
    pub outcome: Outcome,
    pub at: Option<i64>,
}

pub struct Updates {
    record: Mutex<Record>,
    notice: Mutex<Option<Notice>>,
    busy: AtomicBool,
    /// L'avviso «fermi da N giorni» si dà una volta per avvio.
    warned: AtomicBool,
}

impl Updates {
    /// Da creare prima che qualcuno scriva config.json: la sua presenza dice se c'era già stato un uso.
    pub fn load() -> Self {
        let dir = data_dir();
        let used_before = dir.join("config.json").exists();
        let mut record = Record::load(&dir);
        let updated = record.start(VERSION, used_before);
        record.save(&dir);
        let notice = updated.then(|| Notice::Updated { version: VERSION.to_string() });
        Self { record: Mutex::new(record), notice: Mutex::new(notice), busy: AtomicBool::new(false), warned: AtomicBool::new(false) }
    }

    pub fn status(&self) -> Status {
        let r = self.record.lock().unwrap();
        Status { current: VERSION, outcome: r.outcome.clone(), at: r.at }
    }

    /// L'avviso in attesa: lo si consegna una volta sola.
    pub fn take_notice(&self) -> Option<Notice> {
        self.notice.lock().unwrap().take()
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn publish(app: &AppHandle, outcome: Outcome) {
    let updates = app.state::<Updates>();
    {
        let mut r = updates.record.lock().unwrap();
        // «sto controllando» non va su disco: se si chiude adesso resta l'esito di prima
        if outcome == Outcome::Checking {
            r.outcome = outcome;
        } else {
            r.set(outcome, now_ms());
            r.save(&data_dir());
        }
    }
    let _ = app.emit("update-status", updates.status());
}

/// Nelle compilazioni di sviluppo non si controlla da soli: sostituirebbero sé stesse con la release.
pub fn spawn(app: AppHandle, shared: Arc<Shared>) {
    if cfg!(debug_assertions) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK);
        loop {
            tauri::async_runtime::block_on(check_now(app.clone(), shared.clone()));
            std::thread::sleep(EVERY);
        }
    });
}

/// Un giro completo: controlla e, se c'è una versione nuova, la installa e riavvia.
/// Se ce n'è già uno in corso non ne parte un altro.
pub async fn check_now(app: AppHandle, shared: Arc<Shared>) {
    if cfg!(debug_assertions) || app.state::<Updates>().busy.swap(true, Ordering::SeqCst) {
        return;
    }
    publish(&app, Outcome::Checking);
    if let Err((outcome, e)) = update(&app, &shared).await {
        eprintln!("aggiornamento non riuscito: {e}");
        publish(&app, outcome);
        let updates = app.state::<Updates>();
        let days = updates.record.lock().unwrap().stale_days(now_ms());
        if let Some(days) = days {
            if !updates.warned.swap(true, Ordering::SeqCst) {
                *updates.notice.lock().unwrap() = Some(Notice::Stale { days });
                let _ = app.emit_to("widget", "update-notice", ());
            }
        }
    }
    app.state::<Updates>().busy.store(false, Ordering::SeqCst);
}

fn save(shared: &Shared) {
    shared.history.lock().unwrap().save();
    shared.cfg.lock().unwrap().save();
}

fn is_signature(e: &Error) -> bool {
    matches!(
        e,
        Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) | Error::SignedVersionMismatch { .. } | Error::MissingSignedVersion
    )
}

async fn update(app: &AppHandle, shared: &Arc<Shared>) -> Result<(), (Outcome, Error)> {
    let check = |e| (Outcome::CheckFailed, e);
    // su Windows l'installazione chiude il processo senza passare da RunEvent::Exit
    let before = shared.clone();
    let updater = app.updater_builder().on_before_exit(move || save(&before)).build().map_err(check)?;
    let Some(found) = updater.check().await.map_err(check)? else {
        publish(app, Outcome::UpToDate);
        return Ok(());
    };
    let version = found.version.clone();
    publish(app, Outcome::Downloading { version: version.clone() });
    found.download_and_install(|_, _| {}, || {}).await.map_err(|e| {
        let outcome = if is_signature(&e) { Outcome::BadSignature { version: version.clone() } } else { Outcome::InstallFailed { version: version.clone() } };
        (outcome, e)
    })?;
    save(shared);
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_start_is_not_an_update_but_coming_from_an_older_version_is() {
        assert!(!Record::default().start("0.3.0", false));
        assert!(Record::default().start("0.3.0", true));
        let mut r = Record { version: "0.3.0".into(), ..Default::default() };
        assert!(!r.start("0.3.0", true));
        assert!(r.start("0.3.1", true));
        assert_eq!(r.version, "0.3.1");
    }

    #[test]
    fn an_install_is_judged_at_the_next_start() {
        let downloading = || Record { version: "0.3.0".into(), outcome: Outcome::Downloading { version: "0.3.1".into() }, at: Some(5), failing_since: None };
        let mut ok = downloading();
        ok.start("0.3.1", true);
        assert_eq!(ok.outcome, Outcome::UpToDate);
        let mut ko = downloading();
        ko.start("0.3.0", true);
        assert_eq!(ko.outcome, Outcome::InstallFailed { version: "0.3.1".into() });
        assert_eq!(ko.failing_since, Some(5));
    }

    #[test]
    fn failures_count_from_the_first_one_and_a_good_check_clears_them() {
        let mut r = Record::default();
        r.set(Outcome::CheckFailed, 0);
        r.set(Outcome::CheckFailed, 6 * DAY_MS);
        assert_eq!(r.stale_days(6 * DAY_MS), None);
        assert_eq!(r.stale_days(7 * DAY_MS), Some(7));
        r.set(Outcome::UpToDate, 8 * DAY_MS);
        assert_eq!(r.stale_days(30 * DAY_MS), None);
    }

    #[test]
    fn the_record_survives_a_round_trip() {
        let mut r = Record { version: "0.3.0".into(), ..Default::default() };
        r.set(Outcome::BadSignature { version: "0.3.1".into() }, 42);
        let back: Record = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back.outcome, r.outcome);
        assert_eq!(back.failing_since, Some(42));
    }
}
