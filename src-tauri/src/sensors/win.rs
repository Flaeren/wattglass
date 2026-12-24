//! Sensori su Windows: carico CPU (PDH), monitor collegati (WMI), stato acceso/spento
//! degli schermi, memoria.

use super::{monitor_info, CpuReading, MonitorInfo, DISPLAY_STATE};
use serde::Deserialize;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::UI::WindowsAndMessaging::*;

/// «% Processor Utility» arriva a ~125% con tutti i core in boost: il motore lo riporta a 0..1
/// su questa scala.
pub const UTIL_FULL_SCALE: f64 = 125.0;

// ---------------------------------------------------------------- CPU

pub struct CpuSensor {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    /// "% Processor Performance": frequenza attuale rispetto a quella base (come Gestione attività).
    perf: Option<PDH_HCOUNTER>,
}

impl CpuSensor {
    /// "% Processor Utility" tiene conto della frequenza (boost), quindi segue i watt
    /// meglio di "% Processor Time". Nomi inglesi: funzionano anche su Windows in italiano.
    pub fn new() -> Option<Self> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut counter = PDH_HCOUNTER::default();
            let ok = PdhAddEnglishCounterW(
                query,
                w!("\\Processor Information(_Total)\\% Processor Utility"),
                0,
                &mut counter,
            ) == 0
                || PdhAddEnglishCounterW(query, w!("\\Processor(_Total)\\% Processor Time"), 0, &mut counter) == 0;
            if !ok {
                return None;
            }
            let mut pc = PDH_HCOUNTER::default();
            let perf = (PdhAddEnglishCounterW(
                query,
                w!("\\Processor Information(_Total)\\% Processor Performance"),
                0,
                &mut pc,
            ) == 0)
                .then_some(pc);
            PdhCollectQueryData(query);
            Some(Self { query, counter, perf })
        }
    }

    /// Percentuale di utilizzo (può superare 100 con il boost) e % della frequenza base.
    pub fn read(&mut self) -> Option<CpuReading> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let util = Self::value(self.counter)?;
            let perf = self.perf.and_then(|c| Self::value(c));
            Some(CpuReading { util, perf, watts: None })
        }
    }

    unsafe fn value(counter: PDH_HCOUNTER) -> Option<f64> {
        const PDH_FMT_NOCAP100: u32 = 0x8000;
        let mut v = PDH_FMT_COUNTERVALUE::default();
        let fmt = PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100);
        if unsafe { PdhGetFormattedCounterValue(counter, fmt, None, &mut v) } != 0 {
            return None;
        }
        let x = unsafe { v.Anonymous.doubleValue };
        x.is_finite().then_some(x.max(0.0))
    }
}

/// Frequenza base dichiarata dal processore, in MHz (0 se non si legge).
pub fn cpu_base_mhz() -> u32 {
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0")
        .and_then(|k| k.get_value::<u32, _>("~MHz"))
        .unwrap_or(0)
}

// ---------------------------------------------------------------- Memoria

/// (byte in uso, byte totali) della RAM fisica.
pub fn memory() -> Option<(u64, u64)> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    (m.ullTotalPhys > 0).then(|| (m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys))
}

pub fn cpu_name() -> String {
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0")
        .and_then(|k| k.get_value::<String, _>("ProcessorNameString"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| crate::lang::tr("CPU sconosciuta", "Unknown CPU").into())
}

// ---------------------------------------------------------------- GPU

/// Sulle schede non NVIDIA Windows non dà watt né carico senza driver dedicati.
pub fn gpu_sysfs_watts() -> Option<f64> {
    None
}

pub fn gpu_sysfs_stats() -> (Option<f64>, Option<f64>) {
    (None, None)
}

/// Su Windows la batteria non si legge (serve IOCTL_BATTERY_QUERY_INFORMATION): nessuna misura.
pub fn battery() -> super::Battery {
    super::Battery::default()
}

pub fn gpu_name_fallback() -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename = "Win32_VideoController", rename_all = "PascalCase")]
    struct Vc {
        name: Option<String>,
    }
    let con = wmi::WMIConnection::new().ok()?;
    let list: Vec<Vc> = con.query().ok()?;
    list.into_iter().filter_map(|v| v.name).find(|n| !n.to_lowercase().contains("basic"))
}

