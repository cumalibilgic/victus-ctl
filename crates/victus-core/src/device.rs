//! Typed commands on top of a [`Transport`].
//!
//! Write commands only use shapes verified on board 8C99 / BIOS F.15.

use crate::protocol::{ct, Error, OutSize, Request, Transport};

/// Request builders. Each matches a shape verified on board 8C99 / BIOS F.15.
pub mod req {
    use super::*;

    /// 0x10, Int4, Size 4, `{0,0,0,0}`.
    pub fn fan_count() -> Request {
        Request::new(ct::FAN_COUNT, 4, vec![0; 4], OutSize::B4).expect("valid shape")
    }

    /// 0x2D, Int128, Size 0, 128-byte array.
    pub fn fan_speeds() -> Request {
        Request::new(ct::FAN_SPEED_GET, 0, vec![0; 128], OutSize::B128).expect("valid shape")
    }

    /// 0x21, Int4, Size 4, `{0,0,0,0}`.
    pub fn gpu_modes() -> Request {
        Request::new(ct::GPU_MODES_GET, 4, vec![0; 4], OutSize::B4).expect("valid shape")
    }

    /// 0x28, Int128, Size 4, `{0,0,0,0}`.
    pub fn system_design_data() -> Request {
        Request::new(ct::SYSTEM_DESIGN_DATA, 4, vec![0; 4], OutSize::B128).expect("valid shape")
    }

    /// 0x27, Int4, Size 4, `{1,0,0,0}` / `{0,0,0,0}`. Must follow [`fan_count`].
    pub fn fan_max_set(on: bool) -> Request {
        Request::new(ct::FAN_MAX_SET, 4, vec![on as u8, 0, 0, 0], OutSize::B4).expect("valid shape")
    }

    /// 0x2E, Int0, Size 2, `{cpu, gpu}` in 100 RPM units. Use through
    /// [`Victus::set_fan_speed_units`], which refuses zero.
    pub fn fan_speed_set(cpu: u8, gpu: u8) -> Request {
        Request::new(ct::FAN_SPEED_SET, 2, vec![cpu, gpu], OutSize::B0).expect("valid shape")
    }

    /// 0x22, Int0, Size 4, `{ctgp, ppab, dstate, throttle}`.
    pub fn gpu_modes_set(m: GpuModes) -> Request {
        Request::new(ct::GPU_MODES_SET, 4, m.to_bytes().to_vec(), OutSize::B0).expect("valid shape")
    }
}

/// Highest manual fan target accepted. Fan max measured ~5800-6000 RPM.
pub const FAN_RPM_LIMIT: u32 = 6000;

/// Lowest manual fan target accepted. The firmware idles at ~1600 RPM; a
/// lower target (or 0 for one fan only) could stop a fan under load.
pub const FAN_RPM_MIN: u32 = 1500;

/// Target that [`Victus::fan_auto`] leaves the fans at until the firmware
/// takes over again (~2 min). Between the idle auto speed (~2200-2600 RPM)
/// and max, so the fans never stop and are not left at full noise.
pub const FAN_RELEASE_RPM: u32 = 3000;

/// How long the firmware keeps a fan max or manual setting after the last
/// write before it returns to its own automatic control. Measured 120-125 s.
pub const FIRMWARE_FAN_TIMEOUT_S: u64 = 125;

/// Checks a manual target pair: both within [`FAN_RPM_MIN`]..=[`FAN_RPM_LIMIT`].
pub fn check_manual_rpm(cpu_rpm: u32, gpu_rpm: u32) -> Result<(), Error> {
    for (fan, rpm) in [("CPU", cpu_rpm), ("GPU", gpu_rpm)] {
        if !(FAN_RPM_MIN..=FAN_RPM_LIMIT).contains(&rpm) {
            return Err(Error::InvalidRequest(format!(
                "{fan} fan speed {rpm} RPM is outside {FAN_RPM_MIN}-{FAN_RPM_LIMIT} RPM"
            )));
        }
    }
    Ok(())
}

/// Converts RPM to the firmware's 100 RPM unit (rounded to nearest).
pub fn rpm_to_units(rpm: u32) -> Result<u8, Error> {
    if rpm > FAN_RPM_LIMIT {
        return Err(Error::InvalidRequest(format!(
            "fan speed {rpm} RPM is above the limit of {FAN_RPM_LIMIT} RPM"
        )));
    }
    Ok(((rpm + 50) / 100) as u8)
}

