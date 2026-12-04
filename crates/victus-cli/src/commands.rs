//! Command implementations (Windows only).

use std::process::ExitCode;
use std::time::{Duration, Instant};

use victus_core::device::{FAN_RELEASE_RPM, FIRMWARE_FAN_TIMEOUT_S};
use victus_core::gate::{Action, Gate};
use victus_core::report::{hex, Status};
use victus_core::sensors::{gpu_temperatures, CpuSensor};
use victus_core::wmi::WmiTransport;
use victus_core::{platform, CpuTemp, Error, GpuPreset, GpuTemp, Request, Support, Victus};

use crate::ctrl;

type Dev = Victus<Gate<WmiTransport>>;

/// Fan modes are re-sent at least this often while held (some Victus S
/// firmwares fall back to auto after ~120 s without a WMI command).
const KEEPALIVE: Duration = Duration::from_secs(30);
/// How often RPM is printed while a fan mode is held.
const RPM_PRINT: Duration = Duration::from_secs(5);
/// Both fans at or above this count as "at max" in the timeout test.
const MAX_RPM: u32 = 4500;
/// Upper bound for the timeout test.
const TIMEOUT_TEST_LIMIT: u64 = 600;

/// Checks the board before any command that may write. Prints a warning for
/// an untested BIOS; refuses an unsupported board unless `force` (or a dry
/// run, which sends no writes).
pub fn platform_allows_writes(dry_run: bool, force: bool) -> bool {
    for c in platform::conflicts(true) {
        eprintln!("warning: {c}.");
    }
    let p = platform::detect();
    let Some(warning) = p.warning() else {
        return true;
    };
    match p.support() {
        Support::Unsupported if dry_run => {
            eprintln!("warning: {warning}");
            true
        }
        Support::Unsupported if force => {
            eprintln!("warning: {warning}\nwarning: --force given, continuing anyway.");
            true
        }
        Support::Unsupported => {
            eprintln!(
                "error: {warning}.\n\
                 Detected: {p}\n\
                 Refusing to send BIOS writes. `victus status` and --dry-run still work;\n\
                 --force overrides this check at your own risk."
            );
            false
        }
        _ => {
            eprintln!("warning: {warning}");
            true
        }
    }
}

/// Connects and wraps the transport in a [`Gate`] that prints every write
/// (including the 0x10 trigger). `quiet` suppresses the connection banner
/// (for `status --json`).
fn connect_with(dry_run: bool, quiet: bool) -> Result<Dev, ExitCode> {
    let start = Instant::now();
    let t = WmiTransport::connect().map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::FAILURE
    })?;
    if dry_run {
        println!("DRY RUN: reads are performed, writes are only printed.");
    }
    if !quiet {
        println!(
            "WMI instance   : {} ({} ms)",
            t.instance_name(),
            start.elapsed().as_millis()
        );
    }
    let gate = Gate::new(t, dry_run, move |r: &Request, action| match action {
        Action::Read => {}
        Action::Sent => println!("  -> sent      : {r}"),
        Action::Blocked => println!("  [dry-run] NOT sent: {r}"),
    });
    Ok(Victus::new(gate))
}

fn connect(dry_run: bool) -> Result<Dev, ExitCode> {
    connect_with(dry_run, false)
}

fn fmt_speeds(dev: &Dev) -> String {
    match dev.fan_speeds() {
        Ok(s) => format!("CPU {} RPM, GPU {} RPM", s.cpu_rpm(), s.gpu_rpm()),
        Err(e) => format!("ERROR {e}"),
    }
}

