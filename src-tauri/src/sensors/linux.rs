//! Sensori su Linux, tutti da `/proc` e `/sys` (niente da installare):
//! carico da `/proc/stat`, watt veri del processore da RAPL (`/sys/class/powercap`, se
//! leggibile), frequenze da cpufreq, memoria da `/proc/meminfo`, monitor dall'EDID di DRM,
//! schermi accesi/spenti dal DPMS dei connettori.

use super::{monitor_info, CpuReading, MonitorInfo, DISPLAY_STATE};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `/proc/stat` arriva al massimo a 100%: il boost non lo porta oltre.
pub const UTIL_FULL_SCALE: f64 = 100.0;

fn read_u64(p: &Path) -> Option<u64> {
    fs::read_to_string(p).ok()?.trim().parse().ok()
}

fn read_trim(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

// ---------------------------------------------------------------- CPU

/// (tempo occupato, tempo totale) in tick, da una riga `cpu ...` di /proc/stat. Serve anche a cpu.rs.
pub fn parse_stat(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().next()?;
    if !line.starts_with("cpu") {
        return None;
    }
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal (guest è già dentro user)
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some((total.saturating_sub(idle), total))
}

/// Un pacchetto del processore: contatore di energia in microjoule, con il suo giro massimo.
struct RaplDomain {
    energy: PathBuf,
    max: u64,
    last: u64,
}

/// Watt veri del processore dal contatore RAPL (Intel, e AMD Zen con kernel recente).
/// Il file `energy_uj` di solito si legge solo da root: serve una regola udev (vedi CLAUDE.md).
struct Rapl {
    domains: Vec<RaplDomain>,
    last_t: Instant,
}

impl Rapl {
    fn new() -> Option<Self> {
        let mut domains = Vec::new();
        for e in fs::read_dir("/sys/class/powercap").ok()?.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            // solo i pacchetti di primo livello ("intel-rapl:0"), non i sottodomini ("intel-rapl:0:1")
            let Some(rest) = name.strip_prefix("intel-rapl:") else { continue };
            if rest.contains(':') {
                continue;
            }
            let dir = e.path();
            if !read_trim(&dir.join("name")).unwrap_or_default().starts_with("package") {
                continue;
            }
            let energy = dir.join("energy_uj");
            let Some(last) = read_u64(&energy) else { continue };
            let max = read_u64(&dir.join("max_energy_range_uj")).unwrap_or(u64::MAX);
            domains.push(RaplDomain { energy, max, last });
        }
        (!domains.is_empty()).then(|| Self { domains, last_t: Instant::now() })
    }

    fn watts(&mut self) -> Option<f64> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_t).as_secs_f64();
        if dt < 0.2 {
            return None;
        }
        let mut uj = 0u64;
        for d in &mut self.domains {
            let cur = read_u64(&d.energy)?;
            uj += rapl_delta(d.last, cur, d.max);
            d.last = cur;
        }
        self.last_t = now;
        Some(uj as f64 / 1e6 / dt)
    }
}

/// Differenza tra due letture del contatore, che ricomincia da zero dopo `max`.
fn rapl_delta(prev: u64, cur: u64, max: u64) -> u64 {
    if cur >= prev {
        cur - prev
    } else {
        max.saturating_sub(prev) + cur
    }
}

pub struct CpuSensor {
    prev: Option<(u64, u64)>,
    rapl: Option<Rapl>,
    freq_files: Vec<PathBuf>,
    base_khz: f64,
}

fn cpu_freq_files() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir("/sys/devices/system/cpu")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.strip_prefix("cpu").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path().join("cpufreq/scaling_cur_freq"))
        .filter(|p| p.exists())
        .collect();
    v.sort();
    v
}

