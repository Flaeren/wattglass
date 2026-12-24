//! Chiudere un programma dall'elenco della memoria (la X rossa).
//!
//! La regola sta qui e non nella pagina: dalla pagina arriva solo il nome della riga, i processi si
//! rileggono al momento. Si chiude solo ciò che è sicuramente un programma dell'utente: stessa
//! sessione di Windows, eseguibile leggibile e fuori dalla cartella di Windows. Nel dubbio niente X.
//! Su Linux la X non c'è (mai provata lì).

use crate::memory::{self, Process};
use std::time::{Duration, Instant};

#[derive(serde::Serialize, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Closed,
    /// Ha ricevuto la richiesta ma è ancora aperto.
    Running,
    /// Protetto, oppure Windows non lo permette (per esempio avviato come amministratore).
    Denied,
}

/// Nomi che non si chiudono nemmeno se stanno fuori dalla cartella di Windows.
const NEVER: [&str; 6] = ["explorer", "wattglass", "securityhealthsystray", "memory compression", "system", "registry"];

fn protected_name(exe: &str) -> bool {
    let lower = exe.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    stem.is_empty() || NEVER.contains(&stem)
}

/// `image` è il percorso dell'eseguibile, `windows` la cartella di Windows.
fn user_program(image: &str, windows: &str) -> bool {
    let (image, windows) = (image.to_ascii_lowercase(), windows.to_ascii_lowercase());
    !windows.is_empty() && !image.is_empty() && !image.starts_with(&format!("{}\\", windows.trim_end_matches('\\')))
}

/// Vero se **tutti** i processi della riga si possono chiudere.
pub fn allowed(row: &str, members: &[&Process]) -> bool {
    // le finestre web rimaste senza padrone non si sa di chi siano
    !members.is_empty()
        && row != memory::orphan_web_views()
        && members.iter().all(|p| p.pid != std::process::id() && !protected_name(&p.name) && os::is_users(p.pid))
}

pub fn close(row: &str, force: bool) -> Outcome {
    let Some(all) = memory::processes() else { return Outcome::Denied };
    let members = memory::members(&all, row);
    if members.is_empty() {
        return Outcome::Closed;
    }
    if !allowed(row, &members) {
        return Outcome::Denied;
    }
    let pids: Vec<u32> = members.iter().map(|p| p.pid).collect();
    if force {
        // `filter` + `count`: si prova con tutti, non solo fino al primo che riesce
        if pids.iter().filter(|pid| os::terminate(**pid)).count() == 0 {
            return Outcome::Denied;
        }
    } else {
        os::ask_to_close(&pids);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let Some(now) = memory::processes() else { return Outcome::Running };
        if !members.iter().any(|m| now.iter().any(|p| p.pid == m.pid && p.name == m.name)) {
            return Outcome::Closed;
        }
        if Instant::now() >= deadline {
            return if force { Outcome::Denied } else { Outcome::Running };
        }
    }
}

#[cfg(windows)]
mod os {
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_TERMINATE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };

    fn session(pid: u32) -> Option<u32> {
        let mut id = 0u32;
        unsafe { ProcessIdToSessionId(pid, &mut id) }.ok().map(|_| id)
    }

    fn image(pid: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
            let _ = CloseHandle(h);
            r.ok().map(|_| String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    pub fn is_users(pid: u32) -> bool {
        let windows = std::env::var("SystemRoot").unwrap_or_default();
        session(pid).is_some()
            && session(pid) == session(std::process::id())
            && image(pid).is_some_and(|path| super::user_program(&path, &windows))
    }

    /// Come la X della finestra: il programma può chiedere di salvare.
    pub fn ask_to_close(pids: &[u32]) {
        unsafe extern "system" fn each(window: HWND, data: LPARAM) -> BOOL {
            // `data` punta alla fetta di PID viva per tutta la chiamata a EnumWindows
            let pids = unsafe { *(data.0 as *const &[u32]) };
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(window, Some(&mut pid));
                if pids.contains(&pid) && IsWindowVisible(window).as_bool() {
                    let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            true.into()
        }
        let _ = unsafe { EnumWindows(Some(each), LPARAM(&pids as *const &[u32] as isize)) };
    }

    pub fn terminate(pid: u32) -> bool {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) else { return false };
            let ok = TerminateProcess(h, 1).is_ok();
            let _ = CloseHandle(h);
            ok
        }
    }
}

#[cfg(not(windows))]
mod os {
    pub fn is_users(_pid: u32) -> bool {
        false
    }
    pub fn ask_to_close(_pids: &[u32]) {}
    pub fn terminate(_pid: u32) -> bool {
        false
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn p(pid: u32, name: &str) -> Process {
        Process { pid, parent: 0, name: name.into(), bytes: 1, cpu: 0 }
    }

    #[test]
    fn windows_folder_and_listed_names_are_never_closed() {
        assert!(!user_program("C:\\WINDOWS\\System32\\svchost.exe", "C:\\Windows"));
        assert!(!user_program("", "C:\\Windows"));
        assert!(!user_program("C:\\App\\a.exe", ""));
        assert!(user_program("C:\\Program Files\\Brave\\brave.exe", "C:\\Windows"));
        assert!(user_program("C:\\WindowsApps\\a.exe", "C:\\Windows"));
        for name in ["explorer.exe", "Explorer.EXE", "wattglass.exe", "Memory Compression", ""] {
            assert!(protected_name(name), "{name}");
        }
        assert!(!protected_name("brave.exe"));
    }

    #[test]
    fn this_process_orphans_and_empty_rows_get_no_x() {
        let me = p(std::process::id(), "qualcosa.exe");
        assert!(!allowed("Qualcosa", &[&me]));
        assert!(!allowed("Qualcosa", &[]));
        let any = p(4, "qualcosa.exe");
        assert!(!allowed(memory::orphan_web_views(), &[&any]));
        assert!(!allowed("Qualcosa", &[&any]), "il PID 4 è il nucleo");
    }

    /// Prova vera: una copia di ping.exe fuori da Windows si chiude, quella di sistema no.
    #[test]
    fn closes_a_user_program_but_not_a_windows_one() {
        use std::process::{Command, Stdio};
        let system = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32\\ping.exe");
        let copy = std::env::temp_dir().join("wg_chiusura_prova.exe");
        std::fs::copy(&system, &copy).unwrap();
        let start = |exe: &std::path::Path| {
            Command::new(exe).args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap()
        };
        let mut windows_ping = start(&system);
        let mut ours = start(&copy);
        std::thread::sleep(Duration::from_millis(500));

        let system_pid = p(windows_ping.id(), "PING.EXE");
        assert!(!allowed("PING", &[&system_pid]));
        // senza finestre la richiesta gentile non arriva a nessuno
        assert_eq!(close("Wg_chiusura_prova", false), Outcome::Running);
        assert_eq!(close("Wg_chiusura_prova", true), Outcome::Closed);
        assert!(ours.wait().is_ok());
        assert!(windows_ping.try_wait().unwrap().is_none());

        let _ = windows_ping.kill();
        let _ = windows_ping.wait();
        let _ = std::fs::remove_file(copy);
    }
}