/// e.g. `CPU 61.2 °C, GPU 46.9 °C`; `None` if nothing reports a temperature.
fn fmt_temps(cpu: Option<&CpuTemp>, gpus: &[GpuTemp]) -> Option<String> {
    let mut parts: Vec<String> = cpu
        .map(|c| format!("CPU {:.1} °C", c.celsius))
        .into_iter()
        .collect();
    let many = gpus.len() > 1;
    for (i, g) in gpus.iter().enumerate() {
        let label = if many {
            format!("GPU{}", i + 1)
        } else {
            "GPU".into()
        };
        parts.push(format!("{label} {:.1} °C", g.celsius));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn fail(what: &str, e: Error) -> ExitCode {
    eprintln!("error: {what}: {e}");
    ExitCode::FAILURE
}

/// What happens after [`Victus::fan_auto`]: the fans are not stopped, they
/// run at the release speed until the firmware takes over.
fn handover_note(dev: &Dev) {
    if dev.transport().is_dry_run() {
        return;
    }
    println!(
        "  Fans run at {FAN_RELEASE_RPM} RPM until the firmware resumes automatic control \
         (~{FIRMWARE_FAN_TIMEOUT_S} s)."
    );
}

fn dry_note(dev: &Dev) {
    if dev.transport().is_dry_run() {
        println!("  (dry run: the read-back shows the unchanged current state)");
    }
}

// ---------------------------------------------------------------- status

pub fn status(json: bool) -> ExitCode {
    let start = Instant::now();
    let Ok(dev) = connect_with(false, json) else {
        return ExitCode::FAILURE;
    };
    let st = Status::read(&dev, platform::detect())
        .with_sensors(gpu_temperatures(), CpuSensor::new().read());
    let code = if st.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };
    if json {
        println!("{}", st.to_json());
        return code;
    }

    let line = |label: &str, value: String| println!("{label:<15}: {value}");
    let or_err = |r: Result<String, &Error>| r.unwrap_or_else(|e| format!("ERROR {e}"));

    line("Machine", st.platform.to_string());
    if let Some(w) = st.platform.warning() {
        line("Warning", w);
    }
    for c in platform::conflicts(true) {
        line("Warning", c);
    }
    line(
        "Fan speed",
        or_err(st.fan_speeds.as_ref().map(|s| {
            format!(
                "CPU {} RPM, GPU {} RPM  (raw {})",
                s.cpu_rpm(),
                s.gpu_rpm(),
                hex(&s.raw)
            )
        })),
    );
    line(
        "GPU modes",
        or_err(st.gpu_modes.as_ref().map(|g| {
            format!(
                "cTGP {}, PPAB {}, D-state {}, throttle {} °C  -> {}  (raw {})",
                g.ctgp,
                g.ppab,
                g.dstate,
                g.throttle_c,
                g.preset().map_or("unknown combination", |p| p.name()),
                hex(&g.to_bytes())
            )
        })),
    );
    line(
        "CPU temp",
        st.cpu_temp.as_ref().map_or(
            "unavailable (needs LibreHardwareMonitor running, see README)".into(),
            |c| format!("{:.1} °C  (from {})", c.celsius, c.source),
        ),
    );
    if st.gpu_temps.is_empty() {
        line(
            "GPU temp",
            "unavailable (driver reports none, or GPU asleep)".into(),
        );
    }
    for g in &st.gpu_temps {
        line("GPU temp", format!("{:.1} °C  ({})", g.celsius, g.name));
    }
    line(
        "Design data",
        or_err(st.design_data.as_ref().map(|d| hex(d))),
    );
    line("Elapsed", format!("{} ms", start.elapsed().as_millis()));
    code
}

// ---------------------------------------------------------------- watch

/// Prints fan speeds and the GPU mode every `every` until Ctrl+C. Read-only.
pub fn watch(every: Duration) -> ExitCode {
    let Ok(dev) = connect_with(false, false) else {
        return ExitCode::FAILURE;
    };
    ctrl::install();
    println!(
        "Reading every {} s (read-only). Press Ctrl+C to stop.",
        every.as_secs()
    );
    let start = Instant::now();
    let mut cpu = CpuSensor::new();
    loop {
        let gpu = match dev.gpu_modes() {
            Ok(g) => g.preset().map_or("unknown", |p| p.id()).to_string(),
            Err(e) => format!("ERROR {e}"),
        };
        let temps = fmt_temps(cpu.read().as_ref(), &gpu_temperatures())
            .map_or(String::new(), |t| format!("  |  {t}"));
        println!(
            "[{:>5} s] {}  |  GPU {gpu}{temps}",
            start.elapsed().as_secs(),
            fmt_speeds(&dev)
        );
        if !ctrl::sleep_unless_stopped(every) {
            break;
        }
    }
    ctrl::mark_done();
    ExitCode::SUCCESS
}

// ---------------------------------------------------------------- gpu

pub fn gpu(preset: GpuPreset, dry_run: bool) -> ExitCode {
    let Ok(dev) = connect(dry_run) else {
        return ExitCode::FAILURE;
    };
    println!("Setting GPU mode: {}", preset.name());
    let written = match dev.set_gpu_preset(preset) {
        Ok(w) => w,
        Err(e) => return fail("GPU mode write", e),
    };
    match dev.gpu_modes() {
        Ok(now) => {
            let ok = now == written;
            let verdict = match (dry_run, ok) {
                (true, _) => "",
                (false, true) => "OK",
                (false, false) => "MISMATCH",
            };
            println!(
                "Read back      : {}  -> {}  {verdict}",
                hex(&now.to_bytes()),
                now.preset().map_or("unknown combination", |p| p.name()),
            );
            dry_note(&dev);
            if ok || dry_run {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => fail("GPU mode read-back", e),
    }
}

// ---------------------------------------------------------------- fans

/// Returns the fans to auto when dropped: normal exit, early return, Ctrl+C
/// (via the stop flag) and panics (unwinding).
struct FanGuard<'a>(&'a Dev);

impl Drop for FanGuard<'_> {
    fn drop(&mut self) {
        println!("Restoring automatic fan control...");
        match self.0.fan_auto() {
            Ok(()) => {
                println!("Read back      : {}", fmt_speeds(self.0));
                handover_note(self.0);
            }
            Err(e) => {
                eprintln!("error: could not restore fan auto: {e}\nRun `victus fan auto` now.")
            }
        }
        ctrl::mark_done();
    }
}

pub fn fan_auto(dry_run: bool) -> ExitCode {
    let Ok(dev) = connect(dry_run) else {
        return ExitCode::FAILURE;
    };
    println!("Setting fans to automatic");
    let r = dev.fan_auto();
    println!("Read back      : {}", fmt_speeds(&dev));
    if r.is_ok() {
        handover_note(&dev);
    }
    dry_note(&dev);
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail("fan auto", e),
    }
}

