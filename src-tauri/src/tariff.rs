//! Prezzo dell'energia: fasce orarie ARERA e lettura della bolletta PDF.

use crate::config::Tariff;
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike, Weekday};
use regex::Regex;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Band {
    F1,
    F2,
    F3,
}

/// Domenica di Pasqua (algoritmo gregoriano anonimo).
fn easter(year: i32) -> NaiveDate {
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = (h + l - 7 * m + 114) / 31;
    let day = (h + l - 7 * m + 114) % 31 + 1;
    NaiveDate::from_ymd_opt(year, month as u32, day as u32).unwrap()
}

/// Festività nazionali italiane (contano come F3 tutto il giorno).
pub fn is_holiday(d: NaiveDate) -> bool {
    let fixed = [(1, 1), (1, 6), (4, 25), (5, 1), (6, 2), (8, 15), (11, 1), (12, 8), (12, 25), (12, 26)];
    if fixed.contains(&(d.month(), d.day())) {
        return true;
    }
    d == easter(d.year()) + Duration::days(1)
}

/// Fasce ARERA: F1 lun-ven 8-19; F2 lun-ven 7-8 e 19-23, sab 7-23; F3 il resto, domeniche e festivi.
pub fn band_at(t: NaiveDateTime) -> Band {
    let d = t.date();
    let h = t.hour();
    if d.weekday() == Weekday::Sun || is_holiday(d) {
        return Band::F3;
    }
    if !(7..23).contains(&h) {
        return Band::F3;
    }
    if d.weekday() == Weekday::Sat {
        return Band::F2;
    }
    if (8..19).contains(&h) {
        Band::F1
    } else {
        Band::F2
    }
}

pub fn price_at(t: &Tariff, now: NaiveDateTime) -> (f64, Option<Band>) {
    if !t.bands {
        return (t.price, None);
    }
    let b = band_at(now);
    let p = match b {
        Band::F1 => t.f1,
        Band::F2 => t.f2,
        Band::F3 => t.f3,
    };
    (p, Some(b))
}

// ---------------------------------------------------------------- Bolletta

#[derive(Clone, Debug, Serialize, Default)]
pub struct BillParse {
    pub total_eur: Option<f64>,
    pub kwh: Option<f64>,
    /// media: totale / kWh, quote fisse comprese (solo informativa)
    pub price: Option<f64>,
    pub period: Option<String>,
    /// prezzo della quota consumi senza imposte (vendita + rete e oneri), €/kWh
    pub energy_price: Option<f64>,
    /// accisa per kWh, se in bolletta è applicata
    pub excise: Option<f64>,
    pub vat_pct: Option<f64>,
    /// importo della quota consumi in € (per ricavare il prezzo se i kWh arrivano da un'altra foto)
    pub consumption_eur: Option<f64>,
    /// quota fissa + quota potenza, senza imposte: si pagano anche a PC spento
    pub fixed_eur: Option<f64>,
    /// costo di un kWh in più: (quota consumi + accisa) × (1 + IVA)
    pub marginal: Option<f64>,
    /// da dove viene il testo: PDF, PDF scansionato, foto, fattura elettronica
    pub source: String,
    /// Pezzi di testo da cui sono usciti i numeri, per poterli controllare.
    pub evidence: Vec<String>,
    pub text_found: bool,
}

impl BillParse {
    fn score(&self) -> u8 {
        self.total_eur.is_some() as u8 + self.kwh.is_some() as u8 + 2 * self.energy_price.is_some() as u8
    }
}

pub const DEFAULT_VAT: f64 = 10.0;

/// (quota consumi + accisa) × (1 + IVA): quanto costa un kWh in più.
pub fn marginal_price(energy: f64, excise: f64, vat_pct: f64) -> f64 {
    ((energy + excise) * (1.0 + vat_pct / 100.0) * 10000.0).round() / 10000.0
}

