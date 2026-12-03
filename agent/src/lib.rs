//! Parental screen-time control: platform-independent core plus platform layers.
//!
//! `core` holds every decision and protocol rule and is unit-tested on Linux.
//! `platform` adapts it to Windows (service, lock wall, DPAPI, enforcement) or to
//! the `sim` stand-in used by the Docker end-to-end tests.

pub mod brand;
pub mod core;
pub mod platform;
