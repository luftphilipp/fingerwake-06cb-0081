//! fp0081d: fingerprint service for the Synaptics 06cb:0081.
//!
//! Read the modules in this order: `command`, `reply`, `usb`, `sensor`, `frame`, `image`, `matcher`,
//! then `crypto`, `pairing`, `secure` for the encrypted connection, and `capture`, which uses it.
//! Last: `templates`, `fprintd` and `service`, which puts everything together.
//! `opencv` is the only one with `unsafe` code.

pub mod capture;
pub mod command;
mod crypto;
pub mod error;
pub mod fprintd;
pub mod frame;
pub mod image;
pub mod matcher;
mod opencv;
pub mod pairing;
pub mod reply;
pub mod secure;
pub mod sensor;
pub mod service;
pub mod synthetic;
pub mod templates;
pub mod usb;
