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

use crate::engine::Shared;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

pub const RELEASES: &str = "https://github.com/Flaeren/wattglass/releases/latest";

const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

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
    if let Err(e) = tauri::async_runtime::block_on(update(app, shared)) {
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
