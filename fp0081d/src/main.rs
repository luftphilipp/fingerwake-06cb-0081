//! Command line of fp0081d.
//!   fp0081d info       reads the sensor's version and partitions
//!   fp0081d check      tests whether the sensor is paired with this laptop (needs root); exit
//!                      code 3 means that it must be paired first
//!   fp0081d capture    takes pictures of one touch and says how good they are (needs root)
//!   fp0081d calibrate  stores what the empty sensor looks like (needs root). The lines that start
//!                      with STATE tell setup/fp0081.py what to ask the user for
//!   fp0081d run        the fingerprint service, until Ctrl+C or "systemctl stop" (needs root)

use std::fs;
use std::io::Write;
use std::ops::ControlFlow;
use std::path::Path;
use std::os::unix::fs::OpenOptionsExt;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use fp0081d::capture::{capture, for_at_most, load_program, FRAMES};
use fp0081d::command::{load_programs, PROGRAMS};
use fp0081d::error::{Error, Result};
use fp0081d::fprintd::Watcher;
use fp0081d::image::{Blank, Image};
use fp0081d::matcher::Features;
use fp0081d::pairing::HostIdentity;
use fp0081d::sensor::{read_info, with_one_retry, Connection, Device};
use fp0081d::service::Service;
use fp0081d::templates::Templates;
use fp0081d::usb::UsbSensor;
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

/// The same folders and socket as the Python version, so enrolled fingers keep working.
const TEMPLATES: &str = "/var/lib/fp0081/templates";
/// The average picture of the empty sensor. Holds no fingerprint.
const BLANK: &str = "/var/lib/fp0081/blank";
const FPRINTD_FOLDER: &str = "/var/lib/fprint";
const FPRINTD_SOCKET: &str = "/run/fprintd-0081/sock";
const RETRY_PAUSE: Duration = Duration::from_secs(2);

fn info() -> Result<()> {
    eprintln!("Asking the sensor (this takes at most about 15 seconds)...");
    let (rom, flash) = with_one_retry(RETRY_PAUSE, || read_info(&mut UsbSensor::open()?))?;
    println!(
        "ROM: version {}.{}, build {}, product {:#04x}, time {}",
        rom.major, rom.minor, rom.build, rom.product, rom.timestamp
    );
    println!(
        "Flash: chip {:x}:{:x}, {} blocks of {} bytes",
        flash.jedec.0, flash.jedec.1, flash.blocks, flash.block_size
    );
    for p in &flash.partitions {
        println!(
            "  partition {}: type {}, access {}, offset {:#08x}, size {:#08x}",
            p.id, p.kind, p.access, p.offset, p.size
        );
    }
    flash.require_paired()?;
    println!("OK: the sensor answers and is paired.");
    Ok(())
}

/// Opens the encrypted connection and restarts the sensor. Changes nothing.
fn check() -> Result<()> {
    load_programs(Path::new(PROGRAMS), false)?;
    let host = HostIdentity::read()?;
    with_one_retry(RETRY_PAUSE, || Connection::open(&host, None))?.restart()?;
    println!("OK: the sensor is paired with this laptop.");
    Ok(())
}

/// Prints one step with its time.
fn step<T>(name: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
    print!("{name}... ");
    let _ = std::io::stdout().flush();
    let start = Instant::now();
    let result = action();
    let word = if result.is_ok() { "OK" } else { "failed" };
    println!("{word} ({} ms)", start.elapsed().as_millis());
    result
}

fn read_blank() -> Result<Arc<Blank>> {
    let bytes = fs::read(BLANK).map_err(|_| Error::NoBlank)?;
    Blank::from_bytes(&bytes).map(Arc::new).ok_or(Error::NoBlank)
}

fn write_blank(blank: &Blank) -> Result<()> {
    let new = format!("{BLANK}.new");
    let _ = fs::remove_file(&new);
    let mut options = fs::OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)
        .and_then(|mut f| f.write_all(&blank.to_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&new, BLANK))
        .map_err(|e| Error::File("saving the empty picture", e.kind()))
}

/// One capture of four pictures, as the sensor sends them.
fn raw_pictures(sensor: &mut Connection) -> Result<Vec<Image>> {
    let mut images = Vec::new();
    capture(sensor, for_at_most(Duration::from_secs(3)), |image| {
        images.push(image);
        ControlFlow::Continue(())
    })?;
    if images.len() != FRAMES {
        return Err(Error::Protocol("the empty sensor sends no pictures"));
    }
    Ok(images)
}

fn differences(blank: &Blank, images: &[Image]) -> (Vec<f64>, String) {
    let all = images.iter().enumerate();
    let values: Vec<f64> = all.map(|(n, i)| blank.difference(n, i)).collect();
    let text: Vec<String> = values.iter().map(|v| format!("{v:.1}")).collect();
    (values, text.join(" "))
}

/// Stores the empty picture, but only if a finger can be told from it.
fn calibrate() -> Result<()> {
    load_programs(Path::new(PROGRAMS), true)?;
    let host = HostIdentity::read()?;
    with_one_retry(RETRY_PAUSE, || Connection::open(&host, None))?.restart()?;
    let mut sensor = with_one_retry(RETRY_PAUSE, || Connection::open(&host, None))?;
    let result = calibrate_with(&mut sensor);
    let restarted = sensor.restart();
    result.and(restarted.map(|_| ()))
}