/// Media dei "cpu MHz" di /proc/cpuinfo (per i sistemi senza cpufreq, come WSL).
fn cpuinfo_mhz(text: &str) -> Option<f64> {
    let v: Vec<f64> = text
        .lines()
        .filter(|l| l.starts_with("cpu MHz"))
        .filter_map(|l| l.split(':').nth(1)?.trim().parse().ok())
        .collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// Frequenza di riferimento in kHz: la base dichiarata (intel_pstate), altrimenti il massimo.
fn base_khz() -> f64 {
    let cpu0 = Path::new("/sys/devices/system/cpu/cpu0/cpufreq");
    for f in ["base_frequency", "cpuinfo_max_freq"] {
        if let Some(k) = read_u64(&cpu0.join(f)).filter(|k| *k > 0) {
            return k as f64;
        }
    }
    fs::read_to_string("/proc/cpuinfo").ok().and_then(|t| cpuinfo_mhz(&t)).map(|m| m * 1000.0).unwrap_or(0.0)
}

impl CpuSensor {
    pub fn new() -> Option<Self> {
        let prev = parse_stat(&fs::read_to_string("/proc/stat").ok()?);
        Some(Self { prev, rapl: Rapl::new(), freq_files: cpu_freq_files(), base_khz: base_khz() })
    }

    fn cur_khz(&self) -> Option<f64> {
        let v: Vec<u64> = self.freq_files.iter().filter_map(|p| read_u64(p)).collect();
        if !v.is_empty() {
            return Some(v.iter().sum::<u64>() as f64 / v.len() as f64);
        }
        fs::read_to_string("/proc/cpuinfo").ok().and_then(|t| cpuinfo_mhz(&t)).map(|m| m * 1000.0)
    }

    pub fn read(&mut self) -> Option<CpuReading> {
        let (busy, total) = parse_stat(&fs::read_to_string("/proc/stat").ok()?)?;
        let util = match self.prev {
            Some((pb, pt)) if total > pt => busy.saturating_sub(pb) as f64 / (total - pt) as f64 * 100.0,
            _ => 0.0,
        };
        self.prev = Some((busy, total));
        let perf = self.cur_khz().filter(|_| self.base_khz > 0.0).map(|k| k / self.base_khz * 100.0);
        let watts = self.rapl.as_mut().and_then(|r| r.watts());
        Some(CpuReading { util: util.clamp(0.0, 100.0), perf, watts })
    }
}

/// Frequenza di riferimento della CPU in MHz (0 se non si legge).
pub fn cpu_base_mhz() -> u32 {
    (base_khz() / 1000.0).round() as u32
}

pub fn cpu_name() -> String {
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|t| {
            t.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| crate::lang::tr("CPU sconosciuta", "Unknown CPU").into())
}

// ---------------------------------------------------------------- Memoria

fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let kb = |key: &str| -> Option<u64> {
        text.lines().find(|l| l.starts_with(key))?.split_whitespace().nth(1)?.parse().ok()
    };
    let total = kb("MemTotal:")?;
    let avail = kb("MemAvailable:")?;
    (total > 0).then(|| ((total.saturating_sub(avail)) * 1024, total * 1024))
}

/// (byte in uso, byte totali) della RAM fisica.
pub fn memory() -> Option<(u64, u64)> {
    parse_meminfo(&fs::read_to_string("/proc/meminfo").ok()?)
}

// ---------------------------------------------------------------- GPU (sysfs)

/// Prima scheda AMD con driver amdgpu: cartella `device` e cartella hwmon.
fn amdgpu() -> Option<(PathBuf, PathBuf)> {
    for e in fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev = e.path().join("device");
        if read_trim(&dev.join("vendor")).as_deref() != Some("0x1002") {
            continue;
        }
        let hw = fs::read_dir(dev.join("hwmon")).ok()?.flatten().next()?.path();
        return Some((dev, hw));
    }
    None
}

/// Watt della scheda AMD (`power1_average` o `power1_input`, in microwatt).
pub fn gpu_sysfs_watts() -> Option<f64> {
    let (_, hw) = amdgpu()?;
    let uw = read_u64(&hw.join("power1_average")).or_else(|| read_u64(&hw.join("power1_input")))?;
    Some(uw as f64 / 1e6)
}

/// (carico %, temperatura °C) della scheda AMD.
pub fn gpu_sysfs_stats() -> (Option<f64>, Option<f64>) {
    let Some((dev, hw)) = amdgpu() else { return (None, None) };
    let load = read_u64(&dev.join("gpu_busy_percent")).map(|v| v as f64);
    let temp = read_u64(&hw.join("temp1_input")).map(|m| m as f64 / 1000.0);
    (load, temp)
}

/// Nome della scheda video da `lspci -mm`, se c'è.
pub fn gpu_name_fallback() -> Option<String> {
    let out = std::process::Command::new("lspci").arg("-mm").output().ok()?;
    parse_lspci(&String::from_utf8_lossy(&out.stdout))
}

