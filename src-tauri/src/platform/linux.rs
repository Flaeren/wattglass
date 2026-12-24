use std::fs::{self, File, TryLockError};
use std::path::PathBuf;
use std::sync::OnceLock;
use tauri::WebviewWindow;

fn home() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."))
}

/// Cartella di configurazione dell'utente: `$XDG_CONFIG_HOME` o `~/.config`.
pub fn config_base() -> PathBuf {
    match std::env::var("XDG_CONFIG_HOME") {
        Ok(p) if !p.is_empty() => PathBuf::from(p),
        _ => home().join(".config"),
    }
}

/// Valore di `XDG_DOWNLOAD_DIR` da un file `user-dirs.dirs`, con `$HOME` risolto.
fn download_dir_from(text: &str, home: &std::path::Path) -> Option<PathBuf> {
    let line = text.lines().find(|l| l.trim_start().starts_with("XDG_DOWNLOAD_DIR"))?;
    let v = line.split_once('=')?.1.trim().trim_matches('"');
    let v = v.replace("$HOME", &home.to_string_lossy());
    (!v.is_empty()).then(|| PathBuf::from(v))
}

/// Cartella Download dell'utente (anche se ha un altro nome, come «Scaricati»).
pub fn downloads_dir() -> Result<PathBuf, String> {
    let h = home();
    let dir = fs::read_to_string(config_base().join("user-dirs.dirs"))
        .ok()
        .and_then(|t| download_dir_from(&t, &h))
        .unwrap_or_else(|| h.join("Downloads"));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Apre una pagina nel browser dell'utente.
pub fn open_url(url: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(url);
    // dentro un AppImage le librerie dell'AppImage non devono finire nel browser
    if std::env::var_os("APPIMAGE").is_some() {
        for v in ["LD_LIBRARY_PATH", "GTK_PATH", "GIO_MODULE_DIR"] {
            cmd.env_remove(v);
        }
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Su Linux la finestra delle impostazioni non ha effetti di sistema: ci pensa il CSS
/// (fondo scuro pieno, vedi settings.css).
pub fn acrylic_window(_w: &WebviewWindow) {}

/// Su Linux non c'è una regione di ritaglio: gli angoli sono trasparenti (serve un compositore,
/// che Mint/GNOME/KDE hanno) e i clic sugli angoli restano sul widget.
pub fn round_window(_w: &WebviewWindow) {}

/// Contenuto del file `.desktop` per l'avvio all'accesso.
fn desktop_entry(exe: &str) -> String {
    let exe = exe.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "[Desktop Entry]\nType=Application\nName=Wattglass\nComment=Consumo elettrico del PC in tempo reale\nExec=\"{exe}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let file = config_base().join("autostart").join("wattglass.desktop");
    if on {
        // dentro un AppImage l'eseguibile sta in un montaggio temporaneo: va scritto il file .AppImage
        let exe = match std::env::var_os("APPIMAGE") {
            Some(p) => PathBuf::from(p),
            None => std::env::current_exe().map_err(|e| e.to_string())?,
        };
        fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(&file, desktop_entry(&exe.to_string_lossy())).map_err(|e| e.to_string())
    } else {
        match fs::remove_file(&file) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Istanza unica: un blocco sul file `wattglass.lock` (in `$XDG_RUNTIME_DIR`, altrimenti nella
/// cartella temporanea). Il blocco cade da solo quando il processo finisce, anche se crasha.
pub fn already_running() -> bool {
    static LOCK: OnceLock<File> = OnceLock::new();
    let dir = match std::env::var("XDG_RUNTIME_DIR") {
        Ok(p) if !p.is_empty() => PathBuf::from(p),
        _ => std::env::temp_dir(),
    };
    let Ok(f) = File::options().create(true).truncate(false).write(true).open(dir.join("wattglass.lock")) else {
        return false;
    };
    // qualche tentativo: dopo un aggiornamento la copia nuova può partire mentre la vecchia sta uscendo
    for _ in 0..15 {
        match f.try_lock() {
            Ok(()) => {
                // il file resta aperto per tutta la vita del processo, e con lui il blocco
                let _ = LOCK.set(f);
                return false;
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(200)),
            Err(TryLockError::Error(_)) => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_quotes_the_path() {
        let e = desktop_entry("/home/g/Mia App/wattglass");
        assert!(e.contains("Exec=\"/home/g/Mia App/wattglass\"\n"));
        assert!(e.starts_with("[Desktop Entry]\nType=Application\n"));
    }

    #[test]
    fn download_dir_is_localized() {
        let t = "XDG_DESKTOP_DIR=\"$HOME/Scrivania\"\nXDG_DOWNLOAD_DIR=\"$HOME/Scaricati\"\n";
        assert_eq!(
            download_dir_from(t, std::path::Path::new("/home/g")),
            Some(PathBuf::from("/home/g/Scaricati"))
        );
        assert_eq!(download_dir_from("XDG_MUSIC_DIR=\"$HOME/Musica\"", std::path::Path::new("/home/g")), None);
    }
}
