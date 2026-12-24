#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backdrop;
mod close;
mod cpu;
mod config;
mod engine;
mod history;
mod invoice;
mod lang;
mod memory;
mod ocr;
mod platform;
mod sensors;
mod shelly;
mod tariff;
mod updater;

use config::{BillInfo, Config};
use engine::{HwInfo, Shared, Snapshot};
use std::sync::Arc;
use tauri::{
    ipc::{InvokeBody, Request},
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, PhysicalPosition, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

type S<'a> = State<'a, Arc<Shared>>;

#[derive(Clone, serde::Serialize)]
struct BackdropState {
    backdrop: Option<backdrop::Backdrop>,
    x: i32,
    y: i32,
    on_top: bool,
}

#[tauri::command]
fn get_backdrop(s: S) -> BackdropState {
    let (x, y) = *s.widget_pos.lock().unwrap();
    BackdropState {
        backdrop: s.backdrop.lock().unwrap().clone(),
        x,
        y,
        on_top: s.cfg.lock().unwrap().always_on_top,
    }
}

const WIDGET_W: f64 = 320.0;
/// Pannellino prestazioni (CPU e memoria) sopra la scheda dei consumi, nella stessa finestra.
/// Altezze e raggi devono combaciare con widget.css (--perf-h, --gap) e common.css (--radius).
const PERF_H: f64 = 128.0;
const PERF_GAP: f64 = 10.0;
#[cfg_attr(not(windows), allow(dead_code))]
const PERF_RADIUS: f64 = 22.0;
const CARD_H: f64 = 473.0;
const WIDGET_H: f64 = PERF_H + PERF_GAP + CARD_H;
#[cfg_attr(not(windows), allow(dead_code))]
const WIDGET_RADIUS: f64 = 26.0;

// ---------------------------------------------------------------- comandi

#[tauri::command]
fn get_snapshot(s: S) -> Snapshot {
    s.live.lock().unwrap().clone()
}

#[tauri::command]
fn get_spark(s: S) -> Vec<(i64, f32)> {
    s.spark.lock().unwrap().iter().copied().collect()
}

/// async: l'elenco dei processi non deve fermare la finestra.
#[tauri::command]
async fn memory_breakdown() -> Option<memory::Breakdown> {
    tauri::async_runtime::spawn_blocking(memory::read).await.ok().flatten()
}

/// Come `memory_breakdown`, per la CPU. La prima chiamata aspetta mezzo secondo per avere due letture.
#[tauri::command]
async fn cpu_breakdown() -> Option<cpu::Breakdown> {
    tauri::async_runtime::spawn_blocking(cpu::read).await.ok().flatten()
}

/// La X dell'elenco: senza `force` chiede al programma di chiudersi, con `force` lo termina.
#[tauri::command]
async fn close_program(name: String, force: bool) -> close::Outcome {
    tauri::async_runtime::spawn_blocking(move || close::close(&name, force))
        .await
        .unwrap_or(close::Outcome::Denied)
}

#[tauri::command]
fn get_config(s: S) -> Config {
    s.cfg.lock().unwrap().clone()
}

/// "it" o "en": la lingua in uso adesso.
#[tauri::command]
fn get_lang() -> &'static str {
    lang::code()
}

#[tauri::command]
fn get_update_status(s: S) -> updater::Status {
    s.update.lock().unwrap().clone()
}

#[tauri::command]
fn update_notice(s: S) -> Option<updater::Notice> {
    s.update_memory.lock().unwrap().take_notice()
}

#[tauri::command]
fn check_updates(app: AppHandle, s: S) {
    updater::check_now(app, s.inner().clone());
}

/// La pagina delle release nel browser, per le copie che non si aggiornano da sole.
#[tauri::command]
fn open_releases() -> Result<(), String> {
    platform::open_url(updater::RELEASES)
}

#[tauri::command]
fn get_hw(s: S) -> HwInfo {
    s.hw.lock().unwrap().clone()
}

#[tauri::command]
fn get_days(s: S, n: usize) -> Vec<(String, history::DayRecord)> {
    s.history.lock().unwrap().last_days(n.min(366))
}