fn parse_lspci(text: &str) -> Option<String> {
    for line in text.lines() {
        if !(line.contains("VGA compatible") || line.contains("3D controller") || line.contains("Display controller")) {
            continue;
        }
        // 00:02.0 "VGA compatible controller" "Intel Corporation" "HD Graphics 4000" ...
        let parts: Vec<&str> = line.split('"').collect();
        if parts.len() >= 6 {
            let vendor = parts[3].trim();
            let device = parts[5].trim();
            let short = vendor.replace(" Corporation", "").replace(" Technologies Inc.", "");
            return Some(format!("{short} {device}"));
        }
    }
    None
}

// ---------------------------------------------------------------- Batteria

/// Watt erogati dalla batteria, solo se si sta scaricando (con l'alimentatore collegato la
/// corrente va anche a ricaricarla e non dice quanto consuma il PC). Si usa `power_now` (µW);
/// se manca, corrente × tensione (µA × µV).
fn battery_watts(status: &str, power_uw: Option<u64>, current_ua: Option<u64>, voltage_uv: Option<u64>) -> Option<f64> {
    if !status.eq_ignore_ascii_case("discharging") {
        return None;
    }
    let w = match power_uw.filter(|&p| p > 0) {
        Some(p) => p as f64 / 1e6,
        None => current_ua? as f64 * voltage_uv? as f64 / 1e12,
    };
    (w > 0.0 && w < 400.0).then_some(w)
}

pub fn battery() -> super::Battery {
    let mut out = super::Battery::default();
    let Ok(rd) = fs::read_dir("/sys/class/power_supply") else { return out };
    for e in rd.flatten() {
        let p = e.path();
        // niente mouse e tastiere wireless (scope «Device»)
        if read_trim(&p.join("type")).as_deref() != Some("Battery")
            || read_trim(&p.join("scope")).as_deref() == Some("Device")
        {
            continue;
        }
        out.present = true;
        let num = |f: &str| read_trim(&p.join(f)).and_then(|s| s.parse::<u64>().ok());
        let status = read_trim(&p.join("status")).unwrap_or_default();
        if let Some(w) = battery_watts(&status, num("power_now"), num("current_now"), num("voltage_now")) {
            out.discharging_w = Some(out.discharging_w.unwrap_or(0.0) + w);
        }
    }
    out
}

// ---------------------------------------------------------------- Monitor (DRM)

/// Connettori DRM collegati e accesi: cartelle `/sys/class/drm/cardN-XXX`.
fn connected_connectors() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let Ok(rd) = fs::read_dir("/sys/class/drm") else { return v };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || !name.contains('-') {
            continue;
        }
        let p = e.path();
        if read_trim(&p.join("status")).as_deref() != Some("connected") {
            continue;
        }
        // lo schermo di un portatile a coperchio chiuso è «connected» ma «disabled»
        if read_trim(&p.join("enabled")).is_some_and(|s| s == "disabled") {
            continue;
        }
        v.push(p);
    }
    v.sort();
    v
}

/// Da un EDID: (nome, larghezza cm, altezza cm).
fn parse_edid(b: &[u8]) -> Option<(String, u32, u32)> {
    if b.len() < 128 || b[..8] != [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0] {
        return None;
    }
    let (w, h) = (b[21] as u32, b[22] as u32);
    let mut name = String::new();
    for off in [54usize, 72, 90, 108] {
        let d = &b[off..off + 18];
        if d[0] == 0 && d[1] == 0 && d[2] == 0 && d[3] == 0xfc {
            name = d[5..18].iter().take_while(|&&c| c != b'\n' && c != 0).map(|&c| c as char).collect::<String>();
            break;
        }
    }
    let name = name.trim().to_string();
    let name = if name.is_empty() {
        let v = ((b[8] as u16) << 8) | b[9] as u16;
        let l = |s: u16| (((v >> s) & 31) as u8 + 64) as char;
        [l(10), l(5), l(0)].iter().collect::<String>()
    } else {
        name
    };
    Some((name, w, h))
}

fn read_monitors() -> Vec<MonitorInfo> {
    connected_connectors()
        .into_iter()
        .filter_map(|p| {
            let edid = fs::read(p.join("edid")).ok()?;
            let (name, w, h) = parse_edid(&edid)?;
            let id = p.file_name()?.to_string_lossy().to_string();
            Some(monitor_info(id, if name.is_empty() { "Monitor".into() } else { name }, w, h))
        })
        .collect()
}

