//! Temperature types shared by every sensor source, and the platform-free
//! parts of reading them.
//!
//! Sources (see `victus status`):
//! - GPU: WDDM performance data (`sensors::gpu_temperatures`, Windows).
//! - CPU: LibreHardwareMonitor / OpenHardwareMonitor over WMI, only if one
//!   of them is running (`sensors::CpuSensor`, Windows).
//!
//! Not used: the HP BIOS temperature query (0x23, as OmenMon sends it). On
//! 8C99 / F.15 it answers (e.g. 49 °C) but does not follow CPU load: it
//! stayed at 48-50 °C under a full all-core load that pushed the fans from
//! 2500 to 4100 RPM. Whether it restarts the firmware fan timeout (like
//! 0x10 does) is not known yet, so it is not sent at all.

/// A GPU temperature from the graphics driver.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuTemp {
    /// Adapter name, e.g. "NVIDIA GeForce RTX 4070 Laptop GPU".
    pub name: String,
    pub celsius: f32,
}

/// A CPU temperature and the program it was read from.
#[derive(Debug, Clone, PartialEq)]
pub struct CpuTemp {
    pub celsius: f32,
    /// e.g. "LibreHardwareMonitor".
    pub source: String,
}

/// One temperature sensor as a hardware monitor lists it over WMI.
#[derive(Debug, Clone, PartialEq)]
pub struct SensorRow {
    /// e.g. "CPU Package".
    pub name: String,
    /// e.g. "/intelcpu/0/temperature/4".
    pub identifier: String,
    pub value: f32,
}

/// Names of the CPU sensor to show, best first.
const CPU_NAMES: [&str; 4] = [
    "CPU Package",
    "Core (Tctl/Tdie)",
    "Core Max",
    "Core Average",
];

/// Picks the CPU temperature from a monitor's temperature sensors: the
/// package sensor if there is one, otherwise the hottest CPU sensor.
pub fn pick_cpu(rows: &[SensorRow]) -> Option<f32> {
    let cpu: Vec<&SensorRow> = rows
        .iter()
        .filter(|r| {
            let id = r.identifier.to_ascii_lowercase();
            (id.starts_with("/intelcpu/") || id.starts_with("/amdcpu/"))
                && r.value.is_finite()
                && r.value > 0.0
                && r.value < 150.0
        })
        .collect();
    CPU_NAMES
        .iter()
        .find_map(|n| cpu.iter().find(|r| r.name.eq_ignore_ascii_case(n)))
        .map(|r| r.value)
        .or_else(|| cpu.iter().map(|r| r.value).reduce(f32::max))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, id: &str, value: f32) -> SensorRow {
        SensorRow {
            name: name.into(),
            identifier: id.into(),
            value,
        }
    }

    #[test]
    fn package_sensor_wins() {
        let rows = [
            row("CPU Core #1", "/intelcpu/0/temperature/0", 71.0),
            row("CPU Package", "/intelcpu/0/temperature/8", 68.0),
            row("GPU Core", "/gpu-nvidia/0/temperature/0", 55.0),
        ];
        assert_eq!(pick_cpu(&rows), Some(68.0));
    }

    #[test]
    fn amd_tctl_is_used() {
        let rows = [row("Core (Tctl/Tdie)", "/amdcpu/0/temperature/2", 63.5)];
        assert_eq!(pick_cpu(&rows), Some(63.5));
    }

    #[test]
    fn hottest_cpu_sensor_is_the_fallback() {
        let rows = [
            row("CPU Core #1", "/intelcpu/0/temperature/0", 60.0),
            row("CPU Core #2", "/intelcpu/0/temperature/1", 66.0),
            row("Temperature", "/lpc/nct6798d/temperature/0", 90.0),
        ];
        assert_eq!(pick_cpu(&rows), Some(66.0));
    }

    #[test]
    fn no_cpu_sensor_or_bogus_values() {
        assert_eq!(pick_cpu(&[]), None);
        let rows = [
            row("GPU Core", "/gpu-nvidia/0/temperature/0", 55.0),
            row("CPU Package", "/intelcpu/0/temperature/8", 0.0),
            row("CPU Core #1", "/intelcpu/0/temperature/0", f32::NAN),
        ];
        assert_eq!(pick_cpu(&rows), None);
    }
}