/// Scrive lo storico in un CSV (per Excel). Con `path` vuoto lo salva in Download (Scaricati) come
/// `wattglass-storico-AAAA-MM-GG.csv`. Restituisce il file scritto e il numero di giorni.
#[tauri::command]
fn export_history(s: S, path: String) -> Result<(String, usize), String> {
    let path = if path.trim().is_empty() {
        let day = chrono::Local::now().format("%Y-%m-%d");
        let name = lang::trf!("wattglass-storico-{}.csv", "wattglass-history-{}.csv", day);
        platform::downloads_dir()?.join(name).to_string_lossy().into_owned()
    } else {
        path
    };
    let h = s.history.lock().unwrap();
    std::fs::write(&path, h.to_csv()).map_err(|e| e.to_string())?;
    Ok((path, h.days.len()))
}

#[tauri::command]
fn save_config(app: AppHandle, s: S, mut cfg: Config) -> Result<Config, String> {
    cfg.sanitize();
    // posizione del widget: la gestisce solo l'evento di spostamento
    {
        let old = s.cfg.lock().unwrap();
        cfg.widget_x = old.widget_x;
        cfg.widget_y = old.widget_y;
    }
    platform::set_autostart(cfg.autostart)?;
    if let Some(w) = app.get_webview_window("widget") {
        apply_layer(&w, cfg.always_on_top);
    }
    *s.shelly_cfg.lock().unwrap() = (cfg.shelly_host.clone(), cfg.precise_enabled);
    cfg.save();
    *s.cfg.lock().unwrap() = cfg.clone();
    lang::set(&cfg.language);
    apply_language(&app);
    let _ = app.emit("config", &cfg);
    Ok(cfg)
}

/// Il PDF arriva come byte grezzi (niente JSON gigante).
#[tauri::command]
async fn parse_bill(request: Request<'_>) -> Result<tariff::BillParse, String> {
    let bytes = match request.body() {
        InvokeBody::Raw(b) => b.clone(),
        _ => return Err(crate::lang::tr("File non ricevuto.", "File not received.").into()),
    };
    if bytes.len() > 30 * 1024 * 1024 {
        return Err(crate::lang::tr("File troppo grande (oltre 30 MB).", "File too large (over 30 MB).").into());
    }
    tauri::async_runtime::spawn_blocking(move || tariff::parse_bill_file(&bytes))
        .await
        .map_err(|e| e.to_string())?
}

/// Prezzo usato dal widget: se c'è il prezzo per kWh della bolletta, il costo di un kWh in più
/// (quota consumi + accisa, con l'IVA); altrimenti la media totale / kWh.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn apply_bill(
    app: AppHandle,
    s: S,
    total_eur: f64,
    kwh: f64,
    energy_price: Option<f64>,
    excise: Option<f64>,
    vat_pct: Option<f64>,
    period: Option<String>,
) -> Result<Config, String> {
    if !(total_eur > 0.0 && kwh > 0.0) {
        return Err(crate::lang::tr("Servono importo e kWh maggiori di zero.", "Amount and kWh must be greater than zero.").into());
    }
    let energy = energy_price.filter(|v| *v > 0.0);
    let excise = excise.filter(|v| *v >= 0.0).unwrap_or(0.0);
    let vat = vat_pct.filter(|v| (0.0..=30.0).contains(v)).unwrap_or(tariff::DEFAULT_VAT);
    let price = match energy {
        Some(e) => tariff::marginal_price(e, excise, vat),
        None => total_eur / kwh,
    };
    if !(0.03..3.0).contains(&price) {
        return Err(lang::trf!("Il prezzo risultante ({price:.3} €/kWh) non è plausibile: controlla i numeri.", "The resulting price ({price:.3} €/kWh) is not plausible: check the figures."));
    }
    let mut cfg = s.cfg.lock().unwrap().clone();
    cfg.tariff.price = (price * 10000.0).round() / 10000.0;
    cfg.tariff.bands = false;
    cfg.tariff.bill = Some(BillInfo {
        total_eur,
        kwh,
        period,
        loaded_at: chrono::Local::now().format("%d/%m/%Y").to_string(),
        energy_price: energy.unwrap_or(0.0),
        excise: if energy.is_some() { excise } else { 0.0 },
        vat_pct: if energy.is_some() { vat } else { 0.0 },
    });
    save_config(app, s, cfg)
}

#[tauri::command]
async fn test_shelly(host: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || shelly::probe(&host))
        .await
        .map_err(|e| e.to_string())?
        .map(|(w, label)| format!("{label}: {w:.1} W"))
}

/// async di proposito: su Windows creare una finestra in un comando sincrono
/// (o in un gestore di eventi) blocca WebView2.
#[tauri::command]
async fn open_settings(app: AppHandle) {
    show_settings(&app);
}