#[derive(Clone, Copy)]
pub enum Hold {
    Max,
    Manual { cpu_rpm: u32, gpu_rpm: u32 },
}

impl Hold {
    fn apply(self, dev: &Dev) -> Result<(), Error> {
        match self {
            Hold::Max => dev.set_fan_max(true),
            Hold::Manual { cpu_rpm, gpu_rpm } => dev.set_fan_manual(cpu_rpm, gpu_rpm),
        }
    }
}

/// Applies a fan mode and holds it (re-sending it every [`KEEPALIVE`]) until
/// Ctrl+C, the window is closed or `limit` elapses, then returns the fans to auto.
pub fn fan_hold(mode: Hold, limit: Option<Duration>, dry_run: bool) -> ExitCode {
    // Validate before touching the hardware.
    if let Hold::Manual { cpu_rpm, gpu_rpm } = mode {
        if let Err(e) = victus_core::device::check_manual_rpm(cpu_rpm, gpu_rpm) {
            return fail("fan set", e);
        }
    }
    let Ok(dev) = connect(dry_run) else {
        return ExitCode::FAILURE;
    };
    ctrl::install();
    let guard = FanGuard(&dev);

    match mode {
        Hold::Max => println!("Setting fans to max"),
        Hold::Manual { cpu_rpm, gpu_rpm } => {
            println!("Setting fans to CPU {cpu_rpm} RPM, GPU {gpu_rpm} RPM");
        }
    }
    if let Err(e) = mode.apply(&dev) {
        return fail("fan write", e);
    }
    println!("Read back      : {}", fmt_speeds(&dev));

    if dry_run {
        let until = limit.map_or("until Ctrl+C".to_string(), |d| {
            format!("for {} s (or until Ctrl+C)", d.as_secs())
        });
        println!(
            "[dry-run] would now hold this mode {until}, re-sending it every {} s,\n\
             then restore auto with:",
            KEEPALIVE.as_secs()
        );
        drop(guard);
        return ExitCode::SUCCESS;
    }

    match limit {
        Some(d) => println!(
            "Holding for {} s (re-sent every {} s). Ctrl+C returns to auto earlier.",
            d.as_secs(),
            KEEPALIVE.as_secs()
        ),
        None => println!(
            "Holding (re-sent every {} s). Press Ctrl+C or close the window to return to auto.",
            KEEPALIVE.as_secs()
        ),
    }
    let start = Instant::now();
    let mut last_send = Instant::now();
    let mut code = ExitCode::SUCCESS;
    loop {
        let step = match limit {
            Some(d) if start.elapsed() >= d => break,
            Some(d) => RPM_PRINT.min(d.saturating_sub(start.elapsed())),
            None => RPM_PRINT,
        };
        if !ctrl::sleep_unless_stopped(step) {
            println!("Stop requested.");
            break;
        }
        if last_send.elapsed() >= KEEPALIVE {
            if let Err(e) = mode.apply(&dev) {
                eprintln!("error: keep-alive failed: {e}");
                code = ExitCode::FAILURE;
                break;
            }
            last_send = Instant::now();
        }
        println!("[{:>5} s] {}", start.elapsed().as_secs(), fmt_speeds(&dev));
    }
    drop(guard);
    code
}

