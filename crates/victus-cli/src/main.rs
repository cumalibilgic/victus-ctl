//! `victus`: command-line control for the HP Victus 16-r1xxx (board 8C99).

use std::process::ExitCode;

#[cfg(windows)]
mod commands;
#[cfg(windows)]
mod ctrl;

const USAGE: &str = "\
victus - HP Victus 16-r1xxx (board 8C99) control via the BIOS WMI interface

USAGE:
    victus status [--json]              Read board, fan speeds, GPU modes,
                                        temperatures and design data
    victus watch [--interval <s>]       Print fan speeds, GPU mode and
                                        temperatures every <s> seconds
                                        (default 2) until Ctrl+C; read-only
    victus fan auto                     Return fans to firmware control (they run
                                        at 3000 RPM for ~2 min, then the firmware
                                        takes over; they are never stopped)
    victus fan max                      Fans to max; held until Ctrl+C, then auto
    victus fan set <cpu_rpm> <gpu_rpm>  Manual speed, 1500-6000 RPM per fan
                                        (0 0 = auto); held until Ctrl+C, then auto
    victus fan timeout-test [--silent <s> | --poll <s>]
                                        Fan max without keep-alive, to measure
                                        when the firmware reverts (default
                                        --silent 150)
    victus gpu <base|balanced|performance>
                                        GPU power mode (cTGP/PPAB)

OPTIONS:
    --dry-run      Perform reads, print writes without sending them
    --for <s>      fan max / fan set: hold for <s> seconds, then auto
    --json         status: print one JSON object instead of text
    --force        Allow writes on a board other than 8C99 (dangerous)
    -h, --help     Show this help
    -V, --version  Show version

Every write is followed by a read-back. Requires administrator rights.
Writes are refused unless the board is 8C99 (the only one verified).";

fn main() -> ExitCode {
    let mut opts = Opts::default();
    let mut args: Vec<String> = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" => opts.dry_run = true,
            "--json" => opts.json = true,
            "--force" => opts.force = true,
            "--for" => match it.next().and_then(|s| s.parse::<u64>().ok()) {
                Some(s) if (1..=86_400).contains(&s) => opts.hold_for = Some(s),
                _ => return usage_error("--for needs a number of seconds (1-86400)"),
            },
            _ => args.push(a),
        }
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();

    match argv.as_slice() {
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["-V" | "--version"] => {
            println!("victus {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => run(&argv, opts),
    }
}

#[derive(Default, Clone, Copy)]
struct Opts {
    dry_run: bool,
    /// `--json`: machine-readable `status`.
    json: bool,
    /// `--force`: send writes even on an unsupported board.
    force: bool,
    /// `--for <s>`: hold a fan mode this long, then restore auto.
    hold_for: Option<u64>,
}

#[cfg(windows)]
fn run(argv: &[&str], opts: Opts) -> ExitCode {
    use commands::{Hold, Probe};
    use std::time::Duration;
    use victus_core::GpuPreset;

    let dry_run = opts.dry_run;
    let limit = opts.hold_for.map(Duration::from_secs);
    let is_hold = matches!(argv, ["fan", "max"] | ["fan", "set", ..]);
    if limit.is_some() && !is_hold {
        return usage_error("--for only applies to `fan max` and `fan set`");
    }
    let is_status = matches!(argv, [] | ["status"]);
    if opts.json && !is_status {
        return usage_error("--json only applies to `status`");
    }
    let writes = matches!(argv, ["fan", ..] | ["gpu", ..]);
    if writes && !commands::platform_allows_writes(dry_run, opts.force) {
        return ExitCode::from(3);
    }

    match argv {
        [] | ["status"] => commands::status(opts.json),
        ["watch"] => commands::watch(Duration::from_secs(2)),
        ["watch", "--interval", secs] => match secs.parse::<u64>() {
            Ok(s) if (1..=60).contains(&s) => commands::watch(Duration::from_secs(s)),
            _ => usage_error("--interval needs a number of seconds (1-60)"),
        },
        ["fan", "auto"] => commands::fan_auto(dry_run),
        ["fan", "max"] => commands::fan_hold(Hold::Max, limit, dry_run),
        ["fan", "set", cpu, gpu] => match (cpu.parse(), gpu.parse()) {
            (Ok(0), Ok(0)) => commands::fan_auto(dry_run),
            (Ok(cpu_rpm), Ok(gpu_rpm)) => {
                commands::fan_hold(Hold::Manual { cpu_rpm, gpu_rpm }, limit, dry_run)
            }
            _ => usage_error("fan speeds must be whole RPM numbers"),
        },
        ["fan", "timeout-test"] => commands::fan_timeout_test(Probe::Silent(150), dry_run),
        ["fan", "timeout-test", flag, secs] => {
            let Ok(s) = secs.parse::<u64>() else {
                return usage_error("seconds must be a number");
            };
            match *flag {
                "--silent" if (1..=600).contains(&s) => {
                    commands::fan_timeout_test(Probe::Silent(s), dry_run)
                }
                "--poll" if (1..=60).contains(&s) => {
                    commands::fan_timeout_test(Probe::Poll(s), dry_run)
                }
                _ => usage_error("use --silent <1-600> or --poll <1-60>"),
            }
        }
        ["gpu", mode] => match GpuPreset::from_id(mode) {
            Some(p) => commands::gpu(p, dry_run),
            None => usage_error("gpu mode must be base, balanced or performance"),
        },
        _ => usage_error(&format!("unknown command: {}", argv.join(" "))),
    }
}

#[cfg(not(windows))]
fn run(_argv: &[&str], _opts: Opts) -> ExitCode {
    eprintln!("error: this tool only runs on Windows");
    ExitCode::FAILURE
}

fn usage_error(msg: &str) -> ExitCode {
    eprintln!("error: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}