/// "1.234,56" -> 1234.56 ; "312" -> 312.0
pub fn parse_it_number(s: &str) -> Option<f64> {
    let s = s.trim();
    // «67.47» (OCR o testo in inglese): punto con due cifre dopo = decimali, non migliaia
    let dot_decimal = !s.contains(',') && s.rsplit_once('.').is_some_and(|(a, b)| !a.contains('.') && (1..=2).contains(&b.len()));
    let cleaned = if s.contains(',') {
        s.replace('.', "").replace(',', ".")
    } else if dot_decimal {
        s.to_string()
    } else {
        s.replace('.', "")
    };
    cleaned.parse().ok()
}

fn snippet(text: &str, start: usize, end: usize) -> String {
    let a = text[..start].char_indices().rev().nth(30).map(|(i, _)| i).unwrap_or(0);
    let b = text[end..].char_indices().nth(30).map(|(i, _)| end + i).unwrap_or(text.len());
    format!("…{}…", text[a..b].trim())
}

pub fn parse_bill_text(raw: &str) -> BillParse {
    let text = Regex::new(r"\s+").unwrap().replace_all(raw, " ").to_string();
    let mut out = BillParse { text_found: text.trim().len() > 50, ..Default::default() };
    let num = r"(\d{1,3}(?:\.\d{3})*(?:,\d{1,2})|\d+(?:[,.]\d{1,2})?)";

    // Totale da pagare
    // «Totale bolletta» prima di «da pagare»: il secondo comprende il canone TV.
    let total_patterns = [
        // con l'OCR fra l'etichetta e l'importo può finire il consumo del riquadro accanto
        format!(r"(?i)totale\s+(?:bolletta|fattura|documento)[^0-9€]{{0,40}}(?:\d[\d.]*\s*kwh[^0-9€]{{0,60}})?€?\s*{num}"),
        format!(r"(?i)totale\s+(?:da\s+pagare|importo\s+da\s+pagare|a\s+pagare)[^0-9€]{{0,40}}€?\s*{num}"),
        format!(r"(?i)importo\s+(?:da\s+pagare|totale)[^0-9€]{{0,40}}€?\s*{num}"),
        format!(r"(?i)(?:da\s+pagare|totale)[^0-9€]{{0,15}}€\s*{num}"),
    ];
    // Un importo ha i centesimi e non è seguito da «kWh»: con l'OCR l'etichetta «Totale
    // Bolletta» può finire sulla stessa riga del consumo del riquadro accanto.
    let kwh_after = Regex::new(r"(?i)^\s*kwh").unwrap();
    'total: for p in &total_patterns {
        let re = Regex::new(p).unwrap();
        for c in re.captures_iter(&text) {
            let m = c.get(0).unwrap();
            let cents = c[1].contains(',') || c[1].rsplit_once('.').is_some_and(|(_, d)| d.len() == 2);
            if !cents || kwh_after.is_match(&text[m.end()..]) {
                continue;
            }
            if let Some(mut v) = parse_it_number(&c[1]).filter(|v| *v > 0.5 && *v < 100_000.0) {
                out.evidence.push(snippet(&text, m.start(), m.end()));
                if m.as_str().to_lowercase().contains("pagare") {
                    let tv = Regex::new(r"(?i)anone\s+di\s+abbonamento[^0-9€]{0,80}?(?:televisione[^0-9€]{0,60}?)?€?\s*(\d{1,3},\d{2})").unwrap();
                    if let Some(f) = tv.captures(&text).and_then(|t| parse_it_number(&t[1])).filter(|f| *f < v) {
                        v -= f;
                        out.evidence.push(crate::lang::trf!("canone TV tolto dal totale: {f:.2} €", "TV licence fee removed from the total: {f:.2} €"));
                    }
                }
                out.total_eur = Some((v * 100.0).round() / 100.0);
                break 'total;
            }
        }
    }

    // kWh fatturati
    let kwh_num = r"(\d{1,3}(?:\.\d{3})+|\d+)(?:,\d+)?";
    let kwh_patterns = [
        format!(r"(?i)consumo\s+(?:fatturato|totale\s+fatturato|complessivo|totale|del\s+periodo|nel\s+periodo|effettivo|rilevato)[^0-9]{{0,60}}?{kwh_num}\s*kwh"),
        format!(r"(?i)(?:energia|totale)\s+(?:attiva\s+)?(?:fatturata|consumata)[^0-9]{{0,60}}?{kwh_num}\s*kwh"),
    ];
    for p in &kwh_patterns {
        let re = Regex::new(p).unwrap();
        if let Some(c) = re.captures(&text) {
            if let Some(v) = parse_it_number(&c[1]).filter(|v| *v >= 1.0 && *v < 1_000_000.0) {
                out.kwh = Some(v);
                let m = c.get(0).unwrap();
                out.evidence.push(snippet(&text, m.start(), m.end()));
                break;
            }
        }
    }
    // Ripiego: somma delle fasce F1+F2+F3
    if out.kwh.is_none() {
        let mut sum = 0.0;
        let mut found = 0;
        for f in ["F1", "F2", "F3"] {
            let re = Regex::new(&format!(r"(?i)\b{f}\b[^0-9]{{0,25}}{kwh_num}\s*kwh")).unwrap();
            if let Some(c) = re.captures(&text) {
                if let Some(v) = parse_it_number(&c[1]) {
                    sum += v;
                    found += 1;
                }
            }
        }
        if found >= 2 && sum >= 1.0 {
            out.kwh = Some(sum);
            out.evidence.push(crate::lang::trf!("somma fasce F1+F2+F3 = {sum} kWh", "sum of time bands F1+F2+F3 = {sum} kWh"));
        }
    }

    // Periodo
    let re_period = Regex::new(r"(?i)(?:periodo|dal)\D{0,20}(\d{1,2}[/.-]\d{1,2}[/.-]\d{2,4})\s*(?:al|-|–)\s*(\d{1,2}[/.-]\d{1,2}[/.-]\d{2,4})").unwrap();
    // Le bollette riportano anche il periodo del «Consumo annuo»: va saltato, e se c'è solo
    // quello (es. foto della prima pagina) meglio nessun periodo che uno sbagliato.
    let mut chosen = None;
    for c in re_period.captures_iter(&text) {
        let start = c.get(0).unwrap().start();
        let mut from = start.saturating_sub(60);
        while !text.is_char_boundary(from) {
            from -= 1;
        }
        if !text[from..start].to_lowercase().contains("annu") {
            chosen = Some(format!("{} – {}", &c[1], &c[2]));
            break;
        }
    }
    out.period = chosen;

    marginal_parts(&text, &mut out);

    if let (Some(t), Some(k)) = (out.total_eur, out.kwh) {
        let p = t / k;
        if (0.03..3.0).contains(&p) {
            out.price = Some((p * 10000.0).round() / 10000.0);
        }
    }
    out
}

