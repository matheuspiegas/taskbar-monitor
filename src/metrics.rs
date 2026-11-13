//! Coleta de metricas: CPU, GPU NVIDIA (NVML), rede e processos.

use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::{s, w};
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::*;

// ---------------- NVML (GPU NVIDIA) ----------------
pub struct Nvml {
    dev: *mut c_void,
    util: unsafe extern "C" fn(*mut c_void, *mut [u32; 2]) -> i32,
    mem: unsafe extern "C" fn(*mut c_void, *mut [u64; 3]) -> i32,
    temp: unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32,
}

pub struct GpuInfo {
    pub util: u32,
    pub vram_used: u64,
    pub vram_total: u64,
    pub temp: u32,
}

impl Nvml {
    pub unsafe fn load() -> Option<Nvml> {
        let lib = LoadLibraryW(w!("nvml.dll"))
            .or_else(|_| LoadLibraryW(w!("C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvml.dll")))
            .ok()?;
        let init = GetProcAddress(lib, s!("nvmlInit_v2"))?;
        let get_dev = GetProcAddress(lib, s!("nvmlDeviceGetHandleByIndex_v2"))?;
        let util = GetProcAddress(lib, s!("nvmlDeviceGetUtilizationRates"))?;
        let mem = GetProcAddress(lib, s!("nvmlDeviceGetMemoryInfo"))?;
        let temp = GetProcAddress(lib, s!("nvmlDeviceGetTemperature"))?;
        let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(init);
        let get_dev: unsafe extern "C" fn(u32, *mut *mut c_void) -> i32 = std::mem::transmute(get_dev);
        if init() != 0 {
            return None;
        }
        let mut dev = std::ptr::null_mut();
        if get_dev(0, &mut dev) != 0 {
            return None;
        }
        Some(Nvml {
            dev,
            util: std::mem::transmute(util),
            mem: std::mem::transmute(mem),
            temp: std::mem::transmute(temp),
        })
    }

    pub unsafe fn read(&self) -> Option<GpuInfo> {
        let mut u = [0u32; 2];
        let mut m = [0u64; 3]; // total, free, used
        let mut t = 0u32;
        if (self.util)(self.dev, &mut u) != 0 || (self.mem)(self.dev, &mut m) != 0 {
            return None;
        }
        let _ = (self.temp)(self.dev, 0, &mut t);
        Some(GpuInfo { util: u[0], vram_used: m[2], vram_total: m[0], temp: t })
    }
}

// ---------------- CPU ----------------
fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// (idle, kernel, user) acumulados.
pub unsafe fn cpu_times() -> (u64, u64, u64) {
    let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    let _ = GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u));
    (ft(i), ft(k), ft(u))
}

// ---------------- Rede ----------------
/// Total de bytes (recebidos, enviados) das interfaces fisicas ativas.
pub unsafe fn net_totals() -> (u64, u64) {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if GetIfTable2(&mut table).0 != 0 || table.is_null() {
        return (0, 0);
    }
    let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
    let (mut rx, mut tx) = (0u64, 0u64);
    for r in rows {
        let hardware = r.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
        let up = r.OperStatus.0 == 1; // IfOperStatusUp
        let loopback = r.Type == 24; // IF_TYPE_SOFTWARE_LOOPBACK
        if hardware && up && !loopback {
            rx += r.InOctets;
            tx += r.OutOctets;
        }
    }
    FreeMibTable(table as *const c_void);
    (rx, tx)
}

// ---------------- Processos ----------------
pub struct Snap {
    pub at_ms: u64,
    cpu: HashMap<String, u64>, // nome -> tempo de CPU acumulado (100 ns)
    mem: HashMap<String, u64>, // nome -> working set (bytes)
}

pub struct Top {
    pub cpu: Vec<(String, f64)>,
    pub mem: Vec<(String, u64)>,
}

/// Fotografia dos processos, agrupados por nome do executavel.
pub unsafe fn snapshot() -> Snap {
    let mut snap = Snap { at_ms: GetTickCount64(), cpu: HashMap::new(), mem: HashMap::new() };
    let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
        return snap;
    };
    let mut pe = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    if Process32FirstW(h, &mut pe).is_ok() {
        loop {
            if pe.th32ProcessID != 0 {
                if let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pe.th32ProcessID) {
                    let (mut c, mut e, mut k, mut u) =
                        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                    let mut pmc = PROCESS_MEMORY_COUNTERS::default();
                    let ok_t = GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u).is_ok();
                    let ok_m = GetProcessMemoryInfo(
                        p,
                        &mut pmc,
                        std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                    )
                    .is_ok();
                    let _ = CloseHandle(p);
                    if ok_t || ok_m {
                        let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                        let mut name = String::from_utf16_lossy(&pe.szExeFile[..len]);
                        if name.to_ascii_lowercase().ends_with(".exe") {
                            name.truncate(name.len() - 4);
                        }
                        if ok_t {
                            *snap.cpu.entry(name.clone()).or_insert(0) += ft(k) + ft(u);
                        }
                        if ok_m {
                            *snap.mem.entry(name).or_insert(0) += pmc.WorkingSetSize as u64;
                        }
                    }
                }
            }
            if Process32NextW(h, &mut pe).is_err() {
                break;
            }
        }
    }
    let _ = CloseHandle(h);
    snap
}

fn n_cpus() -> f64 {
    let mut si = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut si) };
    (si.dwNumberOfProcessors as f64).max(1.0)
}

/// Top 5 por CPU (entre as duas fotografias) e por memoria (da fotografia mais nova).
pub fn top(prev: &Snap, now: &Snap) -> Top {
    let dt = now.at_ms.saturating_sub(prev.at_ms).max(1) as f64 * 10_000.0; // ms -> 100 ns
    let ncpu = n_cpus();
    let mut cpu: Vec<(String, f64)> = now
        .cpu
        .iter()
        .filter_map(|(name, &t)| {
            let p = prev.cpu.get(name).copied().unwrap_or(t);
            let pct = t.saturating_sub(p) as f64 / (dt * ncpu) * 100.0;
            (pct > 0.0).then(|| (name.clone(), pct))
        })
        .collect();
    cpu.sort_by(|a, b| b.1.total_cmp(&a.1));
    cpu.truncate(5);

    let mut mem: Vec<(String, u64)> = now.mem.iter().map(|(n, &m)| (n.clone(), m)).collect();
    mem.sort_by(|a, b| b.1.cmp(&a.1));
    mem.truncate(5);
    Top { cpu, mem }
}
