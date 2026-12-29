//! The service: waits until fprintd wants a finger, takes pictures, and reports whose it is.

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::capture::{capture, for_at_most, load_program};
use crate::error::{Error, Result};
use crate::fprintd::{report, Event, Report, Watcher};
use crate::matcher::{Features, NEEDED_HITS, THRESHOLD};
use crate::sensor::Device;
use crate::templates::{Hits, Templates};

/// How often deleted fingerprints are looked for while nothing else happens.
const REFRESH: Duration = Duration::from_secs(30);
/// The same, right after a request: a finished enrollment should be saved soon.
const REFRESH_SOON: Duration = Duration::from_secs(1);
/// The encrypted connection is closed after this time without a request. Short, because the sensor
/// does not number its answers: old ones could be played back while the connection is open.
const IDLE: Duration = Duration::from_secs(5);
/// If no picture comes for this long, the finger was lifted.
const LIFTED: Duration = Duration::from_millis(600);
/// How long to wait for the finger to be lifted after the request has ended.
const LIFT_LIMIT: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);

pub struct Service<O> {
    pub watcher: Watcher,
    pub templates: Templates,
    /// The socket of libfprint's virtual device.
    pub socket: PathBuf,
    /// Opens the sensor.
    pub open: O,
}

/// What came out of one touch.
enum Touch {
    Known(String),
    Unknown(String),
    TooWeak,
    /// The request ended before a finger came.
    Nothing,
}

impl<D: Device, O: Fn() -> Result<D>> Service<O> {
    /// Runs until `Watcher::stop` is called, or until something fails that waiting cannot fix.
    pub fn run(&mut self) -> Result<()> {
        eprintln!("ready, {} enrolled finger(s)", self.templates.enrolled());
        let mut sensor: Option<D> = None;
        // Another program may have left something running on the sensor.
        let mut needs_restart = true;
        let mut last_used = Instant::now();
        let mut pause = Duration::from_secs(1);
        loop {
            let limit = match last_used.elapsed() < REFRESH {
                true => REFRESH_SOON,
                false => REFRESH,
            };
            let event = if needs_restart {
                // Do this now, not when somebody is waiting to log in.
                match self.open_and_restart() {
                    Ok(()) => {
                        needs_restart = false;
                        // setup/fp0081.py waits for this line.
                        eprintln!("sensor works, waiting for requests");
                        if let Err(e) = self.templates.replace_pictures() {
                            eprintln!("the old pictures stay for now: {e}");
                        }
                        continue;
                    }
                    Err(e) => Err(e),
                }
            } else {
                self.watcher.wait(limit)
            };
            let result = match event {
                Ok(Event::Stop) => {
                    return match sensor {
                        Some(sensor) => sensor.restart().map(|_| ()),
                        None => Ok(()),
                    };
                }
                Ok(Event::Nothing) => {
                    if let Err(e) = self.templates.refresh() {
                        eprintln!("cannot update the fingerprints: {e}");
                    }
                    match sensor.take_if(|_| last_used.elapsed() > IDLE) {
                        Some(idle) => idle.restart().map(|_| ()),
                        None => Ok(()),
                    }
                }
                Ok(Event::FingerNeeded) => {
                    let result = self.serve(&mut sensor);
                    last_used = Instant::now();
                    result
                }
                Err(e) => Err(e),
            };
            match result {
                Ok(()) => pause = Duration::from_secs(1),
                Err(e) if is_final(&e) => return Err(e),
                Err(e) => {
                    eprintln!("error: {e}; trying again in {} s", pause.as_secs());
                    sensor = None;
                    needs_restart = true;
                    if self.watcher.wait_for_stop(pause) {
                        return Ok(());
                    }
                    pause = (pause * 2).min(LONGEST_PAUSE);
                }
            }
        }
    }

    fn open_and_restart(&self) -> Result<()> {
        // The first command after another program was stopped can fail; then once more.
        let sensor = match (self.open)() {
            Err(Error::Status(_) | Error::Timeout | Error::Protocol(_)) => (self.open)()?,
            other => other?,
        };
        sensor.restart().map(|_| ())
    }

