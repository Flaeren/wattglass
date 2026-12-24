//! Chi sta usando la memoria. Si legge solo quando il ventaglio del widget è aperto.
//!
//! Di ogni processo conta la memoria privata che ha in RAM (su Windows la «private working set»,
//! quella di Gestione attività; su Linux `RssAnon`): è l'unica che si può sommare senza contare due
//! volte le parti condivise. La differenza con il totale in uso non appartiene a un processo in
//! particolare (nucleo, driver, pagine condivise, scheda video) e si mostra come tale.
//!
//! Non è RAMMap: quello guarda ogni pagina di RAM fisica e vuole l'amministratore.

use serde::Serialize;
use std::collections::HashMap;

/// Quanti programmi si elencano per nome; gli altri finiscono in una riga sola.
pub const TOP: usize = 6;

/// La riga delle finestre web di cui non si sa più chi le ha aperte.
pub fn orphan_web_views() -> &'static str {
    crate::lang::tr("Finestre web (Edge)", "Web views (Edge)")
}

#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
    pub bytes: u64,
    /// Tempo di CPU usato dall'avvio, nell'unità del sistema (Windows 100 ns, Linux tick):
    /// conta solo la differenza fra due letture, vedi cpu.rs.
    pub cpu: u64,
}

#[derive(Serialize, Debug)]
pub struct App {
    pub name: String,
    pub bytes: u64,
    pub count: usize,
    /// Se la riga ha la X (vedi close.rs).
    pub closable: bool,
}

#[derive(Serialize, Debug)]
pub struct Breakdown {
    pub used: u64,
    pub total: u64,
    /// I programmi più pesanti, dal primo.
    pub apps: Vec<App>,
    pub others: u64,
    pub others_count: usize,
    /// In uso ma di nessun processo.
    pub system: u64,
}

/// Le finestre web (WebView2, WebKit) vanno sul conto del programma che le ha aperte.
fn is_web_view(name: &str) -> bool {
    name.eq_ignore_ascii_case("msedgewebview2.exe") || name.starts_with("WebKit")
}

fn owner<'a>(p: &'a Process, by_pid: &HashMap<u32, &'a Process>) -> &'a Process {
    let mut at = p;
    // il limite ferma i giri chiusi: un PID riusato può risultare figlio di un proprio figlio
    for _ in 0..16 {
        if !is_web_view(&at.name) {
            return at;
        }
        match by_pid.get(&at.parent) {
            Some(up) if up.pid != at.pid => at = up,
            _ => break,
        }
    }
    at
}

fn display_name(exe: &str) -> String {
    let stem = if exe.to_ascii_lowercase().ends_with(".exe") { &exe[..exe.len() - 4] } else { exe };
    match stem.to_ascii_lowercase().as_str() {
        "msedgewebview2" => return orphan_web_views().into(),
        "memory compression" => return crate::lang::tr("Compressa da Windows", "Compressed by Windows").into(),
        "whatsapp.root" => return "WhatsApp".into(),
        "olk" => return "Outlook".into(),
        "msedge" => return "Edge".into(),
        _ => {}
    }
    let mut chars = stem.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// Somma `value` per riga dell'elenco (nome, somma, processi), dal più pesante. Serve anche a cpu.rs.
pub fn sum_by_row(processes: &[Process], value: impl Fn(&Process) -> u64) -> Vec<(String, u64, usize)> {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    let mut sums: HashMap<String, (u64, usize)> = HashMap::new();
    for p in processes {
        let entry = sums.entry(display_name(&owner(p, &by_pid).name)).or_default();
        entry.0 += value(p);
        entry.1 += 1;
    }
    let mut rows: Vec<(String, u64, usize)> = sums.into_iter().map(|(name, (v, n))| (name, v, n)).collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows
}

pub fn group(processes: &[Process], used: u64, total: u64) -> Breakdown {
    let mut apps: Vec<App> = sum_by_row(processes, |p| p.bytes)
        .into_iter()
        .map(|(name, bytes, count)| App { name, bytes, count, closable: false })
        .collect();
    let rest = apps.split_off(apps.len().min(TOP));
    let others = rest.iter().map(|a| a.bytes).sum::<u64>();
    let listed = apps.iter().map(|a| a.bytes).sum::<u64>() + others;
    Breakdown { used, total, apps, others, others_count: rest.len(), system: used.saturating_sub(listed) }
}

pub fn read() -> Option<Breakdown> {
    let (used, total) = crate::sensors::memory()?;
    let processes = processes()?;
    let mut breakdown = group(&processes, used, total);
    for app in &mut breakdown.apps {
        app.closable = crate::close::allowed(&app.name, &members(&processes, &app.name));
    }
    Some(breakdown)
}

/// I processi che stanno dietro una riga dell'elenco.
pub fn members<'a>(processes: &'a [Process], row: &str) -> Vec<&'a Process> {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    processes.iter().filter(|p| display_name(&owner(p, &by_pid).name) == row).collect()
}