/// Takes pictures until all four of a round fit, for at most 40 seconds.
fn wait_for(sensor: &mut Connection, blank: &Blank, fits: impl Fn(f64) -> bool) -> Result<()> {
    let in_time = for_at_most(Duration::from_secs(40));
    let mut shown = Instant::now();
    loop {
        let (values, text) = differences(blank, &raw_pictures(sensor)?);
        if values.iter().all(|&v| fits(v)) {
            println!("   seen, values {text}");
            return Ok(());
        }
        if !in_time() {
            println!("   last values {text}");
            return Err(Error::Timeout);
        }
        if shown.elapsed() > Duration::from_secs(3) {
            println!("   ... still waiting, values {text}");
            shown = Instant::now();
        }
    }
}

fn state(name: &str) {
    println!("STATE {name}");
    let _ = std::io::stdout().flush();
}

fn calibrate_with(sensor: &mut Connection) -> Result<()> {
    load_program(sensor)?;
    state("measuring");
    // The first captures after a pause may differ, so they do not count.
    let mut rounds = Vec::new();
    for _ in 0..12 {
        rounds.push(raw_pictures(sensor)?);
    }
    let blank = Blank::average(&rounds[4..])?;
    let mut noise: f64 = 0.0;
    for (n, round) in rounds.iter().enumerate() {
        let (values, text) = differences(&blank, round);
        println!("   round {:2}: {text}", n + 1);
        if n >= 4 {
            noise = values.into_iter().fold(noise, f64::max);
        }
    }
    println!("   empty: {noise:.1} (must be below {})", Blank::STEADY);
    if noise >= Blank::STEADY {
        return Err(Error::NotSteady);
    }
    state("put");
    wait_for(sensor, &blank, |v| v > Blank::FINGER)?;
    state("lift");
    // If a finger was there in step 1, this never fits, and nothing is stored.
    wait_for(sensor, &blank, |v| v < Blank::STEADY)?;
    write_blank(&blank)?;
    state("saved");
    Ok(())
}

/// Pictures stay in memory: nothing is saved, and only counts and scores are printed.
fn capture_test() -> Result<()> {
    load_programs(Path::new(PROGRAMS), true)?;
    let host = HostIdentity::read()?;
    let blank = read_blank()?;
    // An earlier program may have left something running, so restart the sensor first.
    let old = step("Opening the encrypted connection", || {
        with_one_retry(RETRY_PAUSE, || Connection::open(&host, Some(blank.clone())))
    })?;
    step("Restarting the sensor", || old.restart())?;
    let mut sensor = step("Opening the connection again", || {
        with_one_retry(RETRY_PAUSE, || Connection::open(&host, Some(blank.clone())))
    })?;
    let result = one_touch(&mut sensor);
    // Leave the sensor idle, also after an error.
    let restarted = step("Restarting the sensor", || sensor.restart());
    result.and(restarted.map(|_| ()))
}

fn one_touch(sensor: &mut Connection) -> Result<()> {
    step("Loading the capture program", || load_program(sensor))?;
    println!("\n>>> Put your finger on the sensor now and hold it for a second (20 seconds) <<<\n");
    let mut images = Vec::new();
    capture(sensor, for_at_most(Duration::from_secs(20)), |image| {
        images.push((Instant::now(), image));
        ControlFlow::Continue(())
    })?;
    let Some((first, _)) = images.first() else {
        println!("No finger came. The connection works; run the test again.");
        return Ok(());
    };
    println!("Got {} pictures.", images.len());
    let last = Features::of(&images[images.len() - 1].1)?;
    let mut good = 0;
    for (n, (time, image)) in images.iter().enumerate() {
        let is_good = image.is_good_enough();
        good += usize::from(is_good);
        println!(
            "  picture {}: after {} ms, {}, score against the last one: {}",
            n + 1,
            (*time - *first).as_millis(),
            if is_good { "good" } else { "too weak" },
            Features::of(image)?.score(&last)?
        );
    }
    match good {
        0 => println!("The pictures are too weak. Try again and cover the whole sensor."),
        _ => println!("OK: Rust can take pictures with this sensor."),
    }
    Ok(())
}

fn run() -> Result<()> {
    load_programs(Path::new(PROGRAMS), true)?;
    let host = HostIdentity::read()?;
    // Without it, every finger could look like the enrolled one, so do not even start.
    let blank = read_blank()?;
    let templates = Templates::open(Path::new(TEMPLATES), Path::new(FPRINTD_FOLDER))?;
    let watcher = Watcher::start()?;

    let mut signals = Signals::new([SIGINT, SIGTERM])
        .map_err(|e| Error::File("listening for the stop signal", e.kind()))?;
    let stop = watcher.clone();
    thread::spawn(move || {
        if signals.forever().next().is_some() {
            stop.stop();
        }
    });

    let mut service = Service {
        watcher,
        templates,
        socket: FPRINTD_SOCKET.into(),
        open: || Connection::open(&host, Some(blank.clone())),
    };
    service.run()?;
    eprintln!("stopped");
    Ok(())
}

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let result = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["info"] => info(),
        ["check"] => check(),
        ["capture"] => capture_test(),
        ["calibrate"] => calibrate(),
        ["run"] => run(),
        _ => {
            eprintln!("usage: fp0081d info | check | capture | calibrate | run");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            match e {
                // setup/fp0081.py offers pairing only for 3. After 3 and 6, systemd does not start
                // the service again, because only the setup can help.
                Error::NotPaired | Error::OtherPairing => ExitCode::from(3),
                Error::NotSteady => ExitCode::from(4),
                Error::Timeout => ExitCode::from(5),
                Error::NoPrograms | Error::NoBlank | Error::NoHostIdentity => ExitCode::from(6),
                _ => ExitCode::FAILURE,
            }
        }
    }
}