/// Thread che rilegge l'elenco dei monitor ogni 10 s (collega/scollega).
pub fn spawn_monitor_watcher(target: Arc<Mutex<Vec<MonitorInfo>>>) {
    std::thread::spawn(move || loop {
        *target.lock().unwrap() = read_monitors();
        std::thread::sleep(Duration::from_secs(10));
    });
}

// ---------------------------------------------------------------- Schermi accesi/spenti

/// Stato dai file `dpms` dei connettori («On», «Off», «Standby», «Suspend»): acceso se almeno
/// uno schermo è acceso; se non si legge nulla resta «acceso».
fn display_state_from(states: &[String]) -> u8 {
    if states.is_empty() || states.iter().any(|s| s.eq_ignore_ascii_case("on")) {
        1
    } else {
        0
    }
}

pub fn spawn_display_state_listener() {
    std::thread::spawn(|| loop {
        let states: Vec<String> =
            connected_connectors().iter().filter_map(|p| read_trim(&p.join("dpms"))).collect();
        DISPLAY_STATE.store(display_state_from(&states), Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(3));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_only_when_discharging() {
        assert_eq!(battery_watts("Charging", Some(15_000_000), None, None), None);
        assert_eq!(battery_watts("Full", Some(15_000_000), None, None), None);
        assert_eq!(battery_watts("Discharging", Some(15_250_000), None, None), Some(15.25));
        // senza power_now: 1,2 A × 11,1 V = 13,32 W
        let w = battery_watts("Discharging", None, Some(1_200_000), Some(11_100_000)).unwrap();
        assert!((w - 13.32).abs() < 1e-9);
        assert_eq!(battery_watts("Discharging", Some(0), None, None), None);
    }

    #[test]
    fn stat_busy_and_total() {
        let (busy, total) = parse_stat("cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4").unwrap();
        assert_eq!(total, 1000);
        assert_eq!(busy, 150); // 1000 - (800 idle + 50 iowait)
    }

    #[test]
    fn rapl_wraps_around() {
        assert_eq!(rapl_delta(100, 160, 1000), 60);
        assert_eq!(rapl_delta(990, 10, 1000), 20);
    }

    #[test]
    fn meminfo_used_and_total() {
        let t = "MemTotal:       16000000 kB\nMemFree: 100 kB\nMemAvailable:    4000000 kB\n";
        let (used, total) = parse_meminfo(t).unwrap();
        assert_eq!(total, 16_000_000 * 1024);
        assert_eq!(used, 12_000_000 * 1024);
    }

    #[test]
    fn cpuinfo_average_mhz() {
        let t = "processor : 0\ncpu MHz\t\t: 2000.000\nprocessor : 1\ncpu MHz\t\t: 3000.000\n";
        assert_eq!(cpuinfo_mhz(t), Some(2500.0));
    }

    #[test]
    fn edid_name_and_size() {
        let mut b = vec![0u8; 128];
        b[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        b[8] = 0x4c; // "SAM"
        b[9] = 0x2d;
        b[21] = 60;
        b[22] = 34;
        b[72..77].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
        b[77..90].copy_from_slice(b"LC27RG50\n    ");
        let (name, w, h) = parse_edid(&b).unwrap();
        assert_eq!((name.as_str(), w, h), ("LC27RG50", 60, 34));
        // senza descrittore del nome ripiega sul produttore
        b[72..90].fill(0);
        assert_eq!(parse_edid(&b).unwrap().0, "SAM");
        assert!(parse_edid(&b[..100]).is_none());
    }

    #[test]
    fn lspci_picks_the_vga_line() {
        let t = "00:00.0 \"Host bridge\" \"Intel Corporation\" \"Xeon\" -r09\n\
                 00:02.0 \"VGA compatible controller\" \"Intel Corporation\" \"HD Graphics 4000\" -r09 \"Apple Inc.\" \"x\"\n";
        assert_eq!(parse_lspci(t).as_deref(), Some("Intel HD Graphics 4000"));
    }

    #[test]
    fn displays_off_only_when_all_report_off() {
        assert_eq!(display_state_from(&[]), 1);
        assert_eq!(display_state_from(&["Off".into(), "On".into()]), 1);
        assert_eq!(display_state_from(&["Off".into(), "Standby".into()]), 0);
    }
}
