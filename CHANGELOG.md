# Changelog

All notable changes to this project. Versions follow
[Semantic Versioning](https://semver.org/); before 1.0, a minor version may
change behaviour.

## [0.3.0] - unreleased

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

- Manual fan targets must be 1500-6000 RPM for each fan. A single `0` (one
  fan stopped) or a value below the ~1600 RPM idle speed is refused before
  anything is sent. `victus fan set 0 0` still means auto.
- `victus gpu` accepts mode names in any case (`Performance`).
- CI builds with `--locked`.

### Fixed

- README (Turkish): the usage block was missing `gpu base` and `--for`.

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

[0.3.0]: https://github.com/cumalibilgic/victus-ctl/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/cumalibilgic/victus-ctl/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/cumalibilgic/victus-ctl/releases/tag/v0.1.0