    /// Handles one touch.
    fn serve(&mut self, sensor: &mut Option<D>) -> Result<()> {
        // Fingers may have been added or deleted since the last time.
        self.templates.refresh()?;
        let sensor = match sensor {
            Some(sensor) => sensor,
            None => {
                let start = Instant::now();
                let mut opened = (self.open)()?;
                load_program(&mut opened)?;
                eprintln!("sensor ready after {} ms", start.elapsed().as_millis());
                sensor.insert(opened)
            }
        };
        let touch = self.touch(sensor)?;
        // The request may have ended in the meantime. A report sent now would be kept by fprintd
        // and could answer the next request.
        if self.watcher.is_needed() {
            match &touch {
                Touch::Nothing => {}
                Touch::Known(id) => report(&self.socket, Report::Finger(id))?,
                Touch::Unknown(id) => report(&self.socket, Report::Finger(id))?,
                Touch::TooWeak => report(&self.socket, Report::TouchAgain)?,
            }
        }
        match touch {
            Touch::Nothing => Ok(()),
            _ => self.wait_until_lifted(sensor),
        }
    }

    /// Each picture is compared as soon as it arrives, and the touch ends when enough comparisons
    /// fit (`NEEDED_HITS`). Only if none of the pictures matches, the finger is unknown.
    fn touch(&mut self, sensor: &mut D) -> Result<Touch> {
        let mut known = None;
        let mut unknown = Vec::new();
        let mut failed = None;
        let mut number = 0;
        let mut scores = Vec::new();
        let mut contrasts = Vec::new();
        let mut hits = Hits::default();
        let mut first = None;
        let count = capture(
            sensor,
            || self.watcher.is_needed(),
            |image| {
                number += 1;
                let first = *first.get_or_insert_with(Instant::now);
                contrasts.push(image.contrast().round());
                if !image.is_good_enough() {
                    return ControlFlow::Continue(());
                }
                let found = Features::of(&image).and_then(|features| {
                    let (id, score) = self.templates.find(&features, &mut hits)?;
                    scores.push(score);
                    let found = id.map(|id| (id.to_owned(), score));
                    if found.is_none() {
                        unknown.push(features);
                    }
                    Ok(found)
                });
                match found {
                    Ok(None) => return ControlFlow::Continue(()),
                    Ok(Some((id, _))) => {
                        eprintln!(
                            "finger recognised in picture {number}, scores {scores:?}, contrast {contrasts:?}, {} ms",
                            first.elapsed().as_millis()
                        );
                        known = Some(id);
                    }
                    Err(e) => failed = Some(e),
                }
                ControlFlow::Break(())
            },
        )?;
        if let Some(e) = failed {
            return Err(e);
        }
        if let Some(id) = known {
            return Ok(Touch::Known(id));
        }
        if count == 0 || !self.watcher.is_needed() {
            return Ok(Touch::Nothing);
        }
        match unknown.is_empty() {
            false => {
                eprintln!(
                    "finger not recognised, scores {scores:?}, contrast {contrasts:?}, needed {THRESHOLD} in {NEEDED_HITS} comparisons"
                );
                Ok(Touch::Unknown(self.templates.remember(unknown)?))
            }
            true => {
                eprintln!("the pictures are too weak, contrast {contrasts:?}, asking for another touch");
                Ok(Touch::TooWeak)
            }
        }
    }

    /// Otherwise one long touch would count as several, or would answer the next request too.
    fn wait_until_lifted(&self, sensor: &mut D) -> Result<()> {
        let within_limit = for_at_most(LIFT_LIMIT);
        while !self.watcher.is_stopping() && (self.watcher.is_needed() || within_limit()) {
            let no_picture = for_at_most(LIFTED);
            if capture(sensor, no_picture, |_| ControlFlow::Break(()))? == 0 {
                eprintln!("finger lifted");
                break;
            }
        }
        Ok(())
    }
}

