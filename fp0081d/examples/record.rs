//! Developer tool: records touches as raw pictures into a folder, to tune the matcher offline.
//! These files show real fingerprints. Keep them private and delete them afterwards.
//!   record <folder>
use std::fs;
use std::ops::ControlFlow;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::io::Write;
use std::time::{Duration, Instant};

use fp0081d::capture::{capture, for_at_most, load_program, FRAMES};
use fp0081d::command::{load_programs, PROGRAMS};
use fp0081d::error::{Error, Result};
use fp0081d::image::{Blank, Image};
use fp0081d::pairing::HostIdentity;
use fp0081d::sensor::{with_one_retry, Connection, Device};

const PLAN: [(&str, &str, usize); 3] = [
    ("a", "RECHTER ZEIGEFINGER", 8),
    ("b", "RECHTER MITTELFINGER", 4),
    ("c", "LINKER ZEIGEFINGER", 4),
];
const ROUNDS: usize = 3;

fn round(sensor: &mut Connection, blank: &Blank) -> Result<(Vec<Image>, Vec<f64>)> {
    let mut images = Vec::new();
    capture(sensor, for_at_most(Duration::from_secs(3)), |image| {
        images.push(image);
        ControlFlow::Continue(())
    })?;
    if images.len() != FRAMES {
        return Err(Error::Timeout);
    }
    let values = images.iter().enumerate().map(|(n, i)| blank.difference(n, i)).collect();
    Ok((images, values))
}

fn record(sensor: &mut Connection, blank: &Blank, folder: &str) -> Result<()> {
    let io = |e: std::io::Error| Error::File("saving a picture", e.kind());
    load_program(sensor)?;
    let mut number = 0;
    for (label, name, touches) in PLAN {
        println!("\n===== {name}: {touches} mal =====");
        for n in 1..=touches {
            println!(">> {name} AUFLEGEN und ruhig liegen lassen ({n} von {touches})");
            let start = Instant::now();
            let mut saved = 0;
            while saved < ROUNDS {
                if start.elapsed() > Duration::from_secs(40) {
                    return Err(Error::Timeout);
                }
                let (images, values) = round(sensor, blank)?;
                if values.iter().any(|&v| v < Blank::FINGER) {
                    if saved > 0 {
                        break; // lifted early; what we have is enough
                    }
                    continue;
                }
                let path = format!("{folder}/{number:02}_{label}_{saved}.raw");
                let mut options = fs::OpenOptions::new();
                let mut file = options.write(true).create_new(true).mode(0o600).open(path).map_err(io)?;
                for image in &images {
                    file.write_all(image.pixels()).map_err(io)?;
                }
                saved += 1;
            }
            number += 1;
            println!("   gut, jetzt ABHEBEN");
            let start = Instant::now();
            while round(sensor, blank)?.1.iter().any(|&v| v > Blank::STEADY) {
                if start.elapsed() > Duration::from_secs(20) {
                    return Err(Error::Timeout);
                }
            }
        }
    }
    Ok(())
}

fn run() -> Result<()> {
    load_programs(std::path::Path::new(PROGRAMS), true)?;
    let folder = std::env::args().nth(1).ok_or(Error::Protocol("usage: record <folder>"))?;
    let bytes = fs::read("/var/lib/fp0081/blank").map_err(|_| Error::NoBlank)?;
    let blank = Blank::from_bytes(&bytes).ok_or(Error::NoBlank)?;
    let io = |e: std::io::Error| Error::File("making the folder", e.kind());
    fs::DirBuilder::new().mode(0o700).create(&folder).map_err(io)?;
    fs::write(format!("{folder}/blank"), &bytes).map_err(io)?;
    let host = HostIdentity::read()?;
    let pause = Duration::from_secs(2);
    with_one_retry(pause, || Connection::open(&host, None))?.restart()?;
    let mut sensor = with_one_retry(pause, || Connection::open(&host, None))?;
    let result = record(&mut sensor, &blank, &folder);
    result.and(sensor.restart().map(|_| ()))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