/// Dallo «Scontrino dell'energia» (obbligatorio per tutti i fornitori dal 1/7/2025, delibera
/// ARERA 315/2024/R/com): la riga «Quota consumi» riporta kWh × prezzo medio €/kWh senza imposte,
/// con sotto le due righe «di cui spesa per la vendita…» e «di cui spesa per la rete e gli oneri…».
/// Le regole tollerano gli errori tipici dell'OCR (€ letto come C o E, spazi in più).
fn marginal_parts(text: &str, out: &mut BillParse) {
    let price = r"(\d{1,2}[,.]\d{2,6})";
    let per_kwh = r"\s*(?:€|euro|eur|c|e)?\s*/\s*kwh";
    let kwh_num = r"(\d{1,3}(?:\.\d{3})+|\d+)(?:,\d+)?";
    let money = r"(\d{1,3}(?:\.\d{3})*,\d{2}|\d{1,4}\.\d{2})";
    // l'OCR legge spesso € come C o E
    let cur = r"(?:€|euro|eur|[ce]\b)";
    let push = |out: &mut BillParse, m: regex::Match| out.evidence.push(snippet(text, m.start(), m.end()));

    // 1. «Quota consumi 210 kWh 0,198000 €/kWh 41,58 €»
    let re = Regex::new(&format!(r"(?i)quota\s+(?:per\s+)?(?:i\s+)?consumi\D{{0,40}}?{kwh_num}\s*kwh\D{{0,12}}?{price}{per_kwh}")).unwrap();
    if let Some(c) = re.captures(text) {
        if let Some(p) = parse_it_number(&c[2].replace('.', ",")).filter(|p| (0.01..1.5).contains(p)) {
            out.energy_price = Some(p);
            if out.kwh.is_none() {
                out.kwh = parse_it_number(&c[1]);
            }
            push(out, c.get(0).unwrap());
        }
    }
    // 2. le due righe «di cui» della quota consumi (le altre sono in €/mese, non combaciano)
    if out.energy_price.is_none() {
        let sale = Regex::new(&format!(r"(?i)di\s+cui\s+spesa\s+per\s+la\s+vendita[^0-9]{{0,60}}?{price}{per_kwh}")).unwrap();
        let grid = Regex::new(&format!(r"(?i)di\s+cui\s+spesa\s+per\s+la\s+rete[^0-9]{{0,60}}?{price}{per_kwh}")).unwrap();
        if let (Some(a), Some(b)) = (sale.captures(text), grid.captures(text)) {
            let pa = parse_it_number(&a[1].replace('.', ","));
            let pb = parse_it_number(&b[1].replace('.', ","));
            if let (Some(pa), Some(pb)) = (pa, pb) {
                if (0.01..1.5).contains(&(pa + pb)) {
                    out.energy_price = Some(pa + pb);
                    push(out, a.get(0).unwrap());
                    push(out, b.get(0).unwrap());
                }
            }
        }
    }
    // 3. importo della quota consumi diviso i kWh
    if out.energy_price.is_none() {
        let re = Regex::new(&format!(r"(?i)quota\s+(?:per\s+)?consumi\s*{cur}?\s*{money}\s*{cur}")).unwrap();
        if let Some(v) = re.captures(text).and_then(|c| parse_it_number(&c[1])) {
            out.consumption_eur = Some(v);
        }
        if let (Some(c), Some(k)) = (re.captures(text), out.kwh) {
            if let Some(v) = parse_it_number(&c[1]) {
                let p = v / k;
                if (0.01..1.5).contains(&p) {
                    out.energy_price = Some(p);
                    push(out, c.get(0).unwrap());
                }
            }
        }
    }

    // Accisa: «Accisa sull'energia elettrica su kWh 32 a 0,022700 €/kWh»
    let re = Regex::new(&format!(r"(?i)accis[ae][^€]{{0,90}}?{price}{per_kwh}")).unwrap();
    if let Some(c) = re.captures(text) {
        if let Some(p) = parse_it_number(&c[1].replace('.', ",")).filter(|p| (0.0..0.2).contains(p)) {
            out.excise = Some(p);
            push(out, c.get(0).unwrap());
        }
    }

    // IVA: «IVA 10% su imponibile…»
    let re = Regex::new(r"(?i)\biva\s*(?:al\s*)?(\d{1,2})\s*%").unwrap();
    for c in re.captures_iter(text) {
        if let Some(v) = c[1].parse::<f64>().ok().filter(|v| [4.0, 5.0, 10.0, 22.0].contains(v)) {
            out.vat_pct = Some(v);
            push(out, c.get(0).unwrap());
            break;
        }
    }

    // Quote fisse (solo per mostrarle e per il ripiego qui sotto)
    let both = Regex::new(&format!(r"(?i)quota\s+fissa\s+e\s+quota\s+potenza\s*{cur}?\s*{money}")).unwrap();
    if let Some(c) = both.captures(text) {
        out.fixed_eur = parse_it_number(&c[1]);
    } else {
        let mut sum = 0.0;
        let mut n = 0;
        for name in ["fissa", "potenza"] {
            let re = Regex::new(&format!(r"(?i)\bquota\s+{name}\s*{cur}?\s*{money}\s*{cur}")).unwrap();
            if let Some(v) = re.captures(text).and_then(|c| parse_it_number(&c[1])) {
                sum += v;
                n += 1;
            }
        }
        if n > 0 {
            out.fixed_eur = Some(sum);
        }
    }

    let vat = out.vat_pct.unwrap_or(DEFAULT_VAT);
    if let Some(e) = out.energy_price {
        out.marginal = Some(marginal_price(e, out.excise.unwrap_or(0.0), vat));
    } else if let (Some(t), Some(k), Some(f)) = (out.total_eur, out.kwh, out.fixed_eur) {
        // ripiego: si tolgono le quote fisse (con l'IVA) dal totale
        let p = (t - f * (1.0 + vat / 100.0)) / k;
        if (0.03..1.5).contains(&p) {
            out.marginal = Some((p * 10000.0).round() / 10000.0);
            out.evidence.push(crate::lang::trf!("senza il prezzo per kWh: totale meno quote fisse ({f:.2} € + IVA), diviso i kWh", "no price per kWh: total minus fixed charges ({f:.2} € + VAT), divided by the kWh"));
        }
    }
}

