//! Tray state and actions, independent of the window code so it can be
//! tested against the mock transport.

use std::sync::atomic::{AtomicBool, Ordering};

use victus_core::{CpuTemp, Error, FanSpeeds, GpuModes, GpuPreset, GpuTemp, Transport, Victus};

use crate::icon::{self, Rgb};
use crate::log;

/// True while the tray holds a non-auto fan mode. Read by the panic path,
/// which may not be able to borrow the [`App`].
pub static FAN_HELD: AtomicBool = AtomicBool::new(false);

/// Manual presets offered in the menu (both fans), RPM.
pub const MANUAL_PRESETS: [u32; 7] = [2000, 2500, 3000, 3500, 4000, 4500, 5000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanMode {
    Auto,
    Max,
    /// Same target for both fans, RPM.
    Manual(u32),
}

impl FanMode {
    pub fn label(self) -> String {
        match self {
            FanMode::Auto => "auto".into(),
            FanMode::Max => "max".into(),
            FanMode::Manual(rpm) => format!("manual {rpm}"),
        }
    }
}

pub struct App<T: Transport> {
    pub dev: Victus<T>,
    /// Our own record of the fan mode: 0x26 cannot be trusted on this firmware.
    pub fan: FanMode,
    pub speeds: Option<FanSpeeds>,
    pub gpu: Option<GpuModes>,
    /// Only while LibreHardwareMonitor / OpenHardwareMonitor runs.
    pub cpu_temp: Option<CpuTemp>,
    pub gpu_temps: Vec<GpuTemp>,
    /// Error of the last user action (fan / GPU write). Cleared by the next action.
    pub last_error: Option<String>,
    /// Error of the last periodic read. Cleared as soon as a read succeeds,
    /// so one failed read does not leave the tray in an error state.
    pub read_error: Option<String>,
    pub dry_run: bool,
    /// Cached "start at login" state; `None` until first checked.
    pub autostart: Option<bool>,
    /// Board / BIOS warning shown in the menu (see `victus_core::platform`).
    pub platform_warning: Option<String>,
}

impl<T: Transport> App<T> {
    pub fn new(dev: Victus<T>, dry_run: bool) -> Self {
        Self {
            dev,
            fan: FanMode::Auto,
            speeds: None,
            gpu: None,
            cpu_temp: None,
            gpu_temps: Vec::new(),
            last_error: None,
            read_error: None,
            dry_run,
            autostart: None,
            platform_warning: None,
        }
    }

    fn fail(&mut self, what: &str, e: &Error) {
        let msg = format!("{what}: {e}");
        log::line(&format!("ERROR {msg}"));
        self.last_error = Some(msg);
    }

    fn read_failed(&mut self, what: &str, e: &Error) {
        let msg = format!("{what}: {e}");
        // Log changes only: the refresh timer would repeat it every 5 s.
        if self.read_error.as_deref() != Some(msg.as_str()) {
            log::line(&format!("ERROR {msg}"));
        }
        self.read_error = Some(msg);
    }

    /// Reads fan speeds and GPU modes.
    pub fn refresh(&mut self) {
        let speeds = self.dev.fan_speeds();
        let gpu = self.dev.gpu_modes();
        self.speeds = speeds.as_ref().ok().copied();
        self.gpu = gpu.as_ref().ok().copied();
        match (speeds, gpu) {
            (Err(e), _) => self.read_failed("fan speed read", &e),
            (_, Err(e)) => self.read_failed("GPU mode read", &e),
            _ => self.read_error = None,
        }
    }

    /// Stores temperatures read by the window code (they do not come from
    /// the BIOS transport).
    pub fn set_temps(&mut self, cpu: Option<CpuTemp>, gpus: Vec<GpuTemp>) {
        self.cpu_temp = cpu;
        self.gpu_temps = gpus;
    }

    /// e.g. `CPU 61 °C | GPU 47 °C`; `None` if no sensor reports.
    pub fn temps_line(&self) -> Option<String> {
        let parts: Vec<String> = self
            .cpu_temp
            .iter()
            .map(|c| format!("CPU {:.0} °C", c.celsius))
            .chain(
                self.gpu_temps
                    .iter()
                    .map(|g| format!("GPU {:.0} °C", g.celsius)),
            )
            .collect();
        (!parts.is_empty()).then(|| parts.join(" | "))
    }

    /// The error to show: the last action's, else the last read's.
    pub fn error(&self) -> Option<&str> {
        self.last_error.as_deref().or(self.read_error.as_deref())
    }

    fn apply(&self, mode: FanMode) -> Result<(), Error> {
        match mode {
            FanMode::Auto => self.dev.fan_auto(),
            FanMode::Max => self.dev.set_fan_max(true),
            FanMode::Manual(rpm) => self.dev.set_fan_manual(rpm, rpm),
        }
    }

    /// Switches fan mode, then reads back. On failure falls back to auto.
    pub fn set_fan(&mut self, mode: FanMode) {
        log::line(&format!("fan -> {}", mode.label()));
        self.last_error = None;
        match self.apply(mode) {
            Ok(()) => self.fan = mode,
            Err(e) => {
                self.fail(&format!("fan {}", mode.label()), &e);
                if mode != FanMode::Auto {
                    let _ = self.dev.fan_auto();
                }
                self.fan = FanMode::Auto;
            }
        }
        FAN_HELD.store(self.fan != FanMode::Auto, Ordering::SeqCst);
        self.refresh();
    }

    /// Re-sends a held fan mode (the firmware drops fan max ~120 s after
    /// the last write; reads do not count).
    pub fn keepalive(&mut self) {
        if self.fan == FanMode::Auto {
            return;
        }
        if let Err(e) = self.apply(self.fan) {
            self.fail("fan keep-alive", &e);
        }
    }

    /// Returns the fans to firmware control if we changed them.
    pub fn release_fans(&mut self) {
        if self.fan != FanMode::Auto {
            log::line("fan -> auto (release)");
            if let Err(e) = self.dev.fan_auto() {
                self.fail("fan auto on exit", &e);
            }
            self.fan = FanMode::Auto;
            FAN_HELD.store(false, Ordering::SeqCst);
        }
    }

    /// Writes a GPU preset and verifies it by reading back.
    pub fn set_gpu(&mut self, preset: GpuPreset) {
        log::line(&format!("gpu -> {}", preset.name()));
        self.last_error = None;
        let written = match self.dev.set_gpu_preset(preset) {
            Ok(w) => w,
            Err(e) => return self.fail("GPU mode write", &e),
        };
        self.refresh();
        if !self.dry_run && self.gpu != Some(written) {
            let got = self
                .gpu
                .map_or("nothing".into(), |g| format!("{:?}", g.to_bytes()));
            self.last_error = Some(format!(
                "GPU read-back mismatch: wrote {:?}, read {got}",
                written.to_bytes()
            ));
            log::line(&format!(
                "ERROR {}",
                self.last_error.as_deref().unwrap_or_default()
            ));
        }
    }

    pub fn gpu_preset(&self) -> Option<GpuPreset> {
        self.gpu.and_then(|g| g.preset())
    }

    /// Tooltip text (the shell truncates at 127 characters).
    pub fn tooltip(&self) -> String {
        let rpm = match self.speeds {
            Some(s) => format!("CPU {} / GPU {} RPM", s.cpu_rpm(), s.gpu_rpm()),
            None => "RPM unavailable".into(),
        };
        let gpu = self.gpu_preset().map_or("?", |p| p.id());
        let mut t = format!("victus\n{rpm}\n");
        if let Some(temps) = self.temps_line() {
            t.push_str(&temps);
            t.push('\n');
        }
        t.push_str(&format!("Fan {} | GPU {gpu}", self.fan.label()));
        if self.dry_run {
            t.push_str("\nDRY RUN");
        }
        if self.error().is_some() {
            t.push_str("\nError - open menu");
        }
        t.chars().take(127).collect()
    }

    /// `(disc, hub)` colours for the tray icon.
    pub fn icon_colors(&self) -> (Rgb, Rgb) {
        let disc = if self.speeds.is_none() {
            icon::UNKNOWN
        } else {
            match self.fan {
                FanMode::Auto => icon::FAN_AUTO,
                FanMode::Max => icon::FAN_MAX,
                FanMode::Manual(_) => icon::FAN_MANUAL,
            }
        };
        let hub = match self.gpu_preset() {
            Some(GpuPreset::Performance) => icon::HUB_PERFORMANCE,
            _ => icon::HUB_BALANCED,
        };
        (disc, hub)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use victus_core::gate::Gate;
    use victus_core::mock::MockTransport;

    fn mock() -> MockTransport {
        MockTransport::new()
            .respond(0x10, 0, &[2])
            .respond(0x2D, 0, &[25, 28])
            .respond(0x21, 0, &[0, 1, 1, 87])
            .respond(0x27, 0, &[])
            .respond(0x2E, 0, &[])
            .respond(0x22, 0, &[])
    }

    fn types(m: &MockTransport) -> Vec<u32> {
        m.requests().iter().map(|r| r.command_type()).collect()
    }

    #[test]
    fn start_is_read_only() {
        let m = mock();
        let mut app = App::new(Victus::new(&m), false);
        app.refresh();
        assert!(m.requests().iter().all(|r| !r.is_write()));
        assert_eq!(
            app.tooltip(),
            "victus\nCPU 2500 / GPU 2800 RPM\nFan auto | GPU balanced"
        );
    }

    #[test]
    fn auto_mode_has_no_keepalive_and_no_release_writes() {
        let m = mock();
        let mut app = App::new(Victus::new(&m), false);
        app.keepalive();
        app.release_fans();
        assert!(m.requests().is_empty());
    }

    #[test]
    fn fan_max_is_kept_alive_and_released() {
        let m = mock();
        let mut app = App::new(Victus::new(&m), false);
        app.set_fan(FanMode::Max);
        assert_eq!(app.fan, FanMode::Max);
        app.keepalive();
        app.release_fans();
        assert_eq!(app.fan, FanMode::Auto);
        // (FAN_HELD is process-global and tests run in parallel, so it is not asserted here.)
        // set (trigger, max on), read-back (0x2D, 0x21), keep-alive (trigger, max on),
        // release (trigger, max off, speed 3000 RPM).
        assert_eq!(
            types(&m),
            [0x10, 0x27, 0x2D, 0x21, 0x10, 0x27, 0x10, 0x27, 0x2E]
        );
    }

    #[test]
    fn a_failed_read_does_not_stick() {
        let bad = mock().respond(0x2D, 5, &[]);
        let mut app = App::new(Victus::new(&bad), false);
        app.refresh();
        assert!(app.error().is_some());
        assert!(app.tooltip().contains("Error"));
        assert_eq!(app.icon_colors().0, icon::UNKNOWN);

        let good = mock();
        let mut app = App {
            read_error: app.read_error.take(),
            ..App::new(Victus::new(&good), false)
        };
        app.refresh();
        assert!(app.error().is_none(), "{:?}", app.error());
        assert!(!app.tooltip().contains("Error"));
    }

    #[test]
    fn temperatures_in_tooltip() {
        let m = mock();
        let mut app = App::new(Victus::new(&m), false);
        app.refresh();
        app.set_temps(
            Some(CpuTemp {
                celsius: 61.4,
                source: "LibreHardwareMonitor".into(),
            }),
            vec![GpuTemp {
                name: "RTX".into(),
                celsius: 46.9,
            }],
        );
        assert_eq!(
            app.tooltip(),
            "victus\nCPU 2500 / GPU 2800 RPM\nCPU 61 °C | GPU 47 °C\nFan auto | GPU balanced"
        );
        app.set_temps(None, vec![]);
        assert_eq!(app.temps_line(), None);
    }

    #[test]
    fn failed_fan_write_falls_back_to_auto() {
        let m = mock().respond(0x27, 5, &[]);
        let mut app = App::new(Victus::new(&m), false);
        app.set_fan(FanMode::Max);
        assert_eq!(app.fan, FanMode::Auto);
        assert!(app.last_error.is_some());
        assert_eq!(app.icon_colors().0, icon::FAN_AUTO);
    }

    #[test]
    fn gpu_readback_mismatch_is_reported() {
        // Device keeps reporting balanced although performance was written.
        let m = mock();
        let mut app = App::new(Victus::new(&m), false);
        app.set_gpu(GpuPreset::Performance);
        assert!(app.last_error.as_deref().unwrap().contains("mismatch"));
    }

    #[test]
    fn dry_run_sends_no_writes() {
        let m = mock();
        let gate = Gate::new(&m, true, |_, _| {});
        let mut app = App::new(Victus::new(&gate), true);
        app.set_fan(FanMode::Manual(3000));
        app.keepalive();
        app.set_gpu(GpuPreset::Performance);
        app.release_fans();
        assert!(m.requests().iter().all(|r| !r.is_write()));
        assert!(app.last_error.is_none());
        assert!(app.tooltip().ends_with("DRY RUN"));
    }
}
