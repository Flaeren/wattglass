//! Fattura elettronica (FatturaPA, XML), anche firmata (.p7m). È la copia fiscale che si scarica
//! dal cassetto fiscale dell'Agenzia delle Entrate o dall'area clienti del fornitore.
//! Molti fornitori ci allegano il PDF della bolletta: se c'è, si legge quello.

use base64::Engine;
use regex::Regex;

pub enum Invoice {
    /// PDF della bolletta allegato alla fattura
    Pdf(Vec<u8>),
    /// solo le righe della fattura
    Lines(InvoiceData),
}

#[derive(Default, Debug)]
pub struct InvoiceData {
    pub total_eur: Option<f64>,
    pub tv_fee_eur: f64,
    pub kwh: Option<f64>,
    /// somma delle righe in kWh (escluse le accise) divisa per i kWh, senza imposte
    pub energy_price: Option<f64>,
    pub excise: Option<f64>,
    pub vat_pct: Option<f64>,
    pub period: Option<String>,
    pub evidence: Vec<String>,
}

pub fn looks_like_xml(b: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&b[..b.len().min(2048)]).to_lowercase();
    head.trim_start_matches('\u{feff}').trim_start().starts_with("<?xml") || head.contains("fatturaelettronica")
}

/// .p7m: CMS/PKCS#7 in DER (o in base64). Il contenuto firmato è l'XML.
pub fn looks_like_p7m(b: &[u8]) -> bool {
    b.first() == Some(&0x30) || b.starts_with(b"MII") || b.starts_with(b"-----BEGIN")
}

pub fn read(bytes: &[u8]) -> Result<Invoice, String> {
    let xml_bytes = if looks_like_xml(bytes) {
        bytes.to_vec()
    } else {
        unwrap_p7m(bytes).ok_or(crate::lang::tr("Il file firmato (.p7m) non contiene una fattura elettronica.", "The signed file (.p7m) does not contain an electronic invoice."))?
    };
    let xml = String::from_utf8_lossy(&xml_bytes).to_string();
    if !xml.contains("FatturaElettronica") {
        return Err(crate::lang::tr("Questo XML non è una fattura elettronica.", "This XML is not an electronic invoice.").into());
    }
    if let Some(pdf) = attached_pdf(&xml) {
        return Ok(Invoice::Pdf(pdf));
    }
    Ok(Invoice::Lines(lines(&xml)))
}

// ---------------------------------------------------------------- p7m