/// pdf-extract 0.12.1 va in panico sui font con `/Encoding /StandardEncoding` (conosce solo
/// WinAnsi, MacRoman e MacExpert). Le bollette fatte con Quadient Inspire li usano: provato il
/// 16/11/2026 su una fattura vera. Per lettere, cifre e punteggiatura ASCII StandardEncoding e
/// WinAnsiEncoding coincidono, quindi sostituirla non cambia i numeri che ci servono.
fn patch_standard_encoding(doc: &mut pdf_extract::Document) -> usize {
    use pdf_extract::Object;
    let mut n = 0;
    let fix = |o: &mut Object, n: &mut usize| {
        if matches!(o, Object::Name(v) if v.as_slice() == b"StandardEncoding") {
            *o = Object::Name(b"WinAnsiEncoding".to_vec());
            *n += 1;
        }
    };
    for obj in doc.objects.values_mut() {
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &mut s.dict,
            _ => continue,
        };
        for key in [b"Encoding".as_slice(), b"BaseEncoding".as_slice()] {
            if let Ok(o) = dict.get_mut(key) {
                fix(o, &mut n);
            }
        }
        // dizionari dei font scritti direttamente dentro /Font o dentro /Encoding
        for (_, v) in dict.iter_mut() {
            if let Object::Dictionary(inner) = v {
                for key in [b"Encoding".as_slice(), b"BaseEncoding".as_slice()] {
                    if let Ok(o) = inner.get_mut(key) {
                        fix(o, &mut n);
                    }
                }
            }
        }
    }
    n
}

