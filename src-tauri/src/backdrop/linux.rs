//! Sfondo del desktop su Linux: lo si legge da GSettings (Cinnamon/Linux Mint, GNOME, MATE),
//! che dà il file, la disposizione e il colore. Il rettangolo dei monitor viene da Tauri.
//! Su un desktop senza GSettings (KDE, i3, ...) non c'è sfondo: il widget resta scuro pieno.

use super::{run, Backdrop, Fit, Source, R};
use std::process::Command;
use std::sync::{Arc, Mutex};
use tauri::AppHandle;

fn gsettings(schema: &str, key: &str) -> Option<String> {
    let out = Command::new("gsettings").args(["get", schema, key]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `'valore'` → `valore` (GSettings stampa le stringhe tra apici).
fn unquote(s: &str) -> &str {
    s.trim().trim_matches('\'').trim_matches('"')
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = ((b[i + 1] as char).to_digit(16), (b[i + 2] as char).to_digit(16)) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `file:///home/x/a%20b.jpg` → `/home/x/a b.jpg`; un percorso semplice resta com'è.
fn uri_to_path(uri: &str) -> String {
    let u = unquote(uri);
    match u.strip_prefix("file://") {
        Some(p) => percent_decode(p),
        None => u.to_string(),
    }
}

fn fit_from(option: &str) -> Option<Fit> {
    match unquote(option) {
        "zoom" => Some(Fit::Fill),
        "centered" => Some(Fit::Center),
        "scaled" => Some(Fit::Fit),
        "stretched" => Some(Fit::Stretch),
        "spanned" => Some(Fit::Span),
        "wallpaper" => Some(Fit::Tile),
        _ => None, // «none»: solo il colore
    }
}

/// `#rrggbb` → [r, g, b].
fn parse_color(s: &str) -> Option<[u8; 3]> {
    let h = unquote(s).strip_prefix('#')?;
    if h.len() < 6 {
        return None;
    }
    let v = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([v(0)?, v(2)?, v(4)?])
}

/// (file, disposizione, colore). Con la disposizione «none» il file resta vuoto: solo colore.
fn wallpaper_settings() -> Option<(String, Fit, [u8; 3])> {
    // schema, chiave del file, ha la variante scura
    let dark = gsettings("org.gnome.desktop.interface", "color-scheme").is_some_and(|v| v.contains("dark"));
    for (schema, uri_key) in [
        ("org.cinnamon.desktop.background", "picture-uri"),
        ("org.gnome.desktop.background", if dark { "picture-uri-dark" } else { "picture-uri" }),
        ("org.mate.background", "picture-filename"),
    ] {
        let Some(uri) = gsettings(schema, uri_key) else { continue };
        let bg = gsettings(schema, "primary-color").and_then(|c| parse_color(&c)).unwrap_or([0, 0, 0]);
        let fit = gsettings(schema, "picture-options").and_then(|o| fit_from(&o));
        return Some(match fit {
            Some(f) => (uri_to_path(&uri), f, bg),
            None => (String::new(), Fit::Fill, bg),
        });
    }
    None
}

/// Rettangoli dei monitor (pixel fisici) e quello che li contiene tutti.
fn monitor_rects(app: &AppHandle) -> Vec<R> {
    app.available_monitors()
        .map(|ms| ms.iter().map(|m| R { x: m.position().x, y: m.position().y, w: m.size().width, h: m.size().height }).collect())
        .unwrap_or_default()
}

fn query(app: &AppHandle, px: i32, py: i32) -> Option<Source> {
    let mons = monitor_rects(app);
    let first = *mons.first()?;
    let mon = *mons
        .iter()
        .find(|r| px >= r.x && py >= r.y && px < r.x + r.w as i32 && py < r.y + r.h as i32)
        .unwrap_or(&first);
    let vx = mons.iter().map(|m| m.x).min()?;
    let vy = mons.iter().map(|m| m.y).min()?;
    let vr = mons.iter().map(|m| m.x + m.w as i32).max()?;
    let vb = mons.iter().map(|m| m.y + m.h as i32).max()?;
    let virt = R { x: vx, y: vy, w: (vr - vx) as u32, h: (vb - vy) as u32 };
    let (path, fit, bg) = wallpaper_settings()?;
    Some(Source { path, fit, bg, mon, virt })
}

/// Thread che tiene aggiornato lo sfondo sfocato (cambio sfondo, monitor, spostamenti).
pub fn spawn(app: AppHandle, center: Arc<Mutex<(i32, i32)>>, out: Arc<Mutex<Option<Backdrop>>>) {
    std::thread::spawn(move || {
        if Command::new("gsettings").arg("--version").output().is_err() {
            eprintln!("gsettings non disponibile: niente sfondo sfocato, il widget resta scuro");
            return;
        }
        run(&app, &center, &out, |px, py| query(&app, px, py));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_with_spaces_and_accents() {
        assert_eq!(uri_to_path("'file:///home/g/Immagini/Il%20mio%20sfondo%C3%A8.jpg'"), "/home/g/Immagini/Il mio sfondoè.jpg");
        assert_eq!(uri_to_path("'/usr/share/backgrounds/a.png'"), "/usr/share/backgrounds/a.png");
        assert_eq!(uri_to_path("'file:///a%2'"), "/a%2"); // sequenza troncata: resta com'è
    }

    #[test]
    fn options_map_to_fits() {
        assert_eq!(fit_from("'zoom'"), Some(Fit::Fill));
        assert_eq!(fit_from("'scaled'"), Some(Fit::Fit));
        assert_eq!(fit_from("'wallpaper'"), Some(Fit::Tile));
        assert_eq!(fit_from("'none'"), None);
    }

    #[test]
    fn color_parses() {
        assert_eq!(parse_color("'#023c88'"), Some([2, 60, 136]));
        assert_eq!(parse_color("'red'"), None);
    }
}
