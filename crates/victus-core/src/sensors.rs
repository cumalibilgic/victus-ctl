//! Temperatures that do not come from the HP BIOS (Windows only).
//!
//! - GPU: the WDDM kernel interface (`D3DKMTQueryAdapterInfo` with
//!   `KMTQAITYPE_ADAPTERPERFDATA`), the same source Task Manager uses. Works
//!   for any GPU whose driver reports it, with no vendor library and no
//!   extra driver.
//! - CPU: Windows has no driver-free way to read the CPU die temperature
//!   (it needs MSR access from kernel mode), and the ACPI thermal zones on
//!   8C99 / F.15 are static (27.9 / 10.1 °C). If LibreHardwareMonitor (or
//!   OpenHardwareMonitor) is running, its WMI sensors are read instead; this
//!   crate never loads a driver itself.

use std::time::{Duration, Instant};

use windows::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo, D3DKMT_ADAPTERINFO,
    D3DKMT_ADAPTERREGISTRYINFO, D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2,
    D3DKMT_QUERYADAPTERINFO, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERREGISTRYINFO,
    KMTQUERYADAPTERINFOTYPE,
};

use crate::thermal::{CpuTemp, GpuTemp};
use crate::wmi::WmiQuery;

/// Temperatures of every GPU whose driver reports one. Adapters without a
/// sensor (or asleep, reported as 0) are left out. Never fails: an error
/// just means an empty list.
pub fn gpu_temperatures() -> Vec<GpuTemp> {
    let mut out = Vec::new();
    for h in enum_adapters() {
        if let Some(c) = perf_temperature(h) {
            out.push(GpuTemp {
                name: adapter_name(h).unwrap_or_else(|| "GPU".into()),
                celsius: c,
            });
        }
        let close = D3DKMT_CLOSEADAPTER { hAdapter: h };
        unsafe {
            let _ = D3DKMTCloseAdapter(&close);
        }
    }
    out
}

/// Opens every adapter; the caller closes each handle.
fn enum_adapters() -> Vec<u32> {
    unsafe {
        let mut e = D3DKMT_ENUMADAPTERS2::default();
        if D3DKMTEnumAdapters2(&mut e).is_err() || e.NumAdapters == 0 {
            return Vec::new();
        }
        let mut infos = vec![D3DKMT_ADAPTERINFO::default(); e.NumAdapters as usize];
        e.pAdapters = infos.as_mut_ptr();
        if D3DKMTEnumAdapters2(&mut e).is_err() {
            return Vec::new();
        }
        infos.truncate(e.NumAdapters as usize);
        infos.iter().map(|a| a.hAdapter).collect()
    }
}

fn query<T>(h: u32, ty: KMTQUERYADAPTERINFOTYPE, data: &mut T) -> bool {
    let mut q = D3DKMT_QUERYADAPTERINFO {
        hAdapter: h,
        Type: ty,
        pPrivateDriverData: (data as *mut T).cast(),
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut q).is_ok() }
}

/// `Temperature` is in tenths of a degree Celsius.
fn perf_temperature(h: u32) -> Option<f32> {
    let mut p = D3DKMT_ADAPTER_PERFDATA::default();
    if !query(h, KMTQAITYPE_ADAPTERPERFDATA, &mut p) {
        return None;
    }
    deci_celsius(p.Temperature)
}

/// Converts the WDDM reading, discarding 0 (no sensor / asleep) and
/// implausible values.
pub(crate) fn deci_celsius(raw: u32) -> Option<f32> {
    let c = raw as f32 / 10.0;
    (raw != 0 && c < 150.0).then_some(c)
}

fn adapter_name(h: u32) -> Option<String> {
    let mut r = D3DKMT_ADAPTERREGISTRYINFO::default();
    if !query(h, KMTQAITYPE_ADAPTERREGISTRYINFO, &mut r) {
        return None;
    }
    let s = &r.AdapterString;
    let len = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    let name = String::from_utf16_lossy(&s[..len]).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// Namespaces of the hardware monitors whose WMI sensors are read, in order.
const MONITORS: [(&str, &str); 2] = [
    (r"root\LibreHardwareMonitor", "LibreHardwareMonitor"),
    (r"root\OpenHardwareMonitor", "OpenHardwareMonitor"),
];

/// How long to wait before looking for a monitor again after none was found.
const RETRY: Duration = Duration::from_secs(60);

/// CPU temperature from a running LibreHardwareMonitor / OpenHardwareMonitor.
///
/// Keeps its WMI connection between reads and looks for the monitor at most
/// once a minute while none is running. Needs COM initialised on the calling
/// thread (as it is after [`crate::wmi::WmiTransport::connect`]).
#[derive(Default)]
pub struct CpuSensor {
    conn: Option<(WmiQuery, &'static str)>,
    last_try: Option<Instant>,
}

impl CpuSensor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read(&mut self) -> Option<CpuTemp> {
        if self.conn.is_none() {
            if self.last_try.is_some_and(|t| t.elapsed() < RETRY) {
                return None;
            }
            self.last_try = Some(Instant::now());
            self.conn = MONITORS
                .iter()
                .find_map(|&(ns, name)| WmiQuery::connect(ns).ok().map(|q| (q, name)));
        }
        let (q, source) = self.conn.as_ref()?;
        let rows = q.temperature_sensors();
        match rows {
            Ok(rows) => crate::thermal::pick_cpu(&rows).map(|celsius| CpuTemp {
                celsius,
                source: (*source).to_string(),
            }),
            Err(_) => {
                // The monitor was closed: reconnect on a later read.
                self.conn = None;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wddm_reading_is_tenths_of_a_degree() {
        assert_eq!(deci_celsius(469), Some(46.9));
        assert_eq!(deci_celsius(0), None, "no sensor or asleep");
        assert_eq!(deci_celsius(65535), None, "implausible");
    }

    #[test]
    fn gpu_read_does_not_fail_without_a_gpu() {
        // CI runners have only the basic display adapter; just make sure the
        // enumeration runs and closes its handles.
        for g in gpu_temperatures() {
            println!("{}: {:.1} °C", g.name, g.celsius);
        }
    }
}