fn extract_text(bytes: &[u8]) -> Result<String, String> {
    let mut doc = pdf_extract::Document::load_mem(bytes).map_err(|e| crate::lang::trf!("Il PDF non si apre: {e}", "The PDF does not open: {e}"))?;
    if doc.is_encrypted() {
        // la decifratura con password vuota la fa pdf-extract da solo
        return pdf_extract::extract_text_from_mem(bytes).map_err(|e| crate::lang::trf!("Il PDF non si legge: {e}", "The PDF cannot be read: {e}"));
    }
    patch_standard_encoding(&mut doc);
    let mut s = String::new();
    {
        let mut out = pdf_extract::PlainTextOutput::new(&mut s);
        pdf_extract::output_doc(&doc, &mut out).map_err(|e| crate::lang::trf!("Il PDF non si legge: {e}", "The PDF cannot be read: {e}"))?;
    }
    Ok(s)
}

fn with_source(mut p: BillParse, source: &str) -> BillParse {
    p.source = source.to_string();
    p
}

/// PDF: prima il testo vero; se manca (scansione) o non basta, l'OCR di Windows sulle pagine.
pub fn parse_bill_pdf(bytes: &[u8]) -> Result<BillParse, String> {
    let text = std::panic::catch_unwind(|| extract_text(bytes)).unwrap_or_else(|_| Err(crate::lang::tr("formato del PDF non gestito", "unsupported PDF format").into()));
    let from_text = text.as_ref().ok().map(|t| with_source(parse_bill_text(t), "PDF"));
    if let Some(p) = &from_text {
        if p.total_eur.is_some() && p.kwh.is_some() && p.energy_price.is_some() {
            return Ok(p.clone());
        }
    }
    let from_ocr = crate::ocr::pdf_text(bytes).map(|t| with_source(parse_bill_text(&t), crate::lang::tr("PDF scansionato (letto con l'OCR)", "scanned PDF (read with OCR)")));
    match (from_text, from_ocr) {
        (Some(a), Ok(b)) => Ok(if b.score() > a.score() { b } else { a }),
        (Some(a), Err(_)) => Ok(a),
        (None, Ok(b)) => Ok(b),
        (None, Err(e)) => Err(crate::lang::trf!(
            "Questo PDF non riesco a leggerlo ({}; OCR: {e}). Inserisci il prezzo a mano.",
            "I cannot read this PDF ({}; OCR: {e}). Type the price by hand.",
            text.err().unwrap_or_default()
        )),
    }
}

