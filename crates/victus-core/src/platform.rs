//! Which machine are we running on?
//!
//! The command layouts in this crate were verified on one board and BIOS
//! only. Other HP laptops expose the same `hpqBIntM` interface but may give
//! the same command types a different meaning, so callers check the board
//! before sending writes.
//!
//! The values come from `HKLM\HARDWARE\DESCRIPTION\System\BIOS`, which
//! Windows fills from SMBIOS at boot. Reading it needs no elevation and no
//! WMI connection.

use std::fmt;

/// The only board the write commands were verified on.
pub const SUPPORTED_BOARD: &str = "8C99";
/// The BIOS version they were verified with.
pub const TESTED_BIOS: &str = "F.15";

/// SMBIOS identity of the running machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Platform {
    /// `SystemProductName`, e.g. "Victus by HP Gaming Laptop 16-r1xxx".
    pub model: String,
    /// `BaseBoardProduct`, e.g. "8C99".
    pub board: String,
    /// `BIOSVersion`, e.g. "F.15".
    pub bios: String,
}

/// How far a [`Platform`] matches what was verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    /// Board and BIOS version both verified.
    Tested,
    /// Verified board, different BIOS version. Probably fine, not verified.
    UntestedBios,
    /// Different (or unknown) board: writes may do something else entirely.
    Unsupported,
}

impl Support {
    /// Short machine-readable name.
    pub fn id(self) -> &'static str {
        match self {
            Support::Tested => "tested",
            Support::UntestedBios => "untested-bios",
            Support::Unsupported => "unsupported",
        }
    }
}

impl Platform {
    pub fn support(&self) -> Support {
        if !self.board.trim().eq_ignore_ascii_case(SUPPORTED_BOARD) {
            Support::Unsupported
        } else if self.bios.trim().eq_ignore_ascii_case(TESTED_BIOS) {
            Support::Tested
        } else {
            Support::UntestedBios
        }
    }

    /// One-line warning for anything but [`Support::Tested`].
    pub fn warning(&self) -> Option<String> {
        match self.support() {
            Support::Tested => None,
            Support::UntestedBios => Some(format!(
                "BIOS {} has not been tested (only {TESTED_BIOS}); command layouts may differ",
                or_unknown(&self.bios)
            )),
            Support::Unsupported => Some(format!(
                "board {} is not supported (only {SUPPORTED_BOARD}); BIOS writes may do \
                 something else on this machine",
                or_unknown(&self.board)
            )),
        }
    }
}

fn or_unknown(s: &str) -> &str {
    if s.trim().is_empty() {
        "<unknown>"
    } else {
        s.trim()
    }
}

impl fmt::Display for Platform {
    /// e.g. `Victus by HP Gaming Laptop 16-r1xxx, board 8C99, BIOS F.15`
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}, board {}, BIOS {}",
            or_unknown(&self.model),
            or_unknown(&self.board),
            or_unknown(&self.bios)
        )
    }
}

/// Reads the SMBIOS identity from the registry. Missing values are empty.
#[cfg(windows)]
pub fn detect() -> Platform {
    Platform {
        model: reg::bios_value("SystemProductName").unwrap_or_default(),
        board: reg::bios_value("BaseBoardProduct").unwrap_or_default(),
        bios: reg::bios_value("BIOSVersion").unwrap_or_default(),
    }
}

#[cfg(windows)]
mod reg {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    /// A `REG_SZ` value under `HKLM\HARDWARE\DESCRIPTION\System\BIOS`.
    pub fn bios_value(name: &str) -> Option<String> {
        let key = w!(r"HARDWARE\DESCRIPTION\System\BIOS");
        let name = HSTRING::from(name);
        let mut buf = [0u16; 256];
        let mut len = std::mem::size_of_val(&buf) as u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key,
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        if rc.is_err() {
            return None;
        }
        let chars = (len as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..chars]);
        Some(s.trim_end_matches('\0').trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(board: &str, bios: &str) -> Platform {
        Platform {
            model: "Victus by HP Gaming Laptop 16-r1xxx".into(),
            board: board.into(),
            bios: bios.into(),
        }
    }

    #[test]
    fn verified_board_and_bios_are_tested() {
        assert_eq!(p("8C99", "F.15").support(), Support::Tested);
        assert_eq!(p(" 8c99 ", "f.15").support(), Support::Tested);
        assert!(p("8C99", "F.15").warning().is_none());
    }

    #[test]
    fn other_bios_is_untested_but_allowed() {
        let x = p("8C99", "F.16");
        assert_eq!(x.support(), Support::UntestedBios);
        assert!(x.warning().unwrap().contains("F.16"));
    }

    #[test]
    fn other_or_unknown_board_is_unsupported() {
        assert_eq!(p("8A14", "F.15").support(), Support::Unsupported);
        let unknown = p("", "");
        assert_eq!(unknown.support(), Support::Unsupported);
        assert!(unknown.warning().unwrap().contains("<unknown>"));
    }

    #[cfg(windows)]
    #[test]
    fn detect_reads_the_registry_without_elevation() {
        // CI runners are VMs with their own (or no) SMBIOS data; only check
        // that the read does not fail and the result can be classified.
        let p = detect();
        println!("detected: {p} -> {}", p.support().id());
    }

    #[test]
    fn display_lists_all_fields() {
        assert_eq!(
            p("8C99", "F.15").to_string(),
            "Victus by HP Gaming Laptop 16-r1xxx, board 8C99, BIOS F.15"
        );
    }
}
