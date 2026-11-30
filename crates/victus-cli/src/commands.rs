//! Command implementations (Windows only).

use std::process::ExitCode;
use std::time::{Duration, Instant};

use victus_core::gate::{Action, Gate};
use victus_core::protocol::ct;
use victus_core::wmi::WmiTransport;
use victus_core::{Error, GpuPreset, Request, Victus};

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

/// Connects and wraps the transport in a [`Gate`] that prints every write and
/// (when `show_trigger`) every 0x10 trigger, which is a read but precedes 0x27.
fn connect_with(dry_run: bool, show_trigger: bool) -> Result<Dev, ExitCode> {
    let start = Instant::now();
    let t = WmiTransport::connect().map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::FAILURE
    })?;
    if dry_run {
        println!("DRY RUN: reads are performed, writes are only printed.");
    }
    println!(
        "WMI instance   : {} ({} ms)",
        t.instance_name(),
        start.elapsed().as_millis()
    );
    let gate = Gate::new(t, dry_run, move |r: &Request, action| match action {
        Action::Read if show_trigger && r.command_type() == ct::FAN_COUNT => {
            println!("  -> trigger   : {r}");
        }
        Action::Read => {}
        Action::Sent => println!("  -> sent      : {r}"),
        Action::Blocked => println!("  [dry-run] NOT sent: {r}"),
    });
    Ok(Victus::new(gate))
}

fn connect(dry_run: bool) -> Result<Dev, ExitCode> {
    connect_with(dry_run, true)
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn fmt_speeds(dev: &Dev) -> String {
    match dev.fan_speeds() {
        Ok(s) => format!("CPU {} RPM, GPU {} RPM", s.cpu_rpm(), s.gpu_rpm()),
        Err(e) => format!("ERROR {e}"),
    }
}

fn fail(what: &str, e: Error) -> ExitCode {
    eprintln!("error: {what}: {e}");
    ExitCode::FAILURE
}

fn dry_note(dev: &Dev) {
    if dev.transport().is_dry_run() {
        println!("  (dry run: the read-back shows the unchanged current state)");
    }
}

// ---------------------------------------------------------------- status

pub fn status() -> ExitCode {
    let start = Instant::now();
    let Ok(dev) = connect_with(false, false) else {
        return ExitCode::FAILURE;
    };
    let mut failed = false;
    let mut report = |label: &str, r: Result<String, Error>| match r {
        Ok(s) => println!("{label:<15}: {s}"),
        Err(e) => {
            failed = true;
            println!("{label:<15}: ERROR {e}");
        }
    };

    report("Fan count", dev.fan_count().map(|n| n.to_string()));
    report(
        "Fan speed",
        dev.fan_speeds().map(|s| {
            format!(
                "CPU {} RPM, GPU {} RPM  (raw {})",
                s.cpu_rpm(),
                s.gpu_rpm(),
                hex(&s.raw)
            )
        }),
    );
    report(
        "GPU modes",
        dev.gpu_modes().map(|g| {
            format!(
                "cTGP {}, PPAB {}, D-state {}, throttle {} °C  -> {}  (raw {})",
                g.ctgp,
                g.ppab,
                g.dstate,
                g.throttle_c,
                g.preset().map_or("unknown combination", |p| p.name()),
                hex(&g.to_bytes())
            )
        }),
    );
    report("Design data", dev.system_design_data().map(|d| hex(&d)));
    println!("Elapsed        : {} ms", start.elapsed().as_millis());

    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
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
            Ok(()) => println!("Read back      : {}", fmt_speeds(self.0)),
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
        for rpm in [cpu_rpm, gpu_rpm] {
            if let Err(e) = victus_core::device::rpm_to_units(rpm) {
                return fail("fan set", e);
            }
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
            println!("  WARNING: manual fan speeds are not verified on this board yet.");
        }
    }
    if let Err(e) = mode.apply(&dev) {
        return fail("fan write", e);
    }
    println!("Read back      : {}", fmt_speeds(&dev));

    if dry_run {
        let until = limit.map_or("Ctrl+C".to_string(), |d| {
            format!("{} s or Ctrl+C", d.as_secs())
        });
        println!(
            "[dry-run] would now hold this mode, re-sending it every {} s, for {until},\n\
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
            Some(d) => RPM_PRINT.min(d - start.elapsed()),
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
