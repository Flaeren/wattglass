//! Chi sta usando la CPU. Come memory.rs: si legge solo quando il ventaglio del widget è aperto.
//!
//! Il carico di un processo è il tempo di CPU che ha usato fra due letture, diviso per il tempo di
//! tutti i core nello stesso intervallo (su Windows GetSystemTimes, su Linux la riga `cpu` di
//! /proc/stat): 100% vuol dire tutti i core pieni, come nella scheda Processi di Gestione attività.
//! Le due misure sono nella stessa unità del sistema, quindi non servono conversioni. Quello che il
//! sistema dice occupato ma nessun processo si prende (interrupt, DPC, thread del nucleo su Linux)
//! si mostra come «Sistema e driver».

use crate::memory::{self, Process};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// La prima lettura ne fa due a questa distanza; dopo si confronta con la lettura precedente.
const FIRST_GAP: Duration = Duration::from_millis(500);
/// Oltre questo tempo la lettura precedente è vecchia (ventaglio chiuso e riaperto) e se ne fanno due.
const STALE: Duration = Duration::from_secs(10);

#[derive(Serialize, Debug)]
pub struct App {
    pub name: String,
    /// Percentuale di tutta la CPU.
    pub pct: f64,
    pub count: usize,
    /// Se la riga ha la X (vedi close.rs).
    pub closable: bool,
}

#[derive(Serialize, Debug)]
pub struct Breakdown {
    /// Carico totale in percentuale.
    pub used: f64,
    /// I programmi che usano più CPU, dal primo. Chi non ha usato niente non compare.
    pub apps: Vec<App>,
    pub others: f64,
    pub others_count: usize,
    /// Occupata ma di nessun processo.
    pub system: f64,
}

/// Tempo di CPU di tutti i core dall'avvio: (occupato, totale), nella stessa unità di `Process::cpu`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Times {
    pub busy: u64,
    pub total: u64,
}

struct Sample {
    at: Instant,
    times: Times,
    processes: Vec<Process>,
}

static LAST: Mutex<Option<Sample>> = Mutex::new(None);

/// I processi con `cpu` sostituito dal tempo usato da `before` a `now`. Un PID che prima non c'era (o
/// era di un altro programma) è nato nell'intervallo: conta tutto il suo tempo.
pub fn delta(before: &[Process], now: &[Process]) -> Vec<Process> {
    let prev: HashMap<u32, &Process> = before.iter().map(|p| (p.pid, p)).collect();
    now.iter()
        .map(|p| {
            let start = prev.get(&p.pid).filter(|b| b.name == p.name).map_or(0, |b| b.cpu);
            Process { cpu: p.cpu.saturating_sub(start), ..p.clone() }
        })
        .collect()
}

/// `processes` ha già in `cpu` il tempo dell'intervallo, `busy` e `total` sono quelli di tutti i core.
pub fn group(processes: &[Process], busy: u64, total: u64) -> Breakdown {
    let total = total.max(1) as f64;
    let pct = |v: u64| (v as f64 / total * 100.0).min(100.0);
    let mut apps: Vec<App> = memory::sum_by_row(processes, |p| p.cpu)
        .into_iter()
        .filter(|(_, v, _)| *v > 0)
        .map(|(name, v, count)| App { name, pct: pct(v), count, closable: false })
        .collect();
    let rest = apps.split_off(apps.len().min(memory::TOP));
    let others = rest.iter().map(|a| a.pct).sum::<f64>();
    let listed = apps.iter().map(|a| a.pct).sum::<f64>() + others;
    let used = pct(busy);
    Breakdown { used, apps, others, others_count: rest.len(), system: (used - listed).max(0.0) }
}

fn sample() -> Option<Sample> {
    // prima i processi e poi i tempi totali: così l'intervallo dei totali contiene quello dei processi
    let processes = memory::processes()?;
    Some(Sample { times: times()?, processes, at: Instant::now() })
}

pub fn read() -> Option<Breakdown> {
    let mut last = LAST.lock().ok()?;
    let before = match last.take() {
        Some(s) if s.at.elapsed() < STALE && s.at.elapsed() >= FIRST_GAP / 2 => s,
        _ => {
            let s = sample()?;
            std::thread::sleep(FIRST_GAP);
            s
        }
    };
    let now = sample()?;
    let spent = delta(&before.processes, &now.processes);
    let mut breakdown = group(
        &spent,
        now.times.busy.saturating_sub(before.times.busy),
        now.times.total.saturating_sub(before.times.total),
    );
    for app in &mut breakdown.apps {
        app.closable = crate::close::allowed(&app.name, &memory::members(&now.processes, &app.name));
    }
    *last = Some(now);
    Some(breakdown)
}

