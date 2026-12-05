//! Vetro "alla iOS": il widget sta sul desktop, quindi dietro c'è solo lo sfondo.
//! Invece degli effetti di Windows (che senza focus diventano grigi e ignorano gli
//! angoli arrotondati) si prende lo sfondo del monitor, lo si dispone come lo dispone
//! Windows, lo si rimpicciolisce e sfoca: il CSS lo mette sotto il widget nella
//! posizione esatta.

use base64::Engine;
use image::{imageops, imageops::FilterType, DynamicImage, Rgb, RgbImage};
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::spawn;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::spawn;

/// Fattore di riduzione: lo sfondo sfocato non ha bisogno di dettaglio.
const Q: u32 = 4;
const SIGMA: f32 = 7.0;

#[derive(Clone, Serialize, Debug, Default)]
pub struct Backdrop {
    /// data:image/jpeg;base64,...
    pub url: String,
    /// Rettangolo del monitor in pixel fisici.
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Center,
    Tile,
    Stretch,
    Fit,
    Fill,
    Span,
}

#[derive(Clone, Copy, Debug)]
pub struct R {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Ricostruisce, a 1/Q della risoluzione, ciò che Windows mostra su quel monitor.
pub fn compose(img: Option<&DynamicImage>, fit: Fit, bg: [u8; 3], mon: R, virt: R) -> RgbImage {
    let tw = (mon.w / Q).max(1);
    let th = (mon.h / Q).max(1);
    let mut canvas = RgbImage::from_pixel(tw, th, Rgb(bg));
    let Some(img) = img else { return canvas };
    let (iw, ih) = (img.width().max(1), img.height().max(1));
    let overlay = |canvas: &mut RgbImage, part: &DynamicImage, x: i64, y: i64| {
        imageops::overlay(canvas, &part.to_rgb8(), x, y);
    };
    match fit {
        Fit::Fill => return img.resize_to_fill(tw, th, FilterType::Triangle).to_rgb8(),
        Fit::Stretch => return img.resize_exact(tw, th, FilterType::Triangle).to_rgb8(),
        Fit::Fit => {
            let s = (tw as f64 / iw as f64).min(th as f64 / ih as f64);
            let (w, h) = (((iw as f64 * s).round() as u32).max(1), ((ih as f64 * s).round() as u32).max(1));
            let part = img.resize_exact(w, h, FilterType::Triangle);
            overlay(&mut canvas, &part, (tw as i64 - w as i64) / 2, (th as i64 - h as i64) / 2);
        }
        Fit::Center => {
            let (w, h) = ((iw / Q).max(1), (ih / Q).max(1));
            let part = img.resize_exact(w, h, FilterType::Triangle);
            overlay(&mut canvas, &part, (tw as i64 - w as i64) / 2, (th as i64 - h as i64) / 2);
        }
        Fit::Tile => {
            let (w, h) = ((iw / Q).max(1), (ih / Q).max(1));
            let part = img.resize_exact(w, h, FilterType::Triangle);
            let mut y = 0i64;
            while y < th as i64 {
                let mut x = 0i64;
                while x < tw as i64 {
                    overlay(&mut canvas, &part, x, y);
                    x += w as i64;
                }
                y += h as i64;
            }
        }
        Fit::Span => {
            let vw = (virt.w / Q).max(1);
            let vh = (virt.h / Q).max(1);
            let all = img.resize_to_fill(vw, vh, FilterType::Triangle);
            let cx = (((mon.x - virt.x).max(0) as u32) / Q).min(vw.saturating_sub(1));
            let cy = (((mon.y - virt.y).max(0) as u32) / Q).min(vh.saturating_sub(1));
            let part = all.crop_imm(cx, cy, tw.min(vw - cx), th.min(vh - cy));
            overlay(&mut canvas, &part, 0, 0);
        }
    }
    canvas
}

pub fn encode(img: &RgbImage) -> Option<String> {
    let blurred = DynamicImage::ImageRgb8(img.clone()).fast_blur(SIGMA);
    let mut buf = std::io::Cursor::new(Vec::new());
    blurred.to_rgb8().write_to(&mut buf, image::ImageFormat::Jpeg).ok()?;
    Some(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(buf.into_inner())
    ))
}

