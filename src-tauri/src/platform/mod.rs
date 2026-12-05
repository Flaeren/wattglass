//! Parti che dipendono dal sistema: effetto della finestra impostazioni, ritaglio del widget,
//! avvio automatico, istanza unica, cartella Download.

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
