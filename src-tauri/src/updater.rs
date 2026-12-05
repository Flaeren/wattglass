//! Aggiornamenti automatici dalle release pubbliche su GitHub.
//!
//! Si controlla poco dopo l'avvio e poi ogni sei ore. Se c'è una versione nuova la si scarica, si
//! verifica la firma (chiave pubblica in tauri.conf.json), si installa e il widget riparte. Se
//! qualcosa va storto (niente rete, GitHub giù, firma sbagliata) si tiene la versione che c'è e si
//! riprova al giro dopo. L'unica richiesta che parte verso l'esterno è la lettura di latest.json.

use crate::engine::Shared;
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Nelle compilazioni di sviluppo non si controlla: sostituirebbero sé stesse con la release.
pub fn spawn(app: AppHandle, shared: Arc<Shared>) {
    if cfg!(debug_assertions) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK);
        loop {
            if let Err(e) = tauri::async_runtime::block_on(update(&app, &shared)) {
                eprintln!("aggiornamento non riuscito: {e}");
            }
            std::thread::sleep(EVERY);
        }
    });
}

fn save(shared: &Shared) {
    shared.history.lock().unwrap().save();
    shared.cfg.lock().unwrap().save();
}

async fn update(app: &AppHandle, shared: &Arc<Shared>) -> tauri_plugin_updater::Result<()> {
    // su Windows l'installazione chiude il processo senza passare da RunEvent::Exit
    let before = shared.clone();
    let updater = app.updater_builder().on_before_exit(move || save(&before)).build()?;
    if let Some(found) = updater.check().await? {
        found.download_and_install(|_, _| {}, || {}).await?;
        save(shared);
        app.restart();
    }
    Ok(())
}
