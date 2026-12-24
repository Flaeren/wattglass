use crate::{PERF_GAP, PERF_H, PERF_RADIUS, WIDGET_RADIUS};
use std::path::PathBuf;
use tauri::window::{Effect, EffectsBuilder};
use tauri::WebviewWindow;

/// Cartella dei dati dell'utente (`%APPDATA%`).
pub fn config_base() -> PathBuf {
    std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."))
}

/// Cartella Download dell'utente.
pub fn downloads_dir() -> Result<PathBuf, String> {
    let home = std::env::var("USERPROFILE").map_err(|e| e.to_string())?;
    Ok(PathBuf::from(home).join("Downloads"))
}

/// Impostazioni: Acrylic vero di Windows 11 con angoli nativi.
/// (Il widget no: provato il 16/11/2026 su Windows 26300, il "Blur" dà nero, l'Acrylic
/// diventa grigio pieno appena la finestra perde il focus e nessuno dei due rispetta
/// gli angoli arrotondati. Il widget usa lo sfondo sfocato, vedi backdrop.)
pub fn acrylic_window(w: &WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
    let _ = w.set_effects(EffectsBuilder::new().effect(Effect::Acrylic).build());
    if let Ok(h) = w.hwnd() {
        let pref = DWMWCP_ROUND;
        unsafe {
            let _ = DwmSetWindowAttribute(
                HWND(h.0 as _),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const _ as *const _,
                std::mem::size_of_val(&pref) as u32,
            );
        }
    }
}

/// Ritaglia la finestra del widget con gli stessi angoli del CSS: due vetri (prestazioni
/// sopra, consumi sotto), fuori dai vetri i clic passano al desktop. Raggio di 1 px più
/// piccolo del CSS, così la regione (che non ha antialiasing) non mangia il bordo sfumato.
pub fn round_window(w: &WebviewWindow) {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{ClientToScreen, CombineRgn, CreateRoundRectRgn, DeleteObject, SetWindowRgn, RGN_OR};
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect};
    let Ok(h) = w.hwnd() else { return };
    let hwnd = HWND(h.0 as _);
    let scale = w.scale_factor().unwrap_or(1.0);
    unsafe {
        let mut wr = RECT::default();
        let mut cr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() || GetClientRect(hwnd, &mut cr).is_err() {
            return;
        }
        let mut origin = POINT { x: 0, y: 0 };
        let _ = ClientToScreen(hwnd, &mut origin);
        // coordinate della regione: relative all'angolo della finestra (bordi invisibili inclusi)
        let ox = origin.x - wr.left;
        let oy = origin.y - wr.top;
        let px = |v: f64| (v * scale).round() as i32;
        let d = |r: f64| px((r - 1.0).max(0.0) * 2.0);
        let perf_bottom = oy + px(PERF_H);
        let card_top = oy + px(PERF_H + PERF_GAP);
        let perf = CreateRoundRectRgn(ox, oy, ox + cr.right + 1, perf_bottom + 1, d(PERF_RADIUS), d(PERF_RADIUS));
        let card = CreateRoundRectRgn(ox, card_top, ox + cr.right + 1, oy + cr.bottom + 1, d(WIDGET_RADIUS), d(WIDGET_RADIUS));
        CombineRgn(Some(perf), Some(perf), Some(card), RGN_OR);
        let _ = DeleteObject(card.into());
        // la regione passa al sistema: non va liberata
        SetWindowRgn(hwnd, Some(perf), true);
    }
}

/// Apre una pagina nel browser dell'utente.
pub fn open_url(url: &str) -> Result<(), String> {
    std::process::Command::new("explorer").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
        .map_err(|e| e.to_string())?;
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        key.set_value("Wattglass", &format!("\"{}\"", exe.display())).map_err(|e| e.to_string())
    } else {
        match key.delete_value("Wattglass") {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

pub fn already_running() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        // Il mutex resta aperto per tutta la vita del processo (handle non chiuso di proposito).
        let _h = CreateMutexW(None, true, w!("Local\\WattglassWidgetSingleInstance"));
        GetLastError() == ERROR_ALREADY_EXISTS
    }
}
