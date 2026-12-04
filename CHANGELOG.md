# Changelog

All notable changes to this project. Versions follow
[Semantic Versioning](https://semver.org/); before 1.0, a minor version may
change behaviour.

## [0.4.0] - Unreleased

### Added

- **Temperatures** in `victus status`, `status --json` (`temperatures`),
  `victus watch` and the tray tooltip and menu. None of them is a BIOS call,
  so they never affect a held fan mode.
  - GPU: from the graphics driver (WDDM performance data, as in Task
    Manager); no extra software. Verified on the RTX 4070 Laptop GPU.
  - CPU: from LibreHardwareMonitor or OpenHardwareMonitor over WMI while one
    of them runs ("CPU Package"). Windows exposes the CPU die temperature
    only to kernel drivers, and victus installs none.
- Warning before `fan` / `gpu` writes, in `victus status` and in the tray
  menu when OMEN Gaming Hub (`OmenCap.exe`,
  `OmenCommandCenterBackground.exe`) runs, and in the CLI when
  `victus-tray` runs: both write the same BIOS settings and can override
  the CLI's fan mode.

### Fixed

- Tray: one failed periodic read left the tooltip at "Error - open menu"
  until the next menu action. A read error now clears on the next
  successful read and is logged once instead of every 5 s.
- `victus-tray --install` ignored `--force` / `--dry-run`, and so did
  **Start at login** in the menu, so on a board that needs `--force` the
  login task did not start. The flags are now passed to the task, in either
  order (`--force --install` or `--install --force`).
- Tray log: at 256 KB the log was deleted; it is now kept as `tray.log.1`.
- `fan max --for <s>` / `fan set ... --for <s>` could panic on a duration
  underflow if the limit passed between two clock reads (the fans were
  still restored by the guard).

### Not used (measured on 8C99 / F.15)

- The HP BIOS temperature query 0x23 (OmenMon's "GetTemperature") answers
  with ~49 °C, but stayed at 48-50 °C under a full all-core load that
  raised the fans from 2500 to 4100 RPM: it is not the CPU. Whether it
  restarts the firmware fan timeout could not be measured while OMEN Gaming
  Hub was running, so it is not sent.
- The ACPI thermal zones (`MSAcpi_ThermalZoneTemperature`) are static
  (27.9 °C and 10.1 °C).

## [0.3.0] - 2026-12-02

### Fixed

- **Returning to automatic fan control stopped both fans.** `victus fan auto`
  and every restore path (exit, Ctrl+C, window close, tray Exit, shutdown)
  sent 0x2E `{0,0}`. Measured on 8C99 / F.15, this put both fans at 0 RPM
  within 10 s, and they stayed there for over 3 minutes at idle, with or
  without HP's service running. Restoring now sets both fans to 3000 RPM and
  lets the firmware take over ~2 minutes later; `{0,0}` is never sent.
- The 0x10 "trigger" restarts the firmware's ~120 s fan timeout, so it is now
  treated as a write: `status` no longer sends it (the JSON `fan_count` field
  is gone) and `--dry-run` withholds it.
- README (Turkish): the usage block was missing `gpu base` and `--for`.
- Dry-run message for held fan modes ("for Ctrl+C").

### Added

- Board check before writes. The board and BIOS version are read from
  `HKLM\HARDWARE\DESCRIPTION\System\BIOS` (no elevation, no extra WMI call).
  On a board other than 8C99 `victus` refuses `fan` / `gpu` writes with exit
  code 3 and `victus-tray` does not start; `--dry-run` still works and
  `--force` overrides. A BIOS other than F.15 only warns.
- `victus status` shows the machine, board and BIOS version.
- `victus status --json`: one JSON object for scripts (`ConvertFrom-Json`).
- `victus watch [--interval <s>]`: read-only live view of fan speeds and the
  GPU mode until Ctrl+C.
- Issue templates for bug and hardware reports, and Dependabot for GitHub
  Actions and Cargo.

### Changed

- After `fan auto` or any restore, the fans run at 3000 RPM for ~2 minutes
  before the firmware's automatic control takes over.
- After a forced kill (`taskkill /F`), running `victus fan auto` is no longer
  needed: the firmware drops the held mode ~2 minutes after the last write.
- Manual fan targets must be 1500-6000 RPM for each fan. A single `0` (one
  fan stopped) or a value below the ~1600 RPM idle speed is refused before
  anything is sent. `victus fan set 0 0` still means auto.
- `victus gpu` accepts mode names in any case (`Performance`).
- CI builds with `--locked`.

### Verified on hardware (8C99 / F.15)

- `status`, `status --json`, `watch`, every `--dry-run`, `gpu base`,
  manual fan targets, the firmware timeout for manual targets (121-125 s),
  Ctrl+Break restore, forced kill, and the tray (GPU modes, fan max, manual,
  auto, Exit while holding a fan mode).

## [0.2.0] - 2026-11-30

### Changed

- Manual fan speeds (`victus fan set`, tray "Fan: Manual") verified on
  hardware: each fan settles on its target within ~5-10 s, independently.

### Fixed

- Release: the `.sha256` file is written with an LF line ending, so
  `sha256sum -c` works on Linux and macOS.

### Documentation

- Results of the CLI fan restore tests (Ctrl+C, window close).

## [0.1.0] - 2026-11-30

First release.

- `victus` CLI: `status`, `gpu`, `fan auto|max|set|timeout-test`,
  `--dry-run`, `--for`, fan restore on exit, Ctrl+C and window close.
- `victus-tray` notification-area app with start at login (no UAC prompt).
- CI (rustfmt, clippy, tests, release build) and a release workflow.
- MUX (Graphics Switcher) research notes, README in English and Turkish.

[0.4.0]: https://github.com/cumalibilgic/victus-ctl/compare/v0.3.0...main
[0.3.0]: https://github.com/cumalibilgic/victus-ctl/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/cumalibilgic/victus-ctl/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/cumalibilgic/victus-ctl/releases/tag/v0.1.0