/// Trying again cannot help with these.
fn is_final(e: &Error) -> bool {
    matches!(
        e,
        Error::NotPaired
            | Error::OtherPairing
            | Error::NoHostIdentity
            | Error::NoBlank
            | Error::NoPrograms
            | Error::DBus
    )
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};

    use super::*;
    use crate::image::Image;
    use crate::image::{HEIGHT, WIDTH};
    use crate::synthetic::{picture, SimulatedSensor};
    use crate::templates::tests::Folders;

    /// The service in its own thread, with a pretend sensor and a pretend fprintd.
    struct Setup {
        folders: Folders,
        watcher: Watcher,
        finger: Sender<Vec<Image>>,
        reports: Receiver<String>,
        thread: Option<JoinHandle<Result<()>>>,
    }

    impl Setup {
        fn new() -> Self {
            let folders = Folders::new();
            let watcher = Watcher::default();
            let (finger, touches) = channel();
            let (sender, reports) = channel();
            let socket = folders.0.join("sock");
            let listener = UnixListener::bind(&socket).unwrap();
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut text = String::new();
                    stream.unwrap().read_to_string(&mut text).unwrap();
                    if sender.send(text).is_err() {
                        return;
                    }
                }
            });
            let touches = Arc::new(Mutex::new(touches));
            let (templates, needed) = (folders.0.clone(), watcher.clone());
            let thread = thread::spawn(move || {
                let mut service = Service {
                    watcher: needed,
                    templates: Templates::open(
                        &templates.join("templates"),
                        &templates.join("fprint"),
                    )?,
                    socket,
                    open: move || Ok(SimulatedSensor::new(&touches)),
                };
                service.run()
            });
            Setup {
                folders,
                watcher,
                finger,
                reports,
                thread: Some(thread),
            }
        }

        /// Lifts the finger for long enough and touches again.
        fn touch(&self, pictures: Vec<Image>) {
            thread::sleep(LIFTED + Duration::from_millis(100));
            self.finger.send(pictures).unwrap();
        }

        fn report(&self) -> String {
            self.reports
                .recv_timeout(Duration::from_secs(10))
                .expect("a report")
        }

        fn no_report(&self) {
            let silence = Duration::from_millis(300);
            assert!(self.reports.recv_timeout(silence).is_err());
        }

        /// Enrolls finger 1 the way fprintd does it and returns its id.
        fn enroll(&self) -> String {
            self.watcher.set_needed(true);
            self.touch(finger(1, 0.0));
            let report = self.report();
            self.touch(finger(1, 4.0));
            assert_eq!(self.report(), report, "the same finger has the same id");
            self.watcher.set_needed(false);
            let id = report.strip_prefix("SCAN ").unwrap().to_owned();
            self.folders.fprintd_saves(&id);
            id
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            self.watcher.stop();
            let result = self.thread.take().unwrap().join();
            if !thread::panicking() {
                assert_eq!(result.unwrap(), Ok(()), "the service ends cleanly");
            }
        }
    }

    fn finger(seed: u32, shift: f64) -> Vec<Image> {
        (0..4)
            .map(|n| picture(seed, (shift, f64::from(n) * 0.5), 0.0))
            .collect()
    }

    fn blank() -> Image {
        Image::new(vec![90; WIDTH * HEIGHT]).unwrap()
    }

    #[test]
    fn enrolled_finger_is_recognised_and_others_are_not() {
        let s = Setup::new();
        let id = s.enroll();
        s.watcher.set_needed(true);
        s.touch(finger(1, 2.0));
        assert_eq!(s.report(), format!("SCAN {id}"));
        s.touch(finger(2, 2.0));
        assert_ne!(s.report(), format!("SCAN {id}"));
        assert_eq!(s.folders.saved(), [id], "the unknown finger is not saved");
    }

    #[test]
    fn any_of_the_four_pictures_can_match() {
        let s = Setup::new();
        let id = s.enroll();
        s.watcher.set_needed(true);
        for good in 0..4 {
            let mut pictures = vec![blank(), picture(3, (0.0, 0.0), 0.0), blank(), blank()];
            pictures[good] = picture(1, (1.0, 1.0), 0.0);
            s.touch(pictures);
            assert_eq!(s.report(), format!("SCAN {id}"), "picture {good}");
        }
    }

    #[test]
    fn weak_pictures_ask_for_another_touch() {
        let s = Setup::new();
        s.watcher.set_needed(true);
        s.touch(vec![blank(), blank(), blank(), blank()]);
        assert_eq!(s.report(), "RETRY 0");
    }

    #[test]
    fn nothing_is_sent_when_nobody_asked() {
        let s = Setup::new();
        s.touch(finger(1, 0.0));
        s.no_report();
    }

    #[test]
    fn it_recovers_when_the_sensor_disappears() {
        let s = Setup::new();
        let id = s.enroll();
        s.watcher.set_needed(true);
        s.touch(vec![]);
        s.touch(finger(1, 2.0));
        assert_eq!(s.report(), format!("SCAN {id}"));
    }

    #[test]
    fn a_wrong_pairing_ends_the_service() {
        let folders = Folders::new();
        let mut service = Service {
            watcher: Watcher::default(),
            templates: folders.open(),
            socket: folders.0.join("sock"),
            open: || Err::<SimulatedSensor, _>(Error::OtherPairing),
        };
        assert_eq!(service.run(), Err(Error::OtherPairing));
    }
}