/// Current fan speeds as reported by 0x2D.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanSpeeds {
    /// Raw bytes `Data[0..2]`, unit 100 RPM.
    pub raw: [u8; 2],
}

impl FanSpeeds {
    /// Fan 1 (CPU side) in RPM.
    pub fn cpu_rpm(&self) -> u32 {
        self.raw[0] as u32 * 100
    }
    /// Fan 2 (GPU side) in RPM.
    pub fn gpu_rpm(&self) -> u32 {
        self.raw[1] as u32 * 100
    }
}

/// GPU power settings as reported by 0x21.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuModes {
    /// Configurable TGP enabled.
    pub ctgp: u8,
    /// PPAB (Dynamic Boost) enabled.
    pub ppab: u8,
    /// GPU D-state.
    pub dstate: u8,
    /// GPU slowdown/throttle temperature in °C. Written back unchanged.
    pub throttle_c: u8,
}

/// Named combinations of `(ctgp, ppab, dstate)` observed on this board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuPreset {
    /// Power-on state (0,0,1).
    Base,
    /// OMEN Gaming Hub "Balanced" (0,1,1).
    Balanced,
    /// OMEN Gaming Hub "Performance" (1,1,1).
    Performance,
}

impl GpuPreset {
    pub const ALL: [GpuPreset; 3] = [GpuPreset::Base, GpuPreset::Balanced, GpuPreset::Performance];

    /// Short machine-readable name, as accepted by `victus gpu <id>`.
    pub fn id(self) -> &'static str {
        match self {
            GpuPreset::Base => "base",
            GpuPreset::Balanced => "balanced",
            GpuPreset::Performance => "performance",
        }
    }

    /// Parses [`GpuPreset::id`].
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.id().eq_ignore_ascii_case(s))
    }

    pub fn name(self) -> &'static str {
        match self {
            GpuPreset::Base => "base (power-on default)",
            GpuPreset::Balanced => "balanced",
            GpuPreset::Performance => "performance",
        }
    }

    /// `(ctgp, ppab, dstate)`.
    pub fn values(self) -> (u8, u8, u8) {
        match self {
            GpuPreset::Base => (0, 0, 1),
            GpuPreset::Balanced => (0, 1, 1),
            GpuPreset::Performance => (1, 1, 1),
        }
    }
}

impl GpuModes {
    pub fn from_bytes(b: [u8; 4]) -> Self {
        Self {
            ctgp: b[0],
            ppab: b[1],
            dstate: b[2],
            throttle_c: b[3],
        }
    }

    pub fn to_bytes(self) -> [u8; 4] {
        [self.ctgp, self.ppab, self.dstate, self.throttle_c]
    }

    pub fn preset(&self) -> Option<GpuPreset> {
        match (self.ctgp, self.ppab, self.dstate) {
            (0, 0, 1) => Some(GpuPreset::Base),
            (0, 1, 1) => Some(GpuPreset::Balanced),
            (1, 1, 1) => Some(GpuPreset::Performance),
            _ => None,
        }
    }
}

/// Typed access to the BIOS.
pub struct Victus<T: Transport> {
    transport: T,
}