#[cfg(windows)]
pub fn times() -> Option<Times> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetSystemTimes(Some(&raw mut idle), Some(&raw mut kernel), Some(&raw mut user)) }.ok()?;
    let v = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    // il tempo del nucleo comprende quello inattivo
    let total = v(kernel) + v(user);
    Some(Times { busy: total.saturating_sub(v(idle)), total })
}

#[cfg(target_os = "linux")]
pub fn times() -> Option<Times> {
    let (busy, total) = crate::sensors::parse_stat(&std::fs::read_to_string("/proc/stat").ok()?)?;
    Some(Times { busy, total })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, name: &str, cpu: u64) -> Process {
        Process { pid, parent, name: name.into(), bytes: 0, cpu }
    }

    #[test]
    fn counts_only_the_time_spent_between_two_readings() {
        let before = [p(1, 0, "brave.exe", 1000), p(2, 0, "gioco.exe", 50), p(3, 0, "vecchio.exe", 7)];
        // il PID 3 ora è di un altro programma: è nato nell'intervallo
        let now = [p(1, 0, "brave.exe", 1300), p(2, 0, "gioco.exe", 50), p(3, 0, "nuovo.exe", 20), p(4, 0, "x.exe", 5)];
        let spent: Vec<(u32, u64)> = delta(&before, &now).iter().map(|p| (p.pid, p.cpu)).collect();
        assert_eq!(spent, [(1, 300), (2, 0), (3, 20), (4, 5)]);
    }

    #[test]
    fn groups_like_memory_hides_idle_programs_and_leaves_the_rest_to_the_system() {
        let list = [
            p(1, 0, "brave.exe", 100),
            p(2, 1, "brave.exe", 50),
            p(3, 0, "wattglass.exe", 10),
            p(4, 3, "msedgewebview2.exe", 20),
            p(5, 0, "dorme.exe", 0),
        ];
        let b = group(&list, 250, 1000);
        let rows: Vec<(&str, f64, usize)> = b.apps.iter().map(|a| (a.name.as_str(), a.pct, a.count)).collect();
        assert_eq!(rows, [("Brave", 15.0, 2), ("Wattglass", 3.0, 2)]);
        assert_eq!((b.used, b.others, b.others_count, b.system), (25.0, 0.0, 0, 7.0));
    }

    #[test]
    fn keeps_the_busiest_and_sums_the_rest() {
        let list: Vec<Process> = (1..=9).map(|i| p(i, 0, &format!("app{i}.exe"), i as u64)).collect();
        let b = group(&list, 40, 100);
        assert_eq!(b.apps.len(), memory::TOP);
        assert_eq!(b.apps[0].name, "App9");
        assert_eq!((b.others, b.others_count, b.system), (6.0, 3, 0.0));
    }

    #[test]
    fn an_empty_interval_does_not_divide_by_zero() {
        let b = group(&[p(1, 0, "a.exe", 5)], 0, 0);
        assert!(b.apps.iter().all(|a| a.pct.is_finite() && a.pct <= 100.0));
        assert_eq!(b.system, 0.0);
    }

    #[test]
    fn reads_this_process() {
        let before = sample().expect("prima lettura");
        // un po' di lavoro vero, così questo processo ha tempo da mostrare
        let until = Instant::now() + Duration::from_millis(300);
        let mut x = 0u64;
        while Instant::now() < until {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        }
        std::hint::black_box(x);
        let now = sample().expect("seconda lettura");
        let spent = delta(&before.processes, &now.processes);
        let me = spent.iter().find(|p| p.pid == std::process::id()).expect("questo processo");
        assert!(me.cpu > 0, "tempo di CPU di questo processo: {}", me.cpu);
        let (busy, total) = (now.times.busy - before.times.busy, now.times.total - before.times.total);
        assert!(busy <= total && total > 0, "occupato {busy}, totale {total}");
        let b = group(&spent, busy, total);
        println!("carico {:.1}%, primo {:?}", b.used, b.apps.first().map(|a| (&a.name, a.pct)));
    }
}