fn from_invoice(d: crate::invoice::InvoiceData) -> BillParse {
    let mut p = BillParse {
        total_eur: d.total_eur.map(|t| t - d.tv_fee_eur),
        kwh: d.kwh,
        period: d.period,
        energy_price: d.energy_price,
        excise: d.excise,
        vat_pct: d.vat_pct,
        evidence: d.evidence,
        text_found: true,
        source: crate::lang::tr("fattura elettronica (XML)", "electronic invoice (XML)").into(),
        ..Default::default()
    };
    if let Some(e) = p.energy_price {
        p.marginal = Some(marginal_price(e, p.excise.unwrap_or(0.0), p.vat_pct.unwrap_or(DEFAULT_VAT)));
    }
    if let (Some(t), Some(k)) = (p.total_eur, p.kwh) {
        let a = t / k;
        if (0.03..3.0).contains(&a) {
            p.price = Some((a * 10000.0).round() / 10000.0);
        }
    }
    p
}

/// Qualunque file di bolletta: PDF (con testo o scansionato), foto, fattura elettronica XML/P7M.
pub fn parse_bill_file(bytes: &[u8]) -> Result<BillParse, String> {
    let head = &bytes[..bytes.len().min(1024)];
    let is = |sig: &[u8]| bytes.starts_with(sig);
    if head.windows(5).any(|w| w == b"%PDF-") {
        return parse_bill_pdf(bytes);
    }
    if crate::invoice::looks_like_xml(bytes) || crate::invoice::looks_like_p7m(bytes) {
        return match crate::invoice::read(bytes)? {
            crate::invoice::Invoice::Pdf(pdf) => {
                let mut p = parse_bill_pdf(&pdf)?;
                p.source = crate::lang::trf!("{}, allegato alla fattura elettronica", "{}, attached to the electronic invoice", p.source);
                Ok(p)
            }
            crate::invoice::Invoice::Lines(d) => Ok(from_invoice(d)),
        };
    }
    let image = is(&[0xFF, 0xD8, 0xFF]) // JPEG
        || is(b"\x89PNG")
        || is(b"BM")
        || is(b"GIF8")
        || is(b"II*\0") || is(b"MM\0*") // TIFF
        || (bytes.len() > 12 && &bytes[4..8] == b"ftyp") // HEIC/HEIF
        || (is(b"RIFF") && bytes.len() > 12 && &bytes[8..12] == b"WEBP");
    if image {
        let text = crate::ocr::image_text(bytes)?;
        let p = with_source(parse_bill_text(&text), crate::lang::tr("foto (letta con l'OCR)", "photo (read with OCR)"));
        // una foto può avere solo una parte dei numeri (es. la pagina con accise e IVA):
        // l'interfaccia unisce più foto
        let any = p.total_eur.is_some() || p.kwh.is_some() || p.energy_price.is_some() || p.consumption_eur.is_some()
            || p.excise.is_some() || p.vat_pct.is_some();
        if !any {
            return Err(crate::lang::tr("Nella foto non trovo i numeri della bolletta: prova con una foto più nitida e dritta, o inseriscili a mano.", "I cannot find the bill figures in the photo: try a sharper, straight one, or type them by hand.").into());
        }
        return Ok(p);
    }
    Err(crate::lang::tr("Formato non riconosciuto: carica il PDF della bolletta, una foto o la fattura elettronica (XML o P7M).", "Unknown format: load the PDF of the bill, a photo or the electronic invoice (XML or P7M).").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// pdf-extract 0.12.1 andava in panico su `/Encoding /StandardEncoding` (bollette Enel, 16/11/2026).
    #[test]
    fn standard_encoding_pdf() {
        use pdf_extract::{dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            "Encoding" => "StandardEncoding",
        });
        let content = b"BT /F1 12 Tf 72 700 Td (Totale Bolletta 67,47 EUR) Tj 0 -20 Td (Consumo del periodo 210 kWh) Tj ET".to_vec();
        let content_id = doc.add_object(Stream::new(dictionary! {}, content));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }));
        let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog_id);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();

        // senza la correzione pdf-extract va in panico
        assert!(std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(&bytes)).is_err());
        let p = parse_bill_pdf(&bytes).unwrap();
        assert_eq!(p.total_eur, Some(67.47));
        assert_eq!(p.kwh, Some(210.0));
    }

    /// Prova su una bolletta vera, fuori dal repo: `WATTGLASS_BILL=percorso.pdf cargo test real_bill -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_bill() {
        let path = std::env::var("WATTGLASS_BILL").expect("WATTGLASS_BILL");
        let bytes = std::fs::read(path).unwrap();
        let dump = std::env::var("WATTGLASS_BILL_DUMP").ok();
        // WATTGLASS_FORCE_OCR: legge il PDF come se fosse una scansione
        let r = if std::env::var("WATTGLASS_FORCE_OCR").is_ok() {
            crate::ocr::pdf_text(&bytes).map(|t| {
                if let Some(d) = &dump {
                    std::fs::write(d, &t).unwrap();
                }
                parse_bill_text(&t)
            })
        } else {
            if let Some(d) = &dump {
                let t = if bytes.starts_with(b"%PDF") { extract_text(&bytes) } else { crate::ocr::image_text(&bytes) };
                std::fs::write(d, t.unwrap_or_default()).unwrap();
            }
            parse_bill_file(&bytes)
        };
        match &r {
            Ok(p) => println!(
                "source={} total={:?} kwh={:?} avg={:?} period={:?}\nenergy={:?} excise={:?} vat={:?} fixed={:?} MARGINAL={:?}\n{:#?}",
                p.source, p.total_eur, p.kwh, p.price, p.period, p.energy_price, p.excise, p.vat_pct, p.fixed_eur, p.marginal, p.evidence
            ),
            Err(e) => println!("ERR {e}"),
        }
        assert!(r.is_ok());
    }

    fn dt(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 30, 0).unwrap()
    }

    #[test]
    fn easter_dates() {
        assert_eq!(easter(2026), NaiveDate::from_ymd_opt(2026, 4, 5).unwrap());
        assert_eq!(easter(2027), NaiveDate::from_ymd_opt(2027, 3, 28).unwrap());
    }

    #[test]
    fn bands() {
        // lunedì 16/11/2026
        assert_eq!(band_at(dt(2026, 11, 16, 10)), Band::F1);
        assert_eq!(band_at(dt(2026, 11, 16, 7)), Band::F2);
        assert_eq!(band_at(dt(2026, 11, 16, 20)), Band::F2);
        assert_eq!(band_at(dt(2026, 11, 16, 23)), Band::F3);
        assert_eq!(band_at(dt(2026, 11, 21, 10)), Band::F2); // sabato
        assert_eq!(band_at(dt(2026, 11, 22, 10)), Band::F3); // domenica
        assert_eq!(band_at(dt(2026, 12, 8, 10)), Band::F3); // Immacolata, martedì
        assert_eq!(band_at(dt(2026, 4, 6, 10)), Band::F3); // Pasquetta
    }

    #[test]
    fn it_numbers() {
        assert_eq!(parse_it_number("1.234,56"), Some(1234.56));
        assert_eq!(parse_it_number("98,10"), Some(98.10));
        assert_eq!(parse_it_number("1.250"), Some(1250.0));
    }

    #[test]
    fn bill_basic() {
        let t = "Bolletta luce  Periodo dal 01/09/2026 al 31/10/2026  TOTALE DA PAGARE  € 142,37 \n \
                 Consumo fatturato nel periodo  512 kWh  Fascia F1 200 kWh F2 150 kWh F3 162 kWh";
        let p = parse_bill_text(t);
        assert_eq!(p.total_eur, Some(142.37));
        assert_eq!(p.kwh, Some(512.0));
        assert_eq!(p.price, Some(0.2781));
        assert_eq!(p.period.as_deref(), Some("01/09/2026 – 31/10/2026"));
    }

    /// Scontrino dell'energia come lo scrivono le bollette dal 1/7/2025 (numeri inventati).
    #[test]
    fn bill_marginal_scontrino() {
        let t = "Totale Bolletta 67,47 € Canone di abbonamento alla televisione 9,00 € TOTALE DA PAGARE 76,47 €                  QUANTITÀ PREZZO MEDIO IMPORTO QUOTA CONSUMI 41,58 € Quota consumi 210 kWh 0,198000 €/kWh 41,58 €                  di cui spesa per la vendita di energia elettrica 0,150000 €/kWh 31,50 €                  di cui spesa per la rete e gli oneri generali di sistema 0,048000 €/kWh 10,08 €                  QUOTA FISSA E QUOTA POTENZA 18,40 € Quota fissa 30 giorni 12,000000 €/mese 12,00 €                  ACCISE E IVA 7,49 € Accisa sull'energia elettrica su kWh 60 a 0,022700 €/kWh 1,36 €                  IVA 10% su imponibile di euro 61,34 6,13 €";
        let p = parse_bill_text(t);
        assert_eq!(p.total_eur, Some(67.47));
        assert_eq!(p.kwh, Some(210.0));
        assert_eq!(p.energy_price, Some(0.198));
        assert_eq!(p.excise, Some(0.0227));
        assert_eq!(p.vat_pct, Some(10.0));
        assert_eq!(p.fixed_eur, Some(18.40));
        assert_eq!(p.marginal, Some(0.2428)); // (0,198 + 0,0227) × 1,10
        assert_eq!(p.price, Some(0.3213));

        // senza la riga con il totale per kWh: le due righe «di cui»
        let t2 = t.replace("Quota consumi 210 kWh 0,198000 €/kWh 41,58 €", "Consumo del periodo 210 kWh");
        assert_eq!(parse_bill_text(&t2).energy_price.map(|v| (v * 1e6).round() / 1e6), Some(0.198));

        // come la legge l'OCR: € diventa C, spazi intorno alla barra
        let t3 = t.replace("€/kWh", "C / kWh");
        assert_eq!(parse_bill_text(&t3).marginal, Some(0.2428));
    }

    #[test]
    fn bill_band_fallback() {
        let t = "Importo da pagare 98,50 euro. Letture: F1 120 kWh, F2 90 kWh, F3 110 kWh";
        let p = parse_bill_text(t);
        assert_eq!(p.total_eur, Some(98.50));
        assert_eq!(p.kwh, Some(320.0));
    }
}
