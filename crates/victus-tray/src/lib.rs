//! victus-tray internals. The binary (`main.rs`) holds the window code; the
//! state logic lives here so it can be unit-tested without elevation.

#![cfg(windows)]

pub mod app;
pub mod autostart;
pub mod icon;
pub mod log;
