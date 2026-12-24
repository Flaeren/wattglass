//! Aggiornamenti automatici dalle release pubbliche su GitHub.
//!
//! Si controlla poco dopo l'avvio, poi ogni sei ore e quando lo si chiede dalle impostazioni. Se
//! c'è una versione nuova la si scarica, si verifica la firma (chiave pubblica in tauri.conf.json),
//! si installa e il widget riparte. Se qualcosa va storto (niente rete, GitHub giù, firma
//! sbagliata) si tiene la versione che c'è, lo si scrive nelle impostazioni e si riprova al giro
//! dopo. L'unica richiesta che parte verso l'esterno è la lettura di latest.json.
//!
//! Su Linux si aggiorna da sé solo l'AppImage. Una copia compilata a mano (o installata da altri)
//! viene lasciata com'è: si avvisa che c'è una versione nuova e si apre la pagina da cui prenderla.

use crate::config::data_dir;
use crate::engine::Shared;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

pub const RELEASES: &str = "https://github.com/Flaeren/wattglass/releases/latest";

const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Dopo quanti giorni di fallimenti di fila lo si dice nel widget.
const STALE_DAYS: i64 = 7;

/// Quello che resta fra un avvio e l'altro, in `update.json`. Sta a parte rispetto a config.json,
/// che le impostazioni riscrivono per intero.
#[derive(Clone, Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct Record {
    /// La versione che girava l'ultima volta: se cambia, c'è stato un aggiornamento.
    pub version: String,
    /// Inizio della serie di controlli falliti in corso (millisecondi dal 1970).
    pub failing_since: Option<i64>,
}

impl Record {
    /// All'avvio: dice se si è appena stati aggiornati. `used_before` = Wattglass era già stato
    /// usato su questo PC (serve a chi arriva da una versione che non scriveva update.json).
    fn start(&mut self, current: &str, used_before: bool) -> bool {
        let updated = if self.version.is_empty() { used_before } else { self.version != current };
        if updated {
            self.failing_since = None;
        }
        self.version = current.to_string();
        updated
    }

    fn checked(&mut self, ok: bool, now: i64) {
        if ok {
            self.failing_since = None;
        } else {
            self.failing_since.get_or_insert(now);
        }
    }

    /// Da quanti giorni non si riesce ad aggiornare, se sono abbastanza da dirlo.
    fn stale_days(&self, now: i64) -> Option<i64> {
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
        if let Ok(s) = serde_json::to_string(self) {
            let _ = std::fs::write(dir.join("update.json"), s);
        }
    }
}

/// Avviso che il widget mostra per pochi secondi al posto del costo orario.
#[derive(Clone, Serialize, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Notice {
    Updated { version: &'static str },
    Stale { days: i64 },
}

#[derive(Default)]
pub struct Memory {
    record: Record,
    /// In attesa che il widget lo ritiri (una volta sola).
    notice: Option<Notice>,
    /// «Fermi da N giorni» si dice una volta per avvio.
    warned: bool,
}

impl Memory {
    /// Da leggere all'avvio, prima che qualcuno scriva config.json.
    pub fn load() -> Self {
        if cfg!(debug_assertions) {
            return Self::default();
        }
        let dir = data_dir();
        let used_before = dir.join("config.json").exists();
        let mut record = Record::load(&dir);
        let updated = record.start(env!("CARGO_PKG_VERSION"), used_before);
        record.save(&dir);
        let notice = updated.then_some(Notice::Updated { version: env!("CARGO_PKG_VERSION") });
        Self { record, notice, warned: false }
    }

    pub fn take_notice(&mut self) -> Option<Notice> {
        self.notice.take()
    }
}

/// Segna l'esito di un controllo e, se è fermo da troppo, lo dice al widget.
fn remember(app: &AppHandle, shared: &Shared, ok: bool) {
    let mut m = shared.update_memory.lock().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    m.record.checked(ok, now);
    m.record.save(&data_dir());
    if let Some(days) = m.record.stale_days(now) {
        if !m.warned {
            m.warned = true;
            m.notice = Some(Notice::Stale { days });
            drop(m);
            let _ = app.emit_to("widget", "update-notice", ());
        }
    }
}

#[derive(Clone, Copy, Serialize, Default, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Non si è ancora controllato.
    #[default]
    Idle,
    Checking,
    /// Questa è l'ultima versione.
    Latest,
    /// Si sta scaricando e installando quella nuova.
    Installing,
    /// C'è una versione nuova, ma questa copia non si aggiorna da sola.
    Manual,
    /// Il controllo o l'installazione non sono riusciti.
    Failed,
    /// Compilazione di sviluppo: non si controlla.
    Off,
}

