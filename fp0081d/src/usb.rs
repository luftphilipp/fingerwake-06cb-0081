//! Talks to the sensor over USB: one command out, one answer back.

use std::thread::sleep;
use std::time::{Duration, Instant};

use rusb::{Context, Device, DeviceHandle, UsbContext};

use crate::error::{Error, Result};
use crate::secure::Packet;

const VENDOR: u16 = 0x06cb;
const PRODUCT: u16 = 0x0081;
const INTERFACE: u8 = 0;
const EP_OUT: u8 = 0x01;
const EP_IN: u8 = 0x81;
const TIMEOUT: Duration = Duration::from_secs(2);
const DRAIN_TIMEOUT: Duration = Duration::from_millis(100);
const RESTART_LIMIT: Duration = Duration::from_secs(3);
const MAX_REPLY: usize = 100 * 1024;

/// Anything that can answer commands: the real sensor, or a fake one in tests.
pub trait Transport {
    fn exchange(&mut self, packet: &Packet) -> Result<Vec<u8>>;
}

pub struct UsbSensor {
    handle: DeviceHandle<Context>,
}

impl UsbSensor {
    pub fn open() -> Result<Self> {
        let handle = find()?.open()?;
        // Setting the configuration again makes this sensor garble its next answer, so we do it
        // only if it has none (0).
        if handle.active_configuration()? == 0 {
            handle.set_active_configuration(1)?;
        }
        // Fails with Busy if another program is using the sensor. Released when dropped.
        handle.claim_interface(INTERFACE)?;
        // A program that was stopped halfway may have left an unread answer. Throw it away, or
        // we would mistake it for the answer to our first command.
        let mut old = vec![0; MAX_REPLY];
        match handle.read_bulk(EP_IN, &mut old, DRAIN_TIMEOUT) {
            Ok(_) | Err(rusb::Error::Timeout) => {}
            Err(e) => return Err(e.into()),
        }
        Ok(UsbSensor { handle })
    }

    /// Call this right after the restart command. Waits until the sensor is back on the USB bus,
    /// where it gets a new address, and returns how long that took.
    pub fn wait_for_restart(self) -> Result<Duration> {
        let old = address(&self.handle.device());
        drop(self);
        let start = Instant::now();
        while start.elapsed() < RESTART_LIMIT {
            if find().is_ok_and(|d| address(&d) != old) {
                break;
            }
            sleep(Duration::from_millis(20));
        }
        // Still the old address after 3 seconds: carry on, as the Python version does.
        find()?;
        Ok(start.elapsed())
    }
}

fn find() -> Result<Device<Context>> {
    // The library also has a ready-made context, but that one crashes the program if USB is not
    // available. This way we get an error and can try again.
    let sensors = Context::new()?.devices()?;
    let sensors = sensors.iter().filter(|d| {
        d.device_descriptor()
            .is_ok_and(|x| x.vendor_id() == VENDOR && x.product_id() == PRODUCT)
    });
    built_in(sensors.map(|d| (kind_of_port(&d), d))).ok_or(Error::DeviceLost)
}

/// What Linux knows about the USB port: `fixed` (inside the laptop), `removable` or `unknown`.
/// Behind a hub that was plugged in from outside, everything counts as `removable`.
fn kind_of_port(device: &Device<Context>) -> String {
    let ports = device.port_numbers().unwrap_or_default();
    let ports: Vec<_> = ports.iter().map(u8::to_string).collect();
    let mut kind = String::new();
    for length in 1..=ports.len() {
        let name = format!("{}-{}", device.bus_number(), ports[..length].join("."));
        let file = format!("/sys/bus/usb/devices/{name}/removable");
        kind = std::fs::read_to_string(file).unwrap_or_default();
        if kind.trim() == "removable" {
            break;
        }
    }
    kind
}

/// Picks the sensor inside the laptop. One that was plugged in from outside is never used: it could
/// be a fake. If Linux does not know the kind of port, take that sensor only if there is no better.
fn built_in<T>(sensors: impl Iterator<Item = (String, T)>) -> Option<T> {
    sensors
        .filter(|(port, _)| port.trim() != "removable")
        .min_by_key(|(port, _)| port.trim() != "fixed")
        .map(|(_, sensor)| sensor)
}

fn address(device: &Device<Context>) -> (u8, u8) {
    (device.bus_number(), device.address())
}

impl Transport for UsbSensor {
    fn exchange(&mut self, packet: &Packet) -> Result<Vec<u8>> {
        let out = packet.bytes();
        if self.handle.write_bulk(EP_OUT, out, TIMEOUT)? != out.len() {
            return Err(Error::Protocol("command was only partly sent"));
        }
        let mut reply = vec![0; MAX_REPLY];
        let n = self.handle.read_bulk(EP_IN, &mut reply, TIMEOUT)?;
        reply.truncate(n);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(ports: &[&str]) -> Option<usize> {
        built_in(ports.iter().enumerate().map(|(n, p)| (format!("{p}\n"), n)))
    }

    #[test]
    fn only_a_built_in_sensor_is_used() {
        assert_eq!(pick(&["removable", "unknown", "fixed"]), Some(2));
        assert_eq!(pick(&["fixed", "removable"]), Some(0));
        assert_eq!(pick(&["removable", "unknown"]), Some(1));
        assert_eq!(pick(&[""]), Some(0));
        assert_eq!(pick(&["removable"]), None);
        assert_eq!(pick(&[]), None);
    }

    /// Only looks at the list of USB devices; sends nothing.
    #[test]
    #[ignore = "needs the laptop with the sensor"]
    fn the_real_sensor_is_built_in() {
        assert_eq!(kind_of_port(&find().unwrap()).trim(), "fixed");
        // Prints the others too, to compare with the ports you can see.
        for d in Context::new().unwrap().devices().unwrap().iter() {
            println!("CHECK {:?} {}", d.port_numbers(), kind_of_port(&d).trim());
        }
    }
}