pub struct Source {
    pub path: String,
    pub fit: Fit,
    pub bg: [u8; 3],
    pub mon: R,
    pub virt: R,
}

/// Ciclo comune: ogni 4 s chiede alla piattaforma sfondo e disposizione sotto il widget e, se
/// qualcosa è cambiato (immagine, presentazione, monitor, spostamenti), ricompone e sfoca.
/// `center` = centro del widget in pixel fisici, aggiornato dalla finestra.
pub fn run(
    app: &AppHandle,
    center: &Mutex<(i32, i32)>,
    out: &Mutex<Option<Backdrop>>,
    mut query: impl FnMut(i32, i32) -> Option<Source>,
) -> ! {
    let mut last_key = String::new();
    loop {
        let (px, py) = *center.lock().unwrap();
        if let Some(src) = query(px, py) {
            let mtime = std::fs::metadata(&src.path)
                .and_then(|m| m.modified())
                .map(|t| format!("{t:?}"))
                .unwrap_or_default();
            let key = format!(
                "{}|{}|{:?}|{:?}|{},{},{},{}",
                src.path, mtime, src.fit, src.bg, src.mon.x, src.mon.y, src.mon.w, src.mon.h
            );
            if key != last_key {
                let img = std::fs::read(&src.path).ok().and_then(|b| image::load_from_memory(&b).ok());
                let composed = compose(img.as_ref(), src.fit, src.bg, src.mon, src.virt);
                if let Some(url) = encode(&composed) {
                    let b = Backdrop { url, x: src.mon.x, y: src.mon.y, w: src.mon.w as i32, h: src.mon.h as i32 };
                    *out.lock().unwrap() = Some(b.clone());
                    let _ = app.emit("backdrop", &b);
                    last_key = key;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(4));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, _| if x < w / 2 { Rgb([255, 0, 0]) } else { Rgb([0, 0, 255]) }))
    }

    #[test]
    fn fill_keeps_monitor_aspect() {
        let mon = R { x: 0, y: 0, w: 1920, h: 1080 };
        let out = compose(Some(&checker(1000, 1000)), Fit::Fill, [0, 0, 0], mon, mon);
        assert_eq!((out.width(), out.height()), (480, 270));
        assert_eq!(out.get_pixel(5, 135).0, [255, 0, 0]);
        assert_eq!(out.get_pixel(475, 135).0, [0, 0, 255]);
    }

    #[test]
    fn fit_letterboxes_with_bg() {
        let mon = R { x: 0, y: 0, w: 1920, h: 1080 };
        let out = compose(Some(&checker(1000, 1000)), Fit::Fit, [9, 9, 9], mon, mon);
        assert_eq!(out.get_pixel(2, 135).0, [9, 9, 9]); // banda laterale
        assert_eq!(out.get_pixel(240, 135).0[1], 0); // dentro l'immagine
    }

    #[test]
    fn span_takes_the_right_slice() {
        let left = R { x: 0, y: 0, w: 1920, h: 1080 };
        let right = R { x: 1920, y: 0, w: 1920, h: 1080 };
        let virt = R { x: 0, y: 0, w: 3840, h: 1080 };
        let img = checker(3840, 1080);
        let a = compose(Some(&img), Fit::Span, [0, 0, 0], left, virt);
        let b = compose(Some(&img), Fit::Span, [0, 0, 0], right, virt);
        assert_eq!(a.get_pixel(240, 100).0, [255, 0, 0]);
        assert_eq!(b.get_pixel(240, 100).0, [0, 0, 255]);
    }

    #[test]
    fn no_image_is_solid_color() {
        let mon = R { x: 0, y: 0, w: 800, h: 600 };
        let out = compose(None, Fit::Fill, [10, 20, 30], mon, mon);
        assert_eq!(out.get_pixel(10, 10).0, [10, 20, 30]);
    }
}