#[derive(Clone, Serialize, Default, Debug)]
pub struct Status {
    pub state: State,
    /// La versione che gira.
    pub current: &'static str,
    /// Quella nuova, se c'è.
    pub version: Option<String>,
    pub error: Option<String>,
    /// Ora dell'ultimo controllo finito (millisecondi dal 1970).
    pub checked_at: Option<i64>,
}

fn can_install_itself() -> bool {
    !cfg!(target_os = "linux") || std::env::var_os("APPIMAGE").is_some()
}

fn publish(app: &AppHandle, shared: &Shared, state: State, version: Option<String>, error: Option<String>) {
    let status = {
        let mut s = shared.update.lock().unwrap();
        s.state = state;
        s.current = env!("CARGO_PKG_VERSION");
        if state != State::Checking {
            s.version = version;
            s.error = error;
            if state != State::Off {
                s.checked_at = Some(chrono::Utc::now().timestamp_millis());
            }
        }
        s.clone()
    };
    let _ = app.emit("update-status", status);
}

/// Nelle compilazioni di sviluppo non si controlla: sostituirebbero sé stesse con la release.
pub fn spawn(app: AppHandle, shared: Arc<Shared>) {
    if cfg!(debug_assertions) {
        publish(&app, &shared, State::Off, None, None);
        return;
    }
    shared.update.lock().unwrap().current = env!("CARGO_PKG_VERSION");
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK);
        loop {
            check(&app, &shared);
            std::thread::sleep(EVERY);
        }
    });
}

/// Dal pulsante «Controlla ora»: senza far aspettare la finestra.
pub fn check_now(app: AppHandle, shared: Arc<Shared>) {
    if cfg!(debug_assertions) {
        return publish(&app, &shared, State::Off, None, None);
    }
    std::thread::spawn(move || check(&app, &shared));
}

/// Un controllo alla volta: due installazioni insieme si rovinerebbero a vicenda.
fn check(app: &AppHandle, shared: &Arc<Shared>) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    publish(app, shared, State::Checking, None, None);
    let result = tauri::async_runtime::block_on(update(app, shared));
    remember(app, shared, result.is_ok());
    if let Err(e) = result {
        eprintln!("aggiornamento non riuscito: {e}");
        let version = shared.update.lock().unwrap().version.clone();
        publish(app, shared, State::Failed, version, Some(e.to_string()));
    }
    BUSY.store(false, Ordering::SeqCst);
}

fn save(shared: &Shared) {
    shared.history.lock().unwrap().save();
    shared.cfg.lock().unwrap().save();
}

async fn update(app: &AppHandle, shared: &Arc<Shared>) -> tauri_plugin_updater::Result<()> {
    // su Windows l'installazione chiude il processo senza passare da RunEvent::Exit
    let before = shared.clone();
    let updater = app.updater_builder().on_before_exit(move || save(&before)).build()?;
    let Some(found) = updater.check().await? else {
        publish(app, shared, State::Latest, None, None);
        return Ok(());
    };
    let version = Some(found.version.clone());
    if !can_install_itself() {
        publish(app, shared, State::Manual, version, None);
        return Ok(());
    }
    publish(app, shared, State::Installing, version, None);
    found.download_and_install(|_, _| {}, || {}).await?;
    save(shared);
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_start_is_not_an_update_but_coming_from_an_older_version_is() {
        assert!(!Record::default().start("0.4.1", false));
        assert!(Record::default().start("0.4.1", true));
        let mut r = Record { version: "0.4.1".into(), failing_since: Some(1) };
        assert!(!r.start("0.4.1", true));
        assert_eq!(r.failing_since, Some(1));
        assert!(r.start("0.4.2", true));
        assert_eq!((r.version.as_str(), r.failing_since), ("0.4.2", None));
    }

    #[test]
    fn failures_count_from_the_first_one_and_a_good_check_clears_them() {
        let mut r = Record::default();
        r.checked(false, 0);
        r.checked(false, 6 * DAY_MS);
        assert_eq!(r.stale_days(6 * DAY_MS), None);
        assert_eq!(r.stale_days(7 * DAY_MS), Some(7));
        r.checked(true, 8 * DAY_MS);
        assert_eq!(r.stale_days(30 * DAY_MS), None);
    }
}