/// I primi campi di SYSTEM_PROCESS_INFORMATION (ntdll), quanto basta qui. Il test
/// `reads_this_process` controlla che la disposizione sia quella giusta.
#[cfg(windows)]
#[repr(C)]
struct Entry {
    next: u32,
    threads: u32,
    private_working_set: i64,
    hard_faults: u32,
    threads_high: u32,
    cycles: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    name_len: u16,
    name_max: u16,
    name: *const u16,
    priority: i32,
    pid: usize,
    parent: usize,
}

#[cfg(windows)]
pub fn processes() -> Option<Vec<Process>> {
    use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
    const TOO_SMALL: i32 = 0xC000_0004_u32 as i32; // STATUS_INFO_LENGTH_MISMATCH

    // u64 per avere il blocco allineato a 8 byte, come lo vogliono le voci
    let mut buf: Vec<u64> = vec![0; 64 * 1024];
    for _ in 0..6 {
        let mut needed = 0u32;
        let status = unsafe {
            NtQuerySystemInformation(SystemProcessInformation, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut needed)
        };
        if status.0 == TOO_SMALL {
            buf.resize(needed as usize / 8 + 8 * 1024, 0);
            continue;
        }
        if status.0 < 0 {
            return None;
        }
        let mut out = Vec::new();
        let mut at = buf.as_ptr().cast::<u8>();
        loop {
            // la chiamata è andata bene: le voci sono concatenate dentro `buf` fino a next == 0
            let e = unsafe { &*at.cast::<Entry>() };
            let name = if e.name.is_null() {
                String::new()
            } else {
                String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(e.name, e.name_len as usize / 2) })
            };
            // PID 0 è il processo inattivo, senza nome
            if e.pid != 0 {
                out.push(Process {
                    pid: e.pid as u32,
                    parent: e.parent as u32,
                    name,
                    bytes: e.private_working_set.max(0) as u64,
                    cpu: (e.user_time.max(0) + e.kernel_time.max(0)) as u64,
                });
            }
            if e.next == 0 {
                return Some(out);
            }
            at = unsafe { at.add(e.next as usize) };
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn parse_status(pid: u32, text: &str) -> Option<Process> {
    let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(str::trim);
    // i thread del nucleo non hanno RssAnon
    let kb: u64 = field("RssAnon:")?.split_whitespace().next()?.parse().ok()?;
    Some(Process { pid, parent: field("PPid:")?.parse().ok()?, name: field("Name:")?.to_string(), bytes: kb * 1024, cpu: 0 })
}

/// utime + stime da /proc/PID/stat, in tick. Il nome sta fra parentesi e può contenerne altre.
#[cfg(target_os = "linux")]
fn parse_stat(text: &str) -> Option<u64> {
    let after = &text[text.rfind(')')? + 1..];
    let mut fields = after.split_whitespace().skip(11);
    Some(fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?)
}

#[cfg(target_os = "linux")]
pub fn processes() -> Option<Vec<Process>> {
    let dir = std::fs::read_dir("/proc").ok()?;
    Some(
        dir.flatten()
            .filter_map(|d| {
                let pid: u32 = d.file_name().to_str()?.parse().ok()?;
                let mut p = parse_status(pid, &std::fs::read_to_string(d.path().join("status")).ok()?)?;
                p.cpu = std::fs::read_to_string(d.path().join("stat")).ok().and_then(|t| parse_stat(&t)).unwrap_or(0);
                Some(p)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, name: &str, bytes: u64) -> Process {
        Process { pid, parent, name: name.into(), bytes, cpu: 0 }
    }

    #[test]
    fn groups_by_program_and_gives_web_views_to_their_owner() {
        let list = [
            p(1, 0, "brave.exe", 100),
            p(2, 1, "brave.exe", 50),
            p(3, 0, "wattglass.exe", 10),
            p(4, 3, "msedgewebview2.exe", 20),
            p(5, 4, "msedgewebview2.exe", 30),
            p(6, 999, "msedgewebview2.exe", 5), // chi l'ha aperta non c'è più
        ];
        let b = group(&list, 300, 1000);
        let rows: Vec<(&str, u64, usize)> = b.apps.iter().map(|a| (a.name.as_str(), a.bytes, a.count)).collect();
        assert_eq!(rows, [("Brave", 150, 2), ("Wattglass", 60, 3), ("Finestre web (Edge)", 5, 1)]);
        assert_eq!((b.others, b.others_count, b.system), (0, 0, 85));
    }

    #[test]
    fn keeps_the_biggest_and_sums_the_rest() {
        let list: Vec<Process> = (1..=9).map(|i| p(i, 0, &format!("app{i}.exe"), i as u64 * 10)).collect();
        let b = group(&list, 500, 1000);
        assert_eq!(b.apps.len(), TOP);
        assert_eq!(b.apps[0].name, "App9");
        assert_eq!((b.others, b.others_count, b.system), (60, 3, 50));
    }

    #[test]
    fn a_loop_of_parents_ends_and_system_never_goes_below_zero() {
        let b = group(&[p(1, 2, "msedgewebview2.exe", 40), p(2, 1, "msedgewebview2.exe", 40)], 10, 100);
        assert_eq!(b.apps.iter().map(|a| a.bytes).sum::<u64>(), 80);
        assert_eq!(b.system, 0);
    }

    #[test]
    fn reads_this_process() {
        let list = processes().expect("elenco dei processi");
        let me = list.iter().find(|p| p.pid == std::process::id()).expect("questo processo");
        assert!(me.name.starts_with("wattglass"), "nome letto: {}", me.name.chars().take(10).collect::<String>());
        assert!(me.bytes > 500 * 1024 && me.bytes < 2 << 30, "byte letti: {}", me.bytes);
        let all: u64 = list.iter().map(|p| p.bytes).sum();
        let (used, total) = crate::sensors::memory().unwrap();
        assert!(all < total, "somma {all}, totale {total}");
        println!("processi {}, privata {:.1} GB su {:.1} in uso", list.len(), all as f64 / 1e9, used as f64 / 1e9);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_a_proc_status_file() {
        let text = "Name:\tbrave\nPPid:\t7\nVmRSS:\t 900 kB\nRssAnon:\t  600 kB\n";
        let p = parse_status(42, text).unwrap();
        assert_eq!((p.pid, p.parent, p.name.as_str(), p.bytes), (42, 7, "brave", 600 * 1024));
        assert!(parse_status(2, "Name:\tkthreadd\nPPid:\t0\n").is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_a_proc_stat_line_with_spaces_and_brackets_in_the_name() {
        let text = "42 (Web (Content) x) S 7 42 42 0 -1 4194560 100 0 0 0 1234 56 0 0 20 0 1 0 100 0 0";
        assert_eq!(parse_stat(text), Some(1290));
        assert_eq!(parse_stat("42 (corto) S 7"), None);
    }
}