// ---------------------------------------------------------------- Monitor

#[derive(Deserialize)]
#[serde(rename = "WmiMonitorBasicDisplayParams", rename_all = "PascalCase")]
struct WmiBasic {
    instance_name: String,
    active: bool,
    max_horizontal_image_size: u32,
    max_vertical_image_size: u32,
}

#[derive(Deserialize)]
#[serde(rename = "WmiMonitorID", rename_all = "PascalCase")]
struct WmiId {
    instance_name: String,
    user_friendly_name: Option<Vec<u16>>,
    manufacturer_name: Option<Vec<u16>>,
}

fn u16_str(v: &Option<Vec<u16>>) -> String {
    v.as_ref()
        .map(|v| String::from_utf16_lossy(&v.iter().copied().take_while(|&c| c != 0).collect::<Vec<_>>()))
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn query_monitors(con: &wmi::WMIConnection) -> Option<Vec<MonitorInfo>> {
    let basics: Vec<WmiBasic> = con.query().ok()?;
    let ids: Vec<WmiId> = con.query().unwrap_or_default();
    let mut out = Vec::new();
    for b in basics.into_iter().filter(|b| b.active) {
        let id = ids.iter().find(|i| i.instance_name == b.instance_name);
        let mut name = id.map(|i| u16_str(&i.user_friendly_name)).unwrap_or_default();
        if name.is_empty() {
            name = id.map(|i| u16_str(&i.manufacturer_name)).unwrap_or_default();
        }
        if name.is_empty() {
            name = "Monitor".into();
        }
        out.push(monitor_info(b.instance_name, name, b.max_horizontal_image_size, b.max_vertical_image_size));
    }
    Some(out)
}

/// Thread che rilegge l'elenco dei monitor ogni 10 s (collega/scollega).
pub fn spawn_monitor_watcher(target: Arc<Mutex<Vec<MonitorInfo>>>) {
    std::thread::spawn(move || {
        let con = match wmi::WMIConnection::with_namespace_path("ROOT\\WMI") {
            Ok(c) => c,
            Err(e) => {
                eprintln!("WMI ROOT\\WMI non disponibile: {e}");
                return;
            }
        };
        loop {
            if let Some(list) = query_monitors(&con) {
                *target.lock().unwrap() = list;
            }
            std::thread::sleep(Duration::from_secs(10));
        }
    });
}

// ---------------------------------------------------------------- Schermi accesi/spenti

const WM_POWERBROADCAST_: u32 = 0x0218;
const PBT_POWERSETTINGCHANGE_: usize = 0x8013;
const GUID_CONSOLE_DISPLAY_STATE_: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

unsafe extern "system" fn power_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_POWERBROADCAST_ && wp.0 == PBT_POWERSETTINGCHANGE_ && lp.0 != 0 {
        let s = unsafe { &*(lp.0 as *const POWERBROADCAST_SETTING) };
        if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE_ && s.DataLength >= 1 {
            DISPLAY_STATE.store(s.Data[0], Ordering::Relaxed);
        }
        return LRESULT(1);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Finestra invisibile (solo messaggi) che riceve da Windows l'evento "schermo spento/acceso".
pub fn spawn_display_state_listener() {
    std::thread::spawn(|| unsafe {
        let Ok(hmod) = GetModuleHandleW(None) else { return };
        let class = w!("WattglassPowerListener");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(power_wndproc),
            hInstance: hmod.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!(""),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hmod.into()),
            None,
        ) else {
            return;
        };
        // Alla registrazione Windows invia subito lo stato attuale.
        let _ = RegisterPowerSettingNotification(
            HANDLE(hwnd.0),
            &GUID_CONSOLE_DISPLAY_STATE_,
            REGISTER_NOTIFICATION_FLAGS(0),
        );
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}