pub enum Probe {
    /// Send nothing for N seconds, then read once.
    Silent(u64),
    /// Read fan speed every N seconds (reads may themselves reset the timer).
    Poll(u64),
}

/// Measures how long the firmware keeps fan max without further commands.
pub fn fan_timeout_test(probe: Probe, dry_run: bool) -> ExitCode {
    let Ok(dev) = connect(dry_run) else {
        return ExitCode::FAILURE;
    };
    ctrl::install();
    let guard = FanGuard(&dev);

    println!("Timeout test: fan max ON, then no keep-alive.");
    if let Err(e) = dev.set_fan_max(true) {
        return fail("fan max", e);
    }
    let t0 = Instant::now();
    if dry_run {
        match probe {
            Probe::Silent(s) => {
                println!("[dry-run] would send nothing for {s} s, then read fan speed once")
            }
            Probe::Poll(s) => println!(
                "[dry-run] would read fan speed every {s} s for up to {TIMEOUT_TEST_LIMIT} s"
            ),
        }
        drop(guard);
        return ExitCode::SUCCESS;
    }

    let at_max = |rpm: (u32, u32)| rpm.0 >= MAX_RPM && rpm.1 >= MAX_RPM;
    let read = |dev: &Dev| dev.fan_speeds().map(|s| (s.cpu_rpm(), s.gpu_rpm()));

    match probe {
        Probe::Silent(secs) => {
            println!("Sending NO WMI commands for {secs} s (Ctrl+C aborts and restores auto)...");
            if !ctrl::sleep_unless_stopped(Duration::from_secs(secs)) {
                println!("Aborted after {} s.", t0.elapsed().as_secs());
                drop(guard);
                return ExitCode::FAILURE;
            }
            match read(&dev) {
                Ok(rpm) => println!(
                    "After {} s without commands: CPU {} RPM, GPU {} RPM -> {}",
                    t0.elapsed().as_secs(),
                    rpm.0,
                    rpm.1,
                    if at_max(rpm) {
                        "STILL AT MAX"
                    } else {
                        "NOT at max (reverted?)"
                    }
                ),
                Err(e) => eprintln!("error: read: {e}"),
            }
        }
        Probe::Poll(every) => {
            println!(
                "Reading every {every} s, up to {TIMEOUT_TEST_LIMIT} s. Note: each read is a WMI \
                 command and may itself reset the firmware timer."
            );
            let mut reached = false;
            while t0.elapsed().as_secs() < TIMEOUT_TEST_LIMIT
                && ctrl::sleep_unless_stopped(Duration::from_secs(every))
            {
                match read(&dev) {
                    Ok(rpm) => {
                        println!(
                            "[{:>4} s] CPU {} RPM, GPU {} RPM",
                            t0.elapsed().as_secs(),
                            rpm.0,
                            rpm.1
                        );
                        if at_max(rpm) {
                            reached = true;
                        } else if reached {
                            println!("Fans left max after ~{} s.", t0.elapsed().as_secs());
                            break;
                        }
                    }
                    Err(e) => eprintln!("error: read: {e}"),
                }
            }
        }
    }
    drop(guard);
    ExitCode::SUCCESS
}
