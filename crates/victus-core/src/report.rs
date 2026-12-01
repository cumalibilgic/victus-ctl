//! A snapshot of everything `victus status` reads, with a JSON rendering for
//! scripts (`victus status --json`). Read-only: building one sends no writes.

use crate::device::{FanSpeeds, GpuModes, Victus};
use crate::platform::Platform;
use crate::protocol::{Error, Transport};

/// Results of the status reads. Each read fails independently.
#[derive(Debug, Clone)]
pub struct Status {
    pub platform: Platform,
    pub fan_count: Result<u8, Error>,
    pub fan_speeds: Result<FanSpeeds, Error>,
    pub gpu_modes: Result<GpuModes, Error>,
    pub design_data: Result<Vec<u8>, Error>,
}

impl Status {
    /// Performs every status read (0x10, 0x2D, 0x21, 0x28).
    pub fn read<T: Transport>(dev: &Victus<T>, platform: Platform) -> Self {
        Self {
            platform,
            fan_count: dev.fan_count(),
            fan_speeds: dev.fan_speeds(),
            gpu_modes: dev.gpu_modes(),
            design_data: dev.system_design_data(),
        }
    }

    /// True if every read succeeded.
    pub fn is_ok(&self) -> bool {
        self.errors().is_empty()
    }

    /// `(what, error)` for each failed read.
    pub fn errors(&self) -> Vec<(&'static str, &Error)> {
        [
            ("fan count", self.fan_count.as_ref().err()),
            ("fan speed", self.fan_speeds.as_ref().err()),
            ("GPU modes", self.gpu_modes.as_ref().err()),
            ("design data", self.design_data.as_ref().err()),
        ]
        .into_iter()
        .filter_map(|(what, e)| e.map(|e| (what, e)))
        .collect()
    }

    /// One JSON object on a single line. Failed reads are `null` and listed
    /// under `errors`.
    pub fn to_json(&self) -> String {
        let p = &self.platform;
        let platform = format!(
            r#"{{"model":{},"board":{},"bios":{},"support":{}}}"#,
            json_str(&p.model),
            json_str(&p.board),
            json_str(&p.bios),
            json_str(p.support().id())
        );
        let fan_count = self
            .fan_count
            .as_ref()
            .map_or("null".into(), |n| n.to_string());
        let fan_rpm = self.fan_speeds.as_ref().map_or("null".into(), |s| {
            format!(r#"{{"cpu":{},"gpu":{}}}"#, s.cpu_rpm(), s.gpu_rpm())
        });
        let gpu = self.gpu_modes.as_ref().map_or("null".into(), |g| {
            format!(
                r#"{{"ctgp":{},"ppab":{},"dstate":{},"throttle_c":{},"preset":{}}}"#,
                g.ctgp,
                g.ppab,
                g.dstate,
                g.throttle_c,
                g.preset().map_or("null".into(), |p| json_str(p.id()))
            )
        });
        let design = self
            .design_data
            .as_ref()
            .map_or("null".into(), |d| json_str(&hex(d)));
        let errors: Vec<String> = self
            .errors()
            .iter()
            .map(|(what, e)| json_str(&format!("{what}: {e}")))
            .collect();
        format!(
            r#"{{"version":{},"platform":{platform},"fan_count":{fan_count},"fan_rpm":{fan_rpm},"gpu":{gpu},"design_data":{design},"errors":[{}]}}"#,
            json_str(env!("CARGO_PKG_VERSION")),
            errors.join(",")
        )
    }
}

/// Bytes as space-separated upper-case hex, e.g. `E6 00 32`.
pub fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A JSON string literal, quoted and escaped.
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockTransport;

    fn platform() -> Platform {
        Platform {
            model: "Victus by HP Gaming Laptop 16-r1xxx".into(),
            board: "8C99".into(),
            bios: "F.15".into(),
        }
    }

    #[test]
    fn status_json_has_every_field() {
        let m = MockTransport::new()
            .respond(0x10, 0, &[2])
            .respond(0x2D, 0, &[25, 31])
            .respond(0x21, 0, &[0, 1, 1, 87])
            .respond(0x28, 0, &[0xE6, 0x00, 0x32]);
        let s = Status::read(&Victus::new(&m), platform());
        assert!(s.is_ok());
        assert!(m.requests().iter().all(|r| !r.is_write()));
        assert_eq!(
            s.to_json(),
            format!(
                concat!(
                    r#"{{"version":"{}","#,
                    r#""platform":{{"model":"Victus by HP Gaming Laptop 16-r1xxx","board":"8C99","bios":"F.15","support":"tested"}},"#,
                    r#""fan_count":2,"fan_rpm":{{"cpu":2500,"gpu":3100}},"#,
                    r#""gpu":{{"ctgp":0,"ppab":1,"dstate":1,"throttle_c":87,"preset":"balanced"}},"#,
                    r#""design_data":"E6 00 32","errors":[]}}"#
                ),
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn failed_reads_are_null_and_listed() {
        let m = MockTransport::new()
            .respond(0x10, 0, &[2])
            .respond(0x2D, 0, &[25, 31])
            .respond(0x21, 5, &[]);
        let s = Status::read(&Victus::new(&m), Platform::default());
        assert!(!s.is_ok());
        let j = s.to_json();
        assert!(j.contains(r#""gpu":null"#), "{j}");
        assert!(j.contains(r#""design_data":null"#), "{j}");
        assert!(j.contains(r#""support":"unsupported""#), "{j}");
        assert!(j.contains("GPU modes: BIOS returned rc=5"), "{j}");
        assert_eq!(s.errors().len(), 2);
    }

    #[test]
    fn unknown_gpu_combination_has_null_preset() {
        let m = MockTransport::new().respond(0x21, 0, &[1, 0, 0, 87]);
        let j = Status::read(&Victus::new(&m), platform()).to_json();
        assert!(j.contains(r#""preset":null"#), "{j}");
    }

    #[test]
    fn json_strings_are_escaped() {
        assert_eq!(json_str(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(json_str("x\ny\u{1}"), r#""x\ny\u0001""#);
        assert_eq!(json_str(r"ACPI\PNP0C14\0_0"), r#""ACPI\\PNP0C14\\0_0""#);
    }
}
