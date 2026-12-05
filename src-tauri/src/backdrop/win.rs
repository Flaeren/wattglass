//! Sfondo del desktop su Windows: `IDesktopWallpaper` dà immagine, disposizione, colore e
//! rettangolo di ogni monitor (riempi/adatta/estendi/affianca/centra/intervallo).

use super::{run, Backdrop, Fit, Source, R};
use std::sync::{Arc, Mutex};
use tauri::AppHandle;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    DesktopWallpaper, IDesktopWallpaper, DWPOS_CENTER, DWPOS_FILL, DWPOS_FIT, DWPOS_SPAN, DWPOS_STRETCH, DWPOS_TILE,
};

impl From<RECT> for R {
    fn from(r: RECT) -> Self {
        R { x: r.left, y: r.top, w: (r.right - r.left).max(0) as u32, h: (r.bottom - r.top).max(0) as u32 }
    }
}

unsafe fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = unsafe { p.to_string().unwrap_or_default() };
    unsafe { CoTaskMemFree(Some(p.0 as _)) };
    s
}

/// Interroga Windows: sfondo, disposizione e rettangolo del monitor sotto il punto (px, py).
fn query(dw: &IDesktopWallpaper, px: i32, py: i32) -> Option<Source> {
    unsafe {
        let n = dw.GetMonitorDevicePathCount().ok()?;
        let mut mons = Vec::new();
        for i in 0..n {
            let Ok(idp) = dw.GetMonitorDevicePathAt(i) else { continue };
            let id = take(idp);
            let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
            let Ok(rect) = dw.GetMonitorRECT(PCWSTR(wide.as_ptr())) else { continue };
            let r = R::from(rect);
            if r.w > 0 && r.h > 0 {
                mons.push((wide, r));
            }
        }
        if mons.is_empty() {
            return None;
        }
        let vx = mons.iter().map(|m| m.1.x).min()?;
        let vy = mons.iter().map(|m| m.1.y).min()?;
        let vr = mons.iter().map(|m| m.1.x + m.1.w as i32).max()?;
        let vb = mons.iter().map(|m| m.1.y + m.1.h as i32).max()?;
        let virt = R { x: vx, y: vy, w: (vr - vx) as u32, h: (vb - vy) as u32 };
        let (wide, mon) = mons
            .iter()
            .find(|(_, r)| px >= r.x && py >= r.y && px < r.x + r.w as i32 && py < r.y + r.h as i32)
            .unwrap_or(&mons[0])
            .clone();
        let path = dw.GetWallpaper(PCWSTR(wide.as_ptr())).map(|p| take(p)).unwrap_or_default();
        let fit = match dw.GetPosition().unwrap_or(DWPOS_FILL) {
            DWPOS_CENTER => Fit::Center,
            DWPOS_TILE => Fit::Tile,
            DWPOS_STRETCH => Fit::Stretch,
            DWPOS_FIT => Fit::Fit,
            DWPOS_SPAN => Fit::Span,
            _ => Fit::Fill,
        };
        let c = dw.GetBackgroundColor().map(|c| c.0).unwrap_or(0);
        let bg = [(c & 0xff) as u8, ((c >> 8) & 0xff) as u8, ((c >> 16) & 0xff) as u8];
        Some(Source { path, fit, bg, mon, virt })
    }
}

/// Thread che tiene aggiornato lo sfondo sfocato (presentazione, cambio monitor, spostamenti).
pub fn spawn(app: AppHandle, center: Arc<Mutex<(i32, i32)>>, out: Arc<Mutex<Option<Backdrop>>>) {
    std::thread::spawn(move || {
        let dw: IDesktopWallpaper = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            match CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("IDesktopWallpaper non disponibile: {e}");
                    return;
                }
            }
        };
        run(&app, &center, &out, |px, py| query(&dw, px, py));
    });
}
