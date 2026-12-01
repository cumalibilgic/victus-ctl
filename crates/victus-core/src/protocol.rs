//! Wire-level request/response model for the `hpqBIntM` BIOS methods.

use std::fmt;

/// `hpqBDataIn.Sign`: the ASCII bytes "SECU".
pub const SIGN: [u8; 4] = *b"SECU";

/// `hpqBDataIn.Command` for every gaming ("GM") query.
pub const CMD_GM: u32 = 0x20008;

/// Known `CommandType` values (with `Command` = [`CMD_GM`]).
pub mod ct {
    /// Fan count. Also the "trigger" that must precede fan-max/profile writes.
    /// It changes state: on 8C99 / F.15 it restarts the firmware's ~120 s
    /// fan timeout (measured), so it counts as a write, not a read.
    pub const FAN_COUNT: u32 = 0x10;
    /// GPU modes read: `[ctgp, ppab, dstate, throttle °C]`.
    pub const GPU_MODES_GET: u32 = 0x21;
    /// System design data (meaning unknown; logged only).
    pub const SYSTEM_DESIGN_DATA: u32 = 0x28;
    /// Fan speed read: `Data[0]`, `Data[1]` in units of 100 RPM.
    pub const FAN_SPEED_GET: u32 = 0x2D;
    /// Fan max state read. UNRELIABLE on this firmware (reads 0 while on).
    pub const FAN_MAX_GET: u32 = 0x26;

    /// GPU modes write: `{ctgp, ppab, dstate, throttle}`. Verified.
    pub const GPU_MODES_SET: u32 = 0x22;
    /// Fan max write: `{1,0,0,0}` on, `{0,0,0,0}` off. Needs the 0x10 trigger. Verified.
    pub const FAN_MAX_SET: u32 = 0x27;
    /// Fan speed write: `{cpu, gpu}` in 100 RPM. Verified. Never send `{0,0}`:
    /// on 8C99 / F.15 it stops both fans for minutes (see `Victus::fan_auto`).
    pub const FAN_SPEED_SET: u32 = 0x2E;

    /// Command types that only read state. Everything else is treated as a
    /// write (blocked by dry-run), including unknown types and [`FAN_COUNT`].
    /// Measured on 8C99 / F.15: 0x21, 0x28 and 0x2D do not affect the
    /// firmware's fan timeout.
    pub const READS: [u32; 4] = [
        GPU_MODES_GET,
        FAN_MAX_GET,
        SYSTEM_DESIGN_DATA,
        FAN_SPEED_GET,
    ];

    pub fn is_read(command_type: u32) -> bool {
        READS.contains(&command_type)
    }
}

/// Output buffer size, which selects the `hpqBIOSInt*` method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutSize {
    B0,
    B4,
    B128,
    B1024,
    B4096,
}

impl OutSize {
    pub fn method_name(self) -> &'static str {
        match self {
            OutSize::B0 => "hpqBIOSInt0",
            OutSize::B4 => "hpqBIOSInt4",
            OutSize::B128 => "hpqBIOSInt128",
            OutSize::B1024 => "hpqBIOSInt1024",
            OutSize::B4096 => "hpqBIOSInt4096",
        }
    }

    pub fn bytes(self) -> usize {
        match self {
            OutSize::B0 => 0,
            OutSize::B4 => 4,
            OutSize::B128 => 128,
            OutSize::B1024 => 1024,
            OutSize::B4096 => 4096,
        }
    }
}

/// One BIOS call: the contents of `hpqBDataIn` plus the method to call.
///
/// Invariant (enforced by [`Request::new`]): `size == 0 || size == data.len()`.
/// The firmware rejects anything else with WMI error 0x80041008
/// ("Invalid parameter"), e.g. `Size = 1` with a 4-byte array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    command: u32,
    command_type: u32,
    size: u32,
    data: Vec<u8>,
    out: OutSize,
}

impl Request {
    pub fn new(command_type: u32, size: u32, data: Vec<u8>, out: OutSize) -> Result<Self, Error> {
        Self::with_command(CMD_GM, command_type, size, data, out)
    }

    pub fn with_command(
        command: u32,
        command_type: u32,
        size: u32,
        data: Vec<u8>,
        out: OutSize,
    ) -> Result<Self, Error> {
        if size != 0 && size as usize != data.len() {
            return Err(Error::InvalidRequest(format!(
                "Size ({size}) must be 0 or equal to the data length ({})",
                data.len()
            )));
        }
        Ok(Self {
            command,
            command_type,
            size,
            data,
            out,
        })
    }

    pub fn sign(&self) -> [u8; 4] {
        SIGN
    }
    pub fn command(&self) -> u32 {
        self.command
    }
    pub fn command_type(&self) -> u32 {
        self.command_type
    }
    pub fn size(&self) -> u32 {
        self.size
    }
    pub fn data(&self) -> &[u8] {
        &self.data
    }
    pub fn out(&self) -> OutSize {
        self.out
    }
    pub fn is_write(&self) -> bool {
        !ct::is_read(self.command_type)
    }
}

impl fmt::Display for Request {
    /// e.g. `hpqBIOSInt4 Command=0x20008 CommandType=0x27 Size=4 hpqBData=[01 00 00 00]`
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} Sign=\"SECU\" Command={:#x} CommandType=0x{:02X} Size={} hpqBData=",
            self.out.method_name(),
            self.command,
            self.command_type,
            self.size
        )?;
        if self.data.len() > 8 && self.data.iter().all(|&b| b == 0) {
            write!(f, "[{} x 00]", self.data.len())
        } else {
            let hex: Vec<String> = self.data.iter().map(|b| format!("{b:02X}")).collect();
            write!(f, "[{}]", hex.join(" "))
        }
    }
}