/// Dal menu dell'icona (gestore di eventi) la finestra va creata fuori dal gestore.
fn open_settings_detached(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || show_settings(&app));
}

#[tauri::command]
fn start_drag(window: tauri::Window) {
    let _ = window.start_dragging();
}

#[tauri::command]
fn close_window(window: tauri::Window) {
    if window.label() == "settings" {
        let _ = window.destroy();
    } else {
        let _ = window.hide();
    }
}

#[tauri::command]
fn show_window(window: tauri::Window) {
    let _ = window.show();
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

// ---------------------------------------------------------------- finestre

fn apply_layer(w: &WebviewWindow, on_top: bool) {
    let _ = w.set_always_on_top(on_top);
    let _ = w.set_always_on_bottom(!on_top);
}

fn position_is_visible(app: &AppHandle, x: i32, y: i32) -> bool {
    app.available_monitors()
        .map(|ms| {
            ms.iter().any(|m| {
                let p = m.position();
                let sz = m.size();
                x >= p.x - 50 && y >= p.y - 10 && x < p.x + sz.width as i32 - 80 && y < p.y + sz.height as i32 - 80
            })
        })
        .unwrap_or(false)
}

/// In basso a destra sopra la barra delle applicazioni: in alto a destra di solito
/// ci sono le icone del desktop.
fn default_position(app: &AppHandle) -> PhysicalPosition<i32> {
    if let Ok(Some(m)) = app.primary_monitor() {
        let scale = m.scale_factor();
        let wa = m.work_area();
        let x = wa.position.x + wa.size.width as i32 - ((WIDGET_W + 24.0) * scale) as i32;
        let y = wa.position.y + wa.size.height as i32 - ((WIDGET_H + 24.0) * scale) as i32;
        return PhysicalPosition::new(x, y);
    }
    PhysicalPosition::new(100, 100)
}

/// Tiene il widget intero dentro l'area di lavoro del suo monitor (sopra la barra delle
/// applicazioni). Serve quando la finestra cambia altezza: con il pannellino prestazioni
/// (17/11/2026) è cresciuta di 110 px e dalla posizione salvata usciva sotto lo schermo.
fn clamp_to_work_area(app: &AppHandle, x: i32, y: i32) -> PhysicalPosition<i32> {
    let Ok(ms) = app.available_monitors() else { return PhysicalPosition::new(x, y) };
    let Some(m) = ms.iter().find(|m| {
        let p = m.position();
        let s = m.size();
        x >= p.x && x < p.x + s.width as i32 && y >= p.y && y < p.y + s.height as i32
    }) else {
        return PhysicalPosition::new(x, y);
    };
    let scale = m.scale_factor();
    let wa = m.work_area();
    let (w, h) = ((WIDGET_W * scale).round() as i32, (WIDGET_H * scale).round() as i32);
    let max_x = wa.position.x + wa.size.width as i32 - w;
    let max_y = wa.position.y + wa.size.height as i32 - h;
    PhysicalPosition::new(x.min(max_x).max(wa.position.x), y.min(max_y).max(wa.position.y))
}

#[derive(Clone, serde::Serialize)]
struct WidgetPos {
    x: i32,
    y: i32,
}

fn publish_widget_pos(app: &AppHandle, shared: &Shared, x: i32, y: i32, scale: f64) {
    *shared.widget_pos.lock().unwrap() = (x, y);
    *shared.widget_center.lock().unwrap() =
        (x + (WIDGET_W * scale / 2.0) as i32, y + (WIDGET_H * scale / 2.0) as i32);
    let _ = app.emit_to("widget", "widget-pos", WidgetPos { x, y });
}

fn build_widget(app: &AppHandle, shared: &Arc<Shared>) -> tauri::Result<()> {
    let cfg = shared.cfg.lock().unwrap().clone();
    let w = WebviewWindowBuilder::new(app, "widget", WebviewUrl::App("widget.html".into()))
        .title("Wattglass")
        .inner_size(WIDGET_W, WIDGET_H)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .skip_taskbar(true)
        .visible(false)
        .build()?;
    let pos = match (cfg.widget_x, cfg.widget_y) {
        (Some(x), Some(y)) if position_is_visible(app, x, y) => clamp_to_work_area(app, x, y),
        _ => default_position(app),
    };
    let _ = w.set_position(pos);
    apply_layer(&w, cfg.always_on_top);
    platform::round_window(&w);
    let scale = w.scale_factor().unwrap_or(1.0);
    publish_widget_pos(app, shared, pos.x, pos.y, scale);

    let sh = shared.clone();
    let w2 = w.clone();
    let app2 = app.clone();
    w.on_window_event(move |e| match e {
        WindowEvent::Moved(p) => {
            {
                let mut c = sh.cfg.lock().unwrap();
                c.widget_x = Some(p.x);
                c.widget_y = Some(p.y);
            }
            let scale = w2.scale_factor().unwrap_or(1.0);
            publish_widget_pos(&app2, &sh, p.x, p.y, scale);
        }
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => platform::round_window(&w2),
        _ => {}
    });
    Ok(())
}

fn settings_title() -> &'static str {
    lang::tr("Wattglass – Impostazioni", "Wattglass – Settings")
}

fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let toggle = MenuItem::with_id(app, "toggle", lang::tr("Mostra / nascondi widget", "Show / hide widget"), true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", lang::tr("Impostazioni…", "Settings…"), true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", lang::tr("Esci", "Quit"), true, None::<&str>)?;
    Menu::with_items(app, &[&toggle, &settings, &sep, &quit])
}

/// Dopo un cambio di lingua: menu dell'icona e titolo delle impostazioni (i testi delle finestre
/// li cambiano le finestre stesse).
fn apply_language(app: &AppHandle) {
    if let (Some(tray), Ok(menu)) = (app.tray_by_id("tray"), tray_menu(app)) {
        let _ = tray.set_menu(Some(menu));
    }
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.set_title(settings_title());
    }
}

fn show_settings(app: &AppHandle) {
    // Più clic ravvicinati arrivano da thread diversi: senza il blocco passano tutti il
    // controllo «esiste già?» prima che la prima finestra sia registrata (riprodotto il
    // 19/11/2026: 4 chiamate = 4 finestre).
    static OPENING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = OPENING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    if let Ok(w) = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title(settings_title())
        .inner_size(560.0, 720.0)
        .min_inner_size(480.0, 520.0)
        .decorations(false)
        .transparent(true)
        .shadow(true)
        .center()
        .visible(false)
        .build()
    {
        platform::acrylic_window(&w);
    }
}

fn toggle_widget(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("widget") {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
        } else {
            let _ = w.show();
        }
    }
}

fn main() {
    if platform::already_running() {
        return;
    }
    let mut cfg = Config::load();
    cfg.sanitize();
    lang::set(&cfg.language);
    let shared = Arc::new(Shared::new(cfg));

    sensors::spawn_monitor_watcher(shared.monitors.clone());
    sensors::spawn_display_state_listener();
    shelly::spawn_poller(shared.shelly_cfg.clone(), shared.shelly.clone());

    // l'avvio automatico deve puntare alla copia che sta girando (per esempio dopo il passaggio
    // dall'eseguibile sciolto alla versione installata)
    if !cfg!(debug_assertions) && shared.cfg.lock().unwrap().autostart {
        let _ = platform::set_autostart(true);
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(shared.clone())
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_backdrop,
            get_spark,
            memory_breakdown,
            cpu_breakdown,
            close_program,
            get_config,
            get_hw,
            get_lang,
            get_update_status,
            check_updates,
            update_notice,
            open_releases,
            get_days,
            export_history,
            save_config,
            parse_bill,
            apply_bill,
            test_shelly,
            open_settings,
            start_drag,
            close_window,
            show_window,
            quit
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let shared = app.state::<Arc<Shared>>().inner().clone();
            build_widget(&handle, &shared)?;
            backdrop::spawn(handle.clone(), shared.widget_center.clone(), shared.backdrop.clone());
            updater::spawn(handle.clone(), shared.clone());
            engine::spawn(handle.clone(), shared);

            let menu = tray_menu(app.handle())?;
            let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?;
            TrayIconBuilder::with_id("tray")
                .icon(icon)
                .tooltip("Wattglass")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "toggle" => toggle_widget(app),
                    "settings" => open_settings_detached(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        toggle_widget(tray.app_handle());
                    }
                })
                .build(app)?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("avvio di Wattglass fallito");

    app.run(move |_app, event| match event {
        // Chiudere le finestre non chiude l'app: resta nell'area di notifica.
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        RunEvent::Exit => {
            shared.history.lock().unwrap().save();
            shared.cfg.lock().unwrap().save();
        }
        _ => {}
    });
}
