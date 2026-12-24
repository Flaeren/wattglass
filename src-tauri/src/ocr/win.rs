//! Lettura del testo da bollette scansionate o fotografate con l'OCR integrato in Windows
//! (Windows.Media.Ocr, lingua italiana) e la resa dei PDF di Windows (Windows.Data.Pdf).
//! Niente da installare: entrambi fanno parte di Windows 10/11.

use windows::core::{Interface, HSTRING};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapDecoder, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{DataWriter, IRandomAccessStream, InMemoryRandomAccessStream};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows_future::IAsyncOperation;

use super::{rows, Word};

/// Al massimo tante pagine: i numeri che servono stanno nelle prime.
const MAX_PAGES: u32 = 6;

fn err(e: windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0)
}

fn init() {
    // Il thread di lavoro di Tauri non ha COM inizializzato; se lo è già, va bene lo stesso.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn stream_from(bytes: &[u8]) -> windows::core::Result<IRandomAccessStream> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.cast::<IAsyncOperation<u32>>()?.join()?;
    writer.FlushAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    stream.cast()
}

fn engine() -> Result<OcrEngine, String> {
    let it = Language::CreateLanguage(&HSTRING::from("it-IT")).map_err(err)?;
    if OcrEngine::IsLanguageSupported(&it).unwrap_or(false) {
        return OcrEngine::TryCreateFromLanguage(&it).map_err(err);
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|_| crate::lang::tr("In Windows non c'è il riconoscimento del testo per l'italiano.", "Windows has no Italian text recognition installed (needed for Italian bills).").to_string())
}

fn recognize(engine: &OcrEngine, bmp: &SoftwareBitmap) -> windows::core::Result<String> {
    let bmp = if bmp.BitmapPixelFormat()? == BitmapPixelFormat::Bgra8 {
        bmp.clone()
    } else {
        SoftwareBitmap::Convert(bmp, BitmapPixelFormat::Bgra8)?
    };
    let result = engine.RecognizeAsync(&bmp)?.join()?;
    let mut words = Vec::new();
    for line in result.Lines()? {
        for w in line.Words()? {
            let r = w.BoundingRect()?;
            words.push(Word { text: w.Text()?.to_string_lossy(), x: r.X, y: r.Y, w: r.Width, h: r.Height });
        }
    }
    Ok(rows(words))
}

/// Testo di un PDF senza testo (scansione): ogni pagina viene resa come immagine a ~300 dpi.
pub fn pdf_text(bytes: &[u8]) -> Result<String, String> {
    init();
    let engine = engine()?;
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(4000).min(4000);
    let stream = stream_from(bytes).map_err(err)?;
    let doc = PdfDocument::LoadFromStreamAsync(&stream).map_err(err)?.join().map_err(err)?;
    let pages = doc.PageCount().map_err(err)?.min(MAX_PAGES);
    let mut text = String::new();
    for i in 0..pages {
        let page = doc.GetPage(i).map_err(err)?;
        let size = page.Size().map_err(err)?; // in DIP, 96 per pollice
        let width = ((size.Width * 300.0 / 96.0) as u32).clamp(800, max_dim);
        let opts = PdfPageRenderOptions::new().map_err(err)?;
        opts.SetDestinationWidth(width).map_err(err)?;
        let out = InMemoryRandomAccessStream::new().map_err(err)?;
        page.RenderWithOptionsToStreamAsync(&out, &opts).map_err(err)?.join().map_err(err)?;
        out.Seek(0).map_err(err)?;
        let decoder = BitmapDecoder::CreateAsync(&out).map_err(err)?.join().map_err(err)?;
        let bmp = decoder.GetSoftwareBitmapAsync().map_err(err)?.join().map_err(err)?;
        text.push_str(&recognize(&engine, &bmp).map_err(err)?);
        text.push('\n');
    }
    Ok(text)
}

/// Testo di una foto o di un'immagine (JPEG, PNG, BMP, TIFF, GIF; HEIC se c'è il codec).
pub fn image_text(bytes: &[u8]) -> Result<String, String> {
    init();
    let engine = engine()?;
    let stream = stream_from(bytes).map_err(err)?;
    let decoder = BitmapDecoder::CreateAsync(&stream)
        .map_err(err)?
        .join()
        .map_err(|_| crate::lang::tr("Questa immagine non si apre: prova con una foto JPEG o PNG.", "This picture does not open: try a JPEG or PNG photo.").to_string())?;
    let (w, h) = (decoder.PixelWidth().map_err(err)?, decoder.PixelHeight().map_err(err)?);
    // Sempre con la trasformazione: raddrizza le foto del telefono (orientamento EXIF)
    // e riduce quelle troppo grandi per l'OCR.
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapInterpolationMode, BitmapTransform, ColorManagementMode, ExifOrientationMode};
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(4000).min(4000);
    let t = BitmapTransform::new().map_err(err)?;
    if w.max(h) > max_dim {
        let k = max_dim as f64 / w.max(h) as f64;
        t.SetScaledWidth((w as f64 * k) as u32).map_err(err)?;
        t.SetScaledHeight((h as f64 * k) as u32).map_err(err)?;
        t.SetInterpolationMode(BitmapInterpolationMode::Fant).map_err(err)?;
    }
    let bmp = decoder
        .GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &t,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .map_err(err)?
        .join()
        .map_err(err)?;
    recognize(&engine, &bmp).map_err(err)
}