/// The relevant part of `hpqBDataOut`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// `rwReturnCode`; 0 means success.
    pub rc: u32,
    /// `Data` (empty for `hpqBIOSInt0`).
    pub data: Vec<u8>,
}

/// Something that can execute a [`Request`] against the BIOS.
pub trait Transport {
    fn call(&self, req: &Request) -> Result<Response, Error>;
}

impl<T: Transport + ?Sized> Transport for &T {
    fn call(&self, req: &Request) -> Result<Response, Error> {
        (**self).call(req)
    }
}

/// Human-readable meaning of a BIOS return code.
pub fn rc_name(rc: u32) -> &'static str {
    match rc {
        0x00 => "success",
        0x02 => "wrong signature",
        0x03 => "unknown command",
        0x04 => "unknown command type",
        0x05 => "invalid parameters",
        _ => "unknown return code",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The request violates a rule the firmware is known to enforce.
    InvalidRequest(String),
    /// The BIOS answered with a non-zero `rwReturnCode`.
    Bios { command_type: u32, rc: u32 },
    /// The BIOS answered with fewer bytes than the command needs.
    ShortResponse {
        command_type: u32,
        expected: usize,
        got: usize,
    },
    /// No `hpqBIntM` instance was found (usually: not running as administrator).
    NoInstance,
    /// COM/WMI failure.
    Transport {
        context: String,
        hresult: Option<i32>,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidRequest(m) => write!(f, "invalid request: {m}"),
            Error::Bios { command_type, rc } => write!(
                f,
                "BIOS returned rc={rc} ({}) for command type 0x{command_type:02X}",
                rc_name(*rc)
            ),
            Error::ShortResponse {
                command_type,
                expected,
                got,
            } => write!(
                f,
                "command type 0x{command_type:02X}: expected at least {expected} bytes, got {got}"
            ),
            Error::NoInstance => write!(
                f,
                "no hpqBIntM instance found in root\\wmi (run as administrator?)"
            ),
            Error::Transport {
                context,
                hresult: Some(hr),
            } => {
                write!(f, "{context} (HRESULT {:#010x})", *hr as u32)
            }
            Error::Transport {
                context,
                hresult: None,
            } => write!(f, "{context}"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_is_secu() {
        assert_eq!(SIGN, [0x53, 0x45, 0x43, 0x55]);
    }

    #[test]
    fn size_must_match_data_length() {
        // The exact combination that produced 0x80041008 on the device.
        let err = Request::new(ct::FAN_COUNT, 1, vec![0; 4], OutSize::B4).unwrap_err();
        assert!(matches!(err, Error::InvalidRequest(_)));
        assert!(Request::new(ct::FAN_COUNT, 5, vec![0; 4], OutSize::B4).is_err());
    }

    #[test]
    fn size_zero_is_allowed_with_any_data_length() {
        assert!(Request::new(ct::FAN_SPEED_GET, 0, vec![0; 128], OutSize::B128).is_ok());
        assert!(Request::new(ct::FAN_SPEED_GET, 0, vec![], OutSize::B128).is_ok());
    }

    #[test]
    fn size_equal_to_length_is_allowed() {
        let r = Request::new(ct::FAN_COUNT, 4, vec![0; 4], OutSize::B4).unwrap();
        assert_eq!(r.size(), 4);
        assert_eq!(r.command(), CMD_GM);
    }

    #[test]
    fn unknown_command_types_count_as_writes() {
        for t in [
            ct::FAN_COUNT,
            ct::FAN_MAX_SET,
            ct::FAN_SPEED_SET,
            ct::GPU_MODES_SET,
            0x1A,
            0x29,
            0x2F,
            0x99,
        ] {
            assert!(
                Request::new(t, 0, vec![], OutSize::B0).unwrap().is_write(),
                "{t:#x}"
            );
        }
        for t in ct::READS {
            assert!(
                !Request::new(t, 0, vec![], OutSize::B4).unwrap().is_write(),
                "{t:#x}"
            );
        }
    }

    #[test]
    fn display_shows_wire_fields() {
        let r = Request::new(ct::FAN_MAX_SET, 4, vec![1, 0, 0, 0], OutSize::B4).unwrap();
        assert_eq!(
            r.to_string(),
            "hpqBIOSInt4 Sign=\"SECU\" Command=0x20008 CommandType=0x27 Size=4 hpqBData=[01 00 00 00]"
        );
        let r = Request::new(ct::FAN_SPEED_GET, 0, vec![0; 128], OutSize::B128).unwrap();
        assert!(r.to_string().ends_with("hpqBData=[128 x 00]"));
    }

    #[test]
    fn method_names_follow_output_size() {
        assert_eq!(OutSize::B0.method_name(), "hpqBIOSInt0");
        assert_eq!(OutSize::B4.method_name(), "hpqBIOSInt4");
        assert_eq!(OutSize::B128.method_name(), "hpqBIOSInt128");
        assert_eq!(OutSize::B1024.method_name(), "hpqBIOSInt1024");
        assert_eq!(OutSize::B4096.method_name(), "hpqBIOSInt4096");
    }
}
