//! OCR su Linux: `tesseract` (lingua italiana) per il testo e `pdftoppm` (Poppler) per rendere
//! le pagine dei PDF scansionati. Si chiamano come programmi esterni: niente librerie da
//! collegare, ma vanno installati (`sudo apt install tesseract-ocr tesseract-ocr-ita poppler-utils`).
//! Di Tesseract si usa l'uscita TSV (parole con posizione e numero di riga), così le righe
//! delle tabelle («Totale … 67,47 €») restano intere anche se la foto è inclinata.

use super::{join_row, Word};
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Al massimo tante pagine: i numeri che servono stanno nelle prime.
const MAX_PAGES: u32 = 6;
/// Lato massimo dell'immagine data a Tesseract.
const MAX_DIM: u32 = 4000;

const INSTALL_HINT: &str = "sudo apt install tesseract-ocr tesseract-ocr-ita poppler-utils";

/// Cartella temporanea che sparisce da sola.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("wattglass-ocr-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).map_err(|e| crate::lang::trf!("Cartella temporanea non creata: {e}", "Temporary folder not created: {e}"))?;
        Ok(Self(p))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn missing(tool: &str, e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        crate::lang::trf!("Manca «{tool}»: installalo con «{}».", "“{tool}” is missing: install it with “{}”.", INSTALL_HINT)
    } else {
        crate::lang::trf!("{tool} non si avvia: {e}", "{tool} does not start: {e}")
    }
}

/// Righe TSV di Tesseract → righe di testo. Si usano le righe che Tesseract stesso riconosce
/// (blocco/paragrafo/riga, quindi seguono la linea di base anche se la foto è inclinata) e non
/// il raggruppamento per altezza di Windows. Livello 5 = parola, conf < 0 = non è testo.
fn tsv_lines(tsv: &str) -> String {
    let mut lines: Vec<((String, String, String), Vec<Word>)> = Vec::new();
    for l in tsv.lines().skip(1) {
        let c: Vec<&str> = l.split('\t').collect();
        if c.len() < 12 || c[0] != "5" || c[10].parse::<f32>().map_or(true, |v| v < 0.0) {
            continue;
        }
        let text = c[11].trim();
        let (Ok(x), Ok(y), Ok(w), Ok(h)) = (c[6].parse(), c[7].parse(), c[8].parse(), c[9].parse()) else { continue };
        if text.is_empty() {
            continue;
        }
        let key = (c[2].to_string(), c[3].to_string(), c[4].to_string());
        let word = Word { text: text.to_string(), x, y, w, h };
        match lines.last_mut() {
            Some((k, row)) if *k == key => row.push(word),
            _ => lines.push((key, vec![word])),
        }
    }
    let mut out = String::new();
    for (_, row) in lines {
        out.push_str(&join_row(row));
        out.push('\n');
    }
    out
}

fn recognize(png: &Path) -> Result<String, String> {
    let out = Command::new("tesseract")
        .arg(png)
        .arg("stdout")
        .args(["-l", "ita", "--psm", "6", "tsv"])
        .output()
        .map_err(|e| missing("tesseract", &e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("ita") && (err.contains("Failed loading language") || err.contains("Could not initialize")) {
            return Err(crate::lang::trf!("Tesseract non ha la lingua italiana: installala con «{}».", "Tesseract lacks the Italian language: install it with “{}”.", INSTALL_HINT));
        }
        return Err(crate::lang::trf!("Tesseract ha dato errore: {}", "Tesseract failed: {}", err.lines().next().unwrap_or("?")));
    }
    Ok(tsv_lines(&String::from_utf8_lossy(&out.stdout)))
}

/// Testo di un PDF senza testo (scansione): ogni pagina resa a 300 dpi con `pdftoppm`.
pub fn pdf_text(bytes: &[u8]) -> Result<String, String> {
    let dir = TempDir::new()?;
    let pdf = dir.0.join("in.pdf");
    std::fs::write(&pdf, bytes).map_err(|e| e.to_string())?;
    let prefix = dir.0.join("p");
    let st = Command::new("pdftoppm")
        .args(["-r", "300", "-png", "-f", "1", "-l", &MAX_PAGES.to_string()])
        .arg(&pdf)
        .arg(&prefix)
        .output()
        .map_err(|e| missing("pdftoppm", &e))?;
    if !st.status.success() {
        return Err(crate::lang::tr("Il PDF non si apre.", "The PDF does not open.").into());
    }
    let mut pages: Vec<PathBuf> = std::fs::read_dir(&dir.0)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "png"))
        .collect();
    pages.sort();
    let mut text = String::new();
    for p in pages.iter().take(MAX_PAGES as usize) {
        text.push_str(&recognize(p)?);
        text.push('\n');
    }
    Ok(text)
}

/// Testo di una foto o di un'immagine (JPEG, PNG, BMP, WEBP): la si raddrizza con l'EXIF,
/// la si riduce se è enorme e la si passa a Tesseract.
pub fn image_text(bytes: &[u8]) -> Result<String, String> {
    let open_err = || crate::lang::tr("Questa immagine non si apre: prova con una foto JPEG o PNG.", "This picture does not open: try a JPEG or PNG photo.").to_string();
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|_| open_err())?;
    let mut decoder = reader.into_decoder().map_err(|_| open_err())?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| open_err())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    if img.width().max(img.height()) > MAX_DIM {
        img = img.resize(MAX_DIM, MAX_DIM, image::imageops::FilterType::Triangle);
    }
    let dir = TempDir::new()?;
    let png = dir.0.join("in.png");
    img.save(&png).map_err(|e| crate::lang::trf!("Immagine non preparata: {e}", "Picture not prepared: {e}"))?;
    recognize(&png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsv_keeps_only_real_words_and_tesseract_lines() {
        let tsv = [
            "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext",
            "4\t1\t1\t1\t1\t0\t10\t10\t200\t20\t-1\t",
            "5\t1\t1\t1\t1\t1\t10\t10\t80\t20\t96.5\tTotale",
            "5\t1\t1\t1\t1\t2\t300\t60\t60\t20\t91.0\t67,47",
            "5\t1\t1\t1\t1\t3\t400\t11\t10\t20\t-1\t ",
            "5\t1\t1\t1\t2\t1\t10\t100\t80\t20\t95.0\tQuota",
        ]
        .join("\n");
        // 67,47 è molto più in basso di «Totale» (foto inclinata) ma è la stessa riga per Tesseract
        assert_eq!(tsv_lines(&tsv), "Totale   67,47\nQuota\n");
    }

    /// Prova vera con Tesseract: si salta da sola se non è installato.
    #[test]
    fn real_tesseract_reads_a_generated_image() {
        if Command::new("tesseract").arg("--version").output().is_err() {
            eprintln!("tesseract non installato: prova saltata");
            return;
        }
        // Immagine con le cifre «0 1 2» disegnate a blocchi non serve: si usa un PNG vuoto e si
        // controlla solo che la catena (decodifica → PNG → tesseract → TSV) non dia errori.
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(400, 100, image::Rgb([255, 255, 255])));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        match image_text(&buf.into_inner()) {
            Ok(t) => assert!(t.trim().is_empty()),
            Err(e) => assert!(e.contains("italiana"), "errore inatteso: {e}"),
        }
    }
}