impl<T: Transport> Victus<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Executes a request and returns `Data`, mapping a non-zero rc to an error.
    pub fn query(&self, req: &Request) -> Result<Vec<u8>, Error> {
        let resp = self.transport.call(req)?;
        if resp.rc != 0 {
            return Err(Error::Bios {
                command_type: req.command_type(),
                rc: resp.rc,
            });
        }
        Ok(resp.data)
    }

    fn query_at_least(&self, req: &Request, n: usize) -> Result<Vec<u8>, Error> {
        let data = self.query(req)?;
        if data.len() < n {
            return Err(Error::ShortResponse {
                command_type: req.command_type(),
                expected: n,
                got: data.len(),
            });
        }
        Ok(data)
    }

    /// 0x10. Note: this also restarts the firmware's fan timeout, so it is
    /// not a side-effect-free read (see [`ct::FAN_COUNT`]).
    pub fn fan_count(&self) -> Result<u8, Error> {
        Ok(self.query_at_least(&req::fan_count(), 1)?[0])
    }

    pub fn fan_speeds(&self) -> Result<FanSpeeds, Error> {
        let d = self.query_at_least(&req::fan_speeds(), 2)?;
        Ok(FanSpeeds { raw: [d[0], d[1]] })
    }

    pub fn gpu_modes(&self) -> Result<GpuModes, Error> {
        let d = self.query_at_least(&req::gpu_modes(), 4)?;
        Ok(GpuModes::from_bytes([d[0], d[1], d[2], d[3]]))
    }

    /// Raw 0x28 data with trailing zero bytes removed.
    pub fn system_design_data(&self) -> Result<Vec<u8>, Error> {
        let mut d = self.query(&req::system_design_data())?;
        while d.last() == Some(&0) {
            d.pop();
        }
        Ok(d)
    }

    /// Sends 0x10. Required right before 0x27 (and profile writes): without
    /// it 0x27 returns rc=0 but has no effect.
    pub fn fan_trigger(&self) -> Result<(), Error> {
        self.query(&req::fan_count()).map(|_| ())
    }

    /// Trigger + 0x27. 0x26 cannot confirm this; callers keep their own state.
    pub fn set_fan_max(&self, on: bool) -> Result<(), Error> {
        self.fan_trigger()?;
        self.query(&req::fan_max_set(on)).map(|_| ())
    }

    /// Raw 0x2E in 100 RPM units. Zero is refused for either fan: `{0,0}`
    /// stops both fans on 8C99 / F.15 (see [`Victus::fan_auto`]).
    pub fn set_fan_speed_units(&self, cpu: u8, gpu: u8) -> Result<(), Error> {
        if cpu == 0 || gpu == 0 {
            return Err(Error::InvalidRequest(
                "a fan speed of 0 is never sent (it stops the fan); use fan_auto".into(),
            ));
        }
        self.query(&req::fan_speed_set(cpu, gpu)).map(|_| ())
    }

    /// Fan max off, then a manual target. Verified on 8C99 / F.15: each fan
    /// settles on its target within ~5-10 s and the two are independent.
    pub fn set_fan_manual(&self, cpu_rpm: u32, gpu_rpm: u32) -> Result<(), Error> {
        check_manual_rpm(cpu_rpm, gpu_rpm)?;
        let (cpu, gpu) = (rpm_to_units(cpu_rpm)?, rpm_to_units(gpu_rpm)?);
        self.set_fan_max(false)?;
        self.set_fan_speed_units(cpu, gpu)
    }

    /// Hands the fans back to the firmware without ever stopping them.
    ///
    /// Sends trigger + 0x27 `{0}`, then 0x2E at [`FAN_RELEASE_RPM`] for both
    /// fans, and nothing more. The firmware returns to its own automatic
    /// control [`FIRMWARE_FAN_TIMEOUT_S`] after that last write (measured on
    /// 8C99 / F.15: idle ~2200-2600 RPM afterwards, rising under load).
    ///
    /// Not used, measured on 8C99 / F.15:
    /// - 0x2E `{0,0}` (what the Linux driver sends for "auto"): both fans went
    ///   to 0 RPM within 10 s and stayed there at idle for over 3 minutes,
    ///   with or without HP's service running.
    /// - 0x27 `{0}` alone: fan max stays on.
    ///
    /// Both writes are attempted even if the first fails; the first error is returned.
    pub fn fan_auto(&self) -> Result<(), Error> {
        let units = rpm_to_units(FAN_RELEASE_RPM)?;
        let a = self.set_fan_max(false);
        let b = self.set_fan_speed_units(units, units);
        a.and(b)
    }

    /// Reads 0x21, then writes 0x22 with the preset values and the throttle
    /// byte copied unchanged. Returns what was written.
    pub fn set_gpu_preset(&self, preset: GpuPreset) -> Result<GpuModes, Error> {
        let current = self.gpu_modes()?;
        let (ctgp, ppab, dstate) = preset.values();
        let new = GpuModes {
            ctgp,
            ppab,
            dstate,
            throttle_c: current.throttle_c,
        };
        self.query(&req::gpu_modes_set(new))?;
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockTransport;
    use crate::protocol::{CMD_GM, SIGN};

    #[test]
    fn read_requests_have_verified_shapes() {
        let r = req::fan_count();
        assert_eq!(
            (r.command(), r.command_type(), r.size(), r.data(), r.out()),
            (CMD_GM, 0x10, 4, &[0u8; 4][..], OutSize::B4)
        );
        assert_eq!(r.sign(), SIGN);

        let r = req::fan_speeds();
        assert_eq!(
            (r.command_type(), r.size(), r.data().len(), r.out()),
            (0x2D, 0, 128, OutSize::B128)
        );

        let r = req::gpu_modes();
        assert_eq!(
            (r.command_type(), r.size(), r.data(), r.out()),
            (0x21, 4, &[0u8; 4][..], OutSize::B4)
        );

        let r = req::system_design_data();
        assert_eq!((r.command_type(), r.out()), (0x28, OutSize::B128));
    }

    #[test]
    fn fan_count_reads_first_byte() {
        let m = MockTransport::new().respond(0x10, 0, &[2, 0, 0, 0]);
        assert_eq!(Victus::new(&m).fan_count().unwrap(), 2);
    }

    #[test]
    fn fan_speeds_are_in_100_rpm_units() {
        // 25 -> 2500 RPM was matched against OMEN Gaming Hub.
        let m = MockTransport::new().respond(0x2D, 0, &[25, 31]);
        let s = Victus::new(&m).fan_speeds().unwrap();
        assert_eq!((s.cpu_rpm(), s.gpu_rpm()), (2500, 3100));
    }

    #[test]
    fn gpu_modes_byte_order() {
        let m = MockTransport::new().respond(0x21, 0, &[1, 1, 1, 87]);
        let g = Victus::new(&m).gpu_modes().unwrap();
        assert_eq!(
            g,
            GpuModes {
                ctgp: 1,
                ppab: 1,
                dstate: 1,
                throttle_c: 87
            }
        );
        assert_eq!(g.preset(), Some(GpuPreset::Performance));
        assert_eq!(g.to_bytes(), [1, 1, 1, 87]);
    }

    #[test]
    fn gpu_presets_match_observed_values() {
        assert_eq!(
            GpuModes::from_bytes([0, 1, 1, 87]).preset(),
            Some(GpuPreset::Balanced)
        );
        assert_eq!(
            GpuModes::from_bytes([0, 0, 1, 87]).preset(),
            Some(GpuPreset::Base)
        );
        assert_eq!(GpuModes::from_bytes([1, 0, 0, 87]).preset(), None);
    }

    #[test]
    fn nonzero_rc_is_an_error() {
        let m = MockTransport::new().respond(0x21, 2, &[]);
        let e = Victus::new(&m).gpu_modes().unwrap_err();
        assert_eq!(
            e,
            Error::Bios {
                command_type: 0x21,
                rc: 2
            }
        );
    }

    #[test]
    fn short_response_is_an_error() {
        let m = MockTransport::new().respond_exact(0x21, 0, &[0, 1]);
        let e = Victus::new(&m).gpu_modes().unwrap_err();
        assert!(matches!(
            e,
            Error::ShortResponse {
                expected: 4,
                got: 2,
                ..
            }
        ));
    }

    #[test]
    fn design_data_trims_trailing_zeros() {
        let data = [0xE6, 0x00, 0x32, 0x01, 0x01, 0xC8, 0x01, 0x06, 0x23];
        let m = MockTransport::new().respond(0x28, 0, &data);
        assert_eq!(Victus::new(&m).system_design_data().unwrap(), data);
    }

    fn writes_ok(m: MockTransport) -> MockTransport {
        m.respond(0x10, 0, &[2])
            .respond(0x27, 0, &[])
            .respond(0x2E, 0, &[])
            .respond(0x22, 0, &[])
    }

    fn sent(m: &MockTransport) -> Vec<(u32, u32, Vec<u8>, OutSize)> {
        m.requests()
            .iter()
            .map(|r| (r.command_type(), r.size(), r.data().to_vec(), r.out()))
            .collect()
    }

    #[test]
    fn fan_max_is_preceded_by_trigger() {
        let m = writes_ok(MockTransport::new());
        Victus::new(&m).set_fan_max(true).unwrap();
        assert_eq!(
            sent(&m),
            [
                (0x10, 4, vec![0; 4], OutSize::B4),
                (0x27, 4, vec![1, 0, 0, 0], OutSize::B4)
            ]
        );
    }

    #[test]
    fn fan_auto_lands_at_release_speed_and_never_sends_zero() {
        let m = writes_ok(MockTransport::new());
        Victus::new(&m).fan_auto().unwrap();
        assert_eq!(
            sent(&m),
            [
                (0x10, 4, vec![0; 4], OutSize::B4),
                (0x27, 4, vec![0, 0, 0, 0], OutSize::B4),
                (0x2E, 2, vec![30, 30], OutSize::B0),
            ]
        );
    }

    #[test]
    fn zero_fan_speed_is_never_sent() {
        let m = writes_ok(MockTransport::new());
        let v = Victus::new(&m);
        assert!(v.set_fan_speed_units(0, 0).is_err());
        assert!(v.set_fan_speed_units(30, 0).is_err());
        assert!(m.requests().is_empty());
    }

    #[test]
    fn fan_auto_still_sends_speed_reset_if_max_off_fails() {
        let m = MockTransport::new()
            .respond(0x10, 0, &[2])
            .respond(0x27, 5, &[])
            .respond(0x2E, 0, &[]);
        let e = Victus::new(&m).fan_auto().unwrap_err();
        assert_eq!(
            e,
            Error::Bios {
                command_type: 0x27,
                rc: 5
            }
        );
        assert_eq!(m.requests().last().unwrap().command_type(), 0x2E);
    }

    #[test]
    fn manual_fan_converts_rpm_and_turns_max_off_first() {
        let m = writes_ok(MockTransport::new());
        Victus::new(&m).set_fan_manual(3040, 4560).unwrap();
        let s = sent(&m);
        assert_eq!(s[1], (0x27, 4, vec![0, 0, 0, 0], OutSize::B4));
        assert_eq!(s[2], (0x2E, 2, vec![30, 46], OutSize::B0));
    }

    #[test]
    fn manual_fan_rejects_out_of_range_before_sending() {
        let m = writes_ok(MockTransport::new());
        assert!(Victus::new(&m).set_fan_manual(6100, 2000).is_err());
        assert!(m.requests().is_empty());
    }

    #[test]
    fn manual_fan_rejects_targets_below_minimum() {
        let m = writes_ok(MockTransport::new());
        let v = Victus::new(&m);
        assert!(v.set_fan_manual(0, 3000).is_err(), "one fan stopped");
        assert!(v.set_fan_manual(3000, FAN_RPM_MIN - 1).is_err());
        assert!(m.requests().is_empty());
        v.set_fan_manual(FAN_RPM_MIN, FAN_RPM_LIMIT).unwrap();
    }

    #[test]
    fn gpu_preset_ids_round_trip() {
        for p in GpuPreset::ALL {
            assert_eq!(GpuPreset::from_id(p.id()), Some(p));
        }
        assert_eq!(
            GpuPreset::from_id("Performance"),
            Some(GpuPreset::Performance)
        );
        assert_eq!(GpuPreset::from_id("turbo"), None);
    }

    #[test]
    fn rpm_rounding() {
        assert_eq!(rpm_to_units(0).unwrap(), 0);
        assert_eq!(rpm_to_units(2549).unwrap(), 25);
        assert_eq!(rpm_to_units(2550).unwrap(), 26);
        assert_eq!(rpm_to_units(FAN_RPM_LIMIT).unwrap(), 60);
    }

    #[test]
    fn gpu_preset_keeps_throttle_byte() {
        let m = writes_ok(MockTransport::new()).respond(0x21, 0, &[0, 0, 1, 85]);
        let written = Victus::new(&m)
            .set_gpu_preset(GpuPreset::Performance)
            .unwrap();
        assert_eq!(written.to_bytes(), [1, 1, 1, 85]);
        assert_eq!(
            sent(&m),
            [
                (0x21, 4, vec![0; 4], OutSize::B4),
                (0x22, 4, vec![1, 1, 1, 85], OutSize::B0)
            ]
        );
    }

    #[test]
    fn requests_are_sent_in_order() {
        let m = MockTransport::new()
            .respond(0x10, 0, &[2])
            .respond(0x2D, 0, &[20, 22]);
        let v = Victus::new(&m);
        v.fan_count().unwrap();
        v.fan_speeds().unwrap();
        let types: Vec<u32> = m.requests().iter().map(|r| r.command_type()).collect();
        assert_eq!(types, [0x10, 0x2D]);
    }
}
