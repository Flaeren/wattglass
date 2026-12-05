//! Lettura del testo da bollette scansionate o fotografate (PDF senza testo, foto).
//! Su Windows con l'OCR integrato (Windows.Media.Ocr); su Linux con Tesseract e Poppler
//! (`tesseract`, `pdftoppm`), che vanno installati a parte. Il rimontaggio per righe è comune.

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{image_text, pdf_text};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{image_text, pdf_text};

pub struct Word {
    pub text: String,
    pub x: f32,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// L'OCR di Windows restituisce le tabelle a colonne: prima tutte le etichette, poi tutti gli
/// importi. Le bollette invece si leggono per righe («Totale Bolletta … 67,47 €»): si rimettono
/// insieme le parole che stanno alla stessa altezza, da sinistra a destra.
#[cfg(any(windows, test))]
pub fn rows(mut words: Vec<Word>) -> String {
    if words.is_empty() {
        return String::new();
    }
    let mut hs: Vec<f32> = words.iter().map(|w| w.h).collect();
    hs.sort_by(|a, b| a.total_cmp(b));
    let tol = hs[hs.len() / 2] * 0.55;
    words.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)));
    let mut rows: Vec<(f32, Vec<Word>)> = Vec::new();
    for w in words {
        let yc = w.y + w.h / 2.0;
        match rows.last_mut() {
            Some((ry, row)) if (yc - *ry).abs() <= tol => {
                *ry = (*ry * row.len() as f32 + yc) / (row.len() + 1) as f32;
                row.push(w);
            }
            _ => rows.push((yc, vec![w])),
        }
    }
    let mut out = String::new();
    for (_, row) in rows {
        out.push_str(&join_row(row));
        out.push('\n');
    }
    out
}

/// Parole di una riga, da sinistra a destra: uno spazio, o tre se c'è un vuoto grande (colonna).
pub fn join_row(mut row: Vec<Word>) -> String {
    row.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut out = String::new();
    for (i, w) in row.iter().enumerate() {
        if i > 0 {
            let prev = &row[i - 1];
            out.push_str(if w.x - (prev.x + prev.w) > prev.h * 2.5 { "   " } else { " " });
        }
        out.push_str(&w.text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, x: f32, y: f32) -> Word {
        Word { text: text.into(), x, y, w: 40.0, h: 10.0 }
    }

    #[test]
    fn rows_regroup_columns_by_height() {
        // l'OCR può dare prima tutte le etichette e poi tutti gli importi
        let words = vec![w("Totale", 0.0, 0.0), w("Quota", 0.0, 30.0), w("67,47", 300.0, 1.0), w("12,00", 300.0, 31.0)];
        let t = rows(words);
        assert_eq!(t, "Totale   67,47\nQuota   12,00\n");
    }
}