fn unwrap_p7m(bytes: &[u8]) -> Option<Vec<u8>> {
    let der: Vec<u8> = if bytes.first() == Some(&0x30) {
        bytes.to_vec()
    } else {
        let txt = String::from_utf8_lossy(bytes);
        let clean: String = txt
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .flat_map(|l| l.chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        base64::engine::general_purpose::STANDARD.decode(clean).ok()?
    };
    let mut found: Vec<Vec<u8>> = Vec::new();
    walk(&der, 0, &mut found);
    found.into_iter().find(|c| looks_like_xml(c))
}

/// Legge un TLV DER/BER: (tag, inizio contenuto, fine contenuto o None se a lunghezza indefinita)
fn tlv(d: &[u8], pos: usize) -> Option<(u8, usize, Option<usize>)> {
    let tag = *d.get(pos)?;
    if tag & 0x1f == 0x1f {
        return None; // tag lunghi: non servono qui
    }
    let l0 = *d.get(pos + 1)? as usize;
    let mut p = pos + 2;
    let len = if l0 == 0x80 {
        return Some((tag, p, None));
    } else if l0 < 0x80 {
        l0
    } else {
        let n = l0 & 0x7f;
        if n > 4 {
            return None;
        }
        let mut v = 0usize;
        for _ in 0..n {
            v = (v << 8) | *d.get(p)? as usize;
            p += 1;
        }
        v
    };
    let end = p.checked_add(len)?;
    (end <= d.len()).then_some((tag, p, Some(end)))
}

/// Visita l'albero e raccoglie il contenuto delle OCTET STRING (unendo quelle spezzate a blocchi).
/// Restituisce la posizione dopo l'elemento.
fn walk(d: &[u8], mut pos: usize, found: &mut Vec<Vec<u8>>) -> usize {
    let end_all = d.len();
    while pos < end_all {
        if d.get(pos) == Some(&0) && d.get(pos + 1) == Some(&0) {
            return pos + 2; // fine di un contenitore a lunghezza indefinita
        }
        let Some((tag, start, end)) = tlv(d, pos) else { return end_all };
        let constructed = tag & 0x20 != 0;
        if tag == 0x04 {
            if let Some(e) = end {
                found.push(d[start..e].to_vec());
            }
            pos = end.unwrap_or(end_all);
        } else if tag == 0x24 {
            // OCTET STRING spezzata: si uniscono i pezzi
            let mut parts = Vec::new();
            let after = match end {
                Some(e) => {
                    walk(&d[..e], start, &mut parts);
                    e
                }
                None => walk(d, start, &mut parts),
            };
            found.push(parts.concat());
            pos = after;
        } else if constructed {
            pos = match end {
                Some(e) => {
                    walk(&d[..e], start, found);
                    e
                }
                None => walk(d, start, found),
            };
        } else {
            pos = end.unwrap_or(end_all);
        }
    }
    pos
}

// ---------------------------------------------------------------- XML

fn tag_re(name: &str) -> Regex {
    Regex::new(&format!(r"(?s)<(?:\w+:)?{name}(?:\s[^>]*)?>(.*?)</(?:\w+:)?{name}>")).unwrap()
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&").trim().to_string()
}

fn field(block: &str, name: &str) -> Option<String> {
    tag_re(name).captures(block).map(|c| unescape(&c[1]))
}

fn num(s: &Option<String>) -> Option<f64> {
    s.as_deref().and_then(|v| v.trim().parse::<f64>().ok())
}

fn attached_pdf(xml: &str) -> Option<Vec<u8>> {
    for c in tag_re("Allegati").captures_iter(xml) {
        let block = &c[1];
        let Some(data) = field(block, "Attachment") else { continue };
        let clean: String = data.chars().filter(|c| !c.is_whitespace()).collect();
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(clean) {
            if bytes.starts_with(b"%PDF") {
                return Some(bytes);
            }
        }
    }
    None
}

fn lines(xml: &str) -> InvoiceData {
    let mut out = InvoiceData::default();
    out.total_eur = num(&field(xml, "ImportoTotaleDocumento"));

    struct Line {
        descr: String,
        qty: Option<f64>,
        unit: String,
        unit_price: Option<f64>,
        total: Option<f64>,
        vat: Option<f64>,
    }
    let all: Vec<Line> = tag_re("DettaglioLinee")
        .captures_iter(xml)
        .map(|c| {
            let b = &c[1];
            Line {
                descr: field(b, "Descrizione").unwrap_or_default(),
                qty: num(&field(b, "Quantita")),
                unit: field(b, "UnitaMisura").unwrap_or_default().to_lowercase(),
                unit_price: num(&field(b, "PrezzoUnitario")),
                total: num(&field(b, "PrezzoTotale")),
                vat: num(&field(b, "AliquotaIVA")),
            }
        })
        .collect();

    let low = |l: &Line| l.descr.to_lowercase();
    // canone TV: è nel totale ma non c'entra con la corrente
    for l in &all {
        let d = low(l);
        if d.contains("canone") && (d.contains("televisi") || d.contains("rai") || d.contains("tv")) {
            out.tv_fee_eur += l.total.unwrap_or(0.0);
        }
    }

    let kwh_lines: Vec<&Line> = all.iter().filter(|l| l.unit.replace(' ', "").contains("kwh")).collect();
    let is_excise = |l: &Line| low(l).contains("accis") || low(l).contains("imposta erariale");
    let kwh = kwh_lines.iter().filter_map(|l| l.qty).fold(0.0_f64, f64::max);
    if kwh > 0.0 {
        out.kwh = Some(kwh);
        let energy: f64 = kwh_lines.iter().filter(|l| !is_excise(l)).filter_map(|l| l.total).sum();
        if energy > 0.0 {
            out.energy_price = Some(energy / kwh);
        }
        out.excise = kwh_lines.iter().find(|l| is_excise(l)).and_then(|l| l.unit_price);
        // IVA: quella più frequente fra le righe in kWh
        let mut counts: Vec<(i64, usize)> = Vec::new();
        for v in kwh_lines.iter().filter_map(|l| l.vat) {
            let k = (v * 100.0).round() as i64;
            match counts.iter_mut().find(|(x, _)| *x == k) {
                Some(e) => e.1 += 1,
                None => counts.push((k, 1)),
            }
        }
        out.vat_pct = counts.iter().max_by_key(|e| e.1).map(|e| e.0 as f64 / 100.0);
        out.evidence.push(crate::lang::trf!(
            "fattura elettronica: {} righe in kWh, {:.0} kWh, {:.2} € senza imposte",
            "electronic invoice: {} lines in kWh, {:.0} kWh, {:.2} € before taxes",
            kwh_lines.len(),
            kwh,
            energy
        ));
    }
    if let Some(t) = out.total_eur {
        out.evidence.push(format!("ImportoTotaleDocumento {t:.2} €"));
    }
    if out.tv_fee_eur > 0.0 {
        out.evidence.push(crate::lang::trf!("canone TV tolto dal totale: {:.2} €", "TV licence fee removed from the total: {:.2} €", out.tv_fee_eur));
    }
    // periodo: spesso è scritto nella descrizione delle righe ("dal 01/09/2026 al 30/09/2026")
    let re = Regex::new(r"(?i)dal\s+(\d{1,2}[/.-]\d{1,2}[/.-]\d{2,4})\s+al\s+(\d{1,2}[/.-]\d{1,2}[/.-]\d{2,4})").unwrap();
    out.period = all.iter().find_map(|l| re.captures(&l.descr).map(|c| format!("{} – {}", &c[1], &c[2])));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:FatturaElettronica versione="FPR12" xmlns:p="http://ivaservizi.agenziaentrate.gov.it/docs/xsd/fatture/v1.2">
<FatturaElettronicaBody><DatiGenerali><DatiGeneraliDocumento><ImportoTotaleDocumento>76.47</ImportoTotaleDocumento></DatiGeneraliDocumento></DatiGenerali>
<DatiBeniServizi>
<DettaglioLinee><NumeroLinea>1</NumeroLinea><Descrizione>Quota energia dal 01/09/2026 al 30/09/2026</Descrizione><Quantita>210.00</Quantita><UnitaMisura>kWh</UnitaMisura><PrezzoUnitario>0.150000</PrezzoUnitario><PrezzoTotale>31.50</PrezzoTotale><AliquotaIVA>10.00</AliquotaIVA></DettaglioLinee>
<DettaglioLinee><NumeroLinea>2</NumeroLinea><Descrizione>Trasporto e oneri quota energia</Descrizione><Quantita>210.00</Quantita><UnitaMisura>kWh</UnitaMisura><PrezzoUnitario>0.048000</PrezzoUnitario><PrezzoTotale>10.08</PrezzoTotale><AliquotaIVA>10.00</AliquotaIVA></DettaglioLinee>
<DettaglioLinee><NumeroLinea>3</NumeroLinea><Descrizione>Quota fissa</Descrizione><Quantita>1.00</Quantita><UnitaMisura>mese</UnitaMisura><PrezzoUnitario>12.00</PrezzoUnitario><PrezzoTotale>12.00</PrezzoTotale><AliquotaIVA>10.00</AliquotaIVA></DettaglioLinee>
<DettaglioLinee><NumeroLinea>4</NumeroLinea><Descrizione>Accisa sull&apos;energia elettrica</Descrizione><Quantita>60.00</Quantita><UnitaMisura>kWh</UnitaMisura><PrezzoUnitario>0.0227</PrezzoUnitario><PrezzoTotale>1.36</PrezzoTotale><AliquotaIVA>10.00</AliquotaIVA></DettaglioLinee>
<DettaglioLinee><NumeroLinea>5</NumeroLinea><Descrizione>Canone di abbonamento alla televisione</Descrizione><Quantita>1.00</Quantita><PrezzoUnitario>9.00</PrezzoUnitario><PrezzoTotale>9.00</PrezzoTotale><AliquotaIVA>0.00</AliquotaIVA><Natura>N2.2</Natura></DettaglioLinee>
</DatiBeniServizi></FatturaElettronicaBody></p:FatturaElettronica>"#;

    #[test]
    fn xml_lines() {
        let Invoice::Lines(d) = read(XML.as_bytes()).unwrap() else { panic!("atteso Lines") };
        assert_eq!(d.total_eur, Some(76.47));
        assert_eq!(d.tv_fee_eur, 9.0);
        assert_eq!(d.kwh, Some(210.0));
        assert!((d.energy_price.unwrap() - 41.58 / 210.0).abs() < 1e-9);
        assert_eq!(d.excise, Some(0.0227));
        assert_eq!(d.vat_pct, Some(10.0));
        assert_eq!(d.period.as_deref(), Some("01/09/2026 – 30/09/2026"));
    }

    #[test]
    fn xml_with_pdf_attachment() {
        let pdf = base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.4 finto");
        let xml = XML.replace(
            "</FatturaElettronicaBody>",
            &format!("<Allegati><NomeAttachment>bolletta.pdf</NomeAttachment><FormatoAttachment>PDF</FormatoAttachment><Attachment>{pdf}</Attachment></Allegati></FatturaElettronicaBody>"),
        );
        assert!(matches!(read(xml.as_bytes()).unwrap(), Invoice::Pdf(b) if b.starts_with(b"%PDF")));
    }

    /// p7m costruito a mano: SEQUENCE { OID, [0] { SEQUENCE { ..., OCTET STRING spezzata(xml) } } }
    #[test]
    fn p7m_chunked_octets() {
        fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
            let mut v = vec![tag];
            let n = content.len();
            if n < 0x80 {
                v.push(n as u8);
            } else if n < 0x100 {
                v.extend([0x81, n as u8]);
            } else {
                v.extend([0x82, (n >> 8) as u8, n as u8]);
            }
            v.extend_from_slice(content);
            v
        }
        let xml = XML.as_bytes();
        let chunks: Vec<u8> = xml.chunks(1000).flat_map(|c| tlv(0x04, c)).collect();
        let octets = tlv(0x24, &chunks);
        let inner = tlv(0x30, &[tlv(0x06, &[0x2a, 0x86, 0x48]), tlv(0xa0, &octets)].concat());
        let der = tlv(0x30, &[tlv(0x06, &[0x2a, 0x86, 0x48]), tlv(0xa0, &inner)].concat());
        assert!(looks_like_p7m(&der));
        let Invoice::Lines(d) = read(&der).unwrap() else { panic!() };
        assert_eq!(d.kwh, Some(210.0));
        // anche in base64
        let b64 = base64::engine::general_purpose::STANDARD.encode(&der);
        assert!(matches!(read(b64.as_bytes()).unwrap(), Invoice::Lines(_)));
    }
}
