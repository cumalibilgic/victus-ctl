//! HP WMI BIOS interface (`root\wmi : hpqBIntM`) for the HP Victus 16-r1xxx
//! (board 8C99, BIOS F.15).
//!
//! Layers:
//! - [`protocol`]: request/response types, the [`Transport`] trait and the
//!   request-shape rules the firmware enforces.
//! - [`device`]: typed commands on top of any [`Transport`].
//! - [`mock`]: an in-memory transport for tests.
//! - `wmi` (Windows only): the real transport over COM/WMI.
//!
//! No driver, no direct EC access: everything goes through the BIOS WMI
//! interface that the firmware itself exposes.

pub mod device;
pub mod gate;
pub mod mock;
pub mod protocol;
#[cfg(windows)]
pub mod wmi;

pub use device::{FanSpeeds, GpuModes, GpuPreset, Victus};
pub use protocol::{Error, OutSize, Request, Response, Transport};
