//! The real service with a pretend sensor, for tests/test_with_fprintd.py.
//!   simulated_service <socket> <template folder> <fprintd folder>
//! Each line on standard input is one touch: `<finger number> <shift>`. Uses the bus in
//! DBUS_SYSTEM_BUS_ADDRESS, which the test sets to a private one.

use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use fp0081d::fprintd::Watcher;
use fp0081d::service::Service;
use fp0081d::synthetic::{picture, SimulatedSensor};
use fp0081d::templates::Templates;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    assert!(
        std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS").is_some(),
        "only for the private bus"
    );
    let watcher = Watcher::start().unwrap();
    let (sender, touches) = mpsc::channel();
    let stop = watcher.clone();
    thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let line = line.unwrap();
            let (finger, shift) = line.split_once(' ').unwrap();
            let (finger, shift) = (finger.parse().unwrap(), shift.parse().unwrap());
            let pictures = (0..4).map(|n| picture(finger, (shift, f64::from(n) * 0.5), 0.0));
            sender.send(pictures.collect()).unwrap();
        }
        stop.stop();
    });
    let touches = Arc::new(Mutex::new(touches));
    let mut service = Service {
        watcher,
        templates: Templates::open(Path::new(&a[1]), Path::new(&a[2])).unwrap(),
        socket: a[0].clone().into(),
        open: || Ok(SimulatedSensor::new(&touches)),
    };
    service.run().unwrap();
}
