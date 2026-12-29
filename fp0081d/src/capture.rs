//! Waits for a finger and takes pictures of it.

use std::ops::ControlFlow;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::command::Command;
use crate::error::{Error, Result};
use crate::frame::parse_frame;
use crate::image::{Blank, Image};
use crate::reply::{check_status, status};
use crate::sensor::Link;

/// Pictures per touch, as the original driver takes them, about 70 ms apart.
pub const FRAMES: usize = 4;
/// Pause between two "is it ready?" questions.
const POLL_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 10 });
/// Size of a full part of a picture. The last part is shorter.
const FULL_PART: usize = 4806;
const PARTS: usize = 3;
/// "The capture program is already loaded" (guessed from when it appears).
const ALREADY_LOADED: u16 = 0x04aa;

/// For `capture`: keeps waiting for this long.
pub fn for_at_most(wait: Duration) -> impl Fn() -> bool {
    let start = Instant::now();
    move || start.elapsed() < wait
}

/// Loads the capture program. Needed once after every start of the sensor.
pub fn load_program(link: &mut impl Link) -> Result<()> {
    match status(&link.send(Command::CaptureProgram)?)? {
        0 | ALREADY_LOADED => Ok(()),
        other => Err(Error::Status(other)),
    }
}

/// Waits for a finger as long as `keep_waiting` says so, and gives each picture to `on_image`, which can end the
/// capture early. Returns the number of pictures: 0 means that no finger came.
pub fn capture(
    link: &mut impl Link,
    keep_waiting: impl Fn() -> bool,
    mut on_image: impl FnMut(Image) -> ControlFlow<()>,
) -> Result<usize> {
    let mut count = 0;
    loop {
        check_status(&link.send(Command::StartCapture)?)?;
        let result = take_images(link, &keep_waiting, &mut on_image, &mut count);
        // Always stop the sensor, also after an error. The first error is the interesting one.
        let stopped = link.send(Command::StopCapture);
        let finished = result?;
        check_status(&stopped?)?;
        if finished.is_break() {
            return Ok(count);
        }
    }
}

/// One round of up to four pictures. `Continue` means that the round ended without an answer: the
/// sensor sends pictures without a finger too, so another round is needed.
fn take_images(
    link: &mut impl Link,
    keep_waiting: &impl Fn() -> bool,
    on_image: &mut impl FnMut(Image) -> ControlFlow<()>,
    count: &mut usize,
) -> Result<ControlFlow<()>> {
    let blank = link.blank();
    let mut taken = 0;
    while taken < FRAMES {
        match status(&link.send(Command::PollFrame)?)? {
            0 => {
                taken += 1;
                let mut image = read_image(link)?;
                if let Some(blank) = &blank {
                    let difference = blank.difference(taken - 1, &image);
                    if difference < Blank::FINGER {
                        if *count == 0 && keep_waiting() {
                            continue;
                        }
                        if difference > Blank::STEADY {
                            eprintln!("the empty sensor has changed ({difference:.1}); if this stays, calibrate again");
                        }
                        return Ok(ControlFlow::Break(())); // lifted, or nobody waits any more
                    }
                    image = blank.remove(taken - 1, &image);
                }
                *count += 1;
                if on_image(image).is_break() || *count == FRAMES {
                    return Ok(ControlFlow::Break(()));
                }
            }
            1 if !keep_waiting() => return Ok(ControlFlow::Break(())),
            1 => sleep(POLL_PAUSE),
            other => return Err(Error::Status(other)),
        }
    }
    Ok(ControlFlow::Continue(()))
}

fn read_image(link: &mut impl Link) -> Result<Image> {
    let mut parts = Vec::with_capacity(PARTS);
    while parts.len() < PARTS {
        let part = link.send(Command::ReadFrame)?;
        let last = part.len() < FULL_PART;
        parts.push(part);
        if last {
            break;
        }
    }
    parse_frame(&parts) // also reports error statuses and missing rows
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::frame::tests::replies;
    use crate::matcher::{Features, THRESHOLD};
    use crate::synthetic::{picture, raw_answers};

    /// A sensor that has a finger on it after `polls` questions.
    struct Fake {
        polls: usize,
        parts: Vec<Vec<u8>>,
        next: usize,
        sent: Vec<Command>,
    }

    impl Link for Fake {
        fn send(&mut self, command: Command) -> Result<Vec<u8>> {
            self.sent.push(command);
            Ok(match command {
                Command::PollFrame if self.polls > 0 => {
                    self.polls -= 1;
                    vec![1, 0, 0, 0, 0, 0]
                }
                Command::ReadFrame => {
                    self.next += 1;
                    self.parts[(self.next - 1) % self.parts.len()].clone()
                }
                _ => vec![0, 0],
            })
        }
    }

    fn fake(polls: usize) -> Fake {
        Fake {
            polls,
            parts: replies(),
            next: 0,
            sent: vec![],
        }
    }

    #[test]
    fn a_touch_gives_four_pictures() {
        let (mut sensor, mut seen) = (fake(5), 0);
        let count = capture(
            &mut sensor,
            || true,
            |_| {
                seen += 1;
                ControlFlow::Continue(())
            },
        );
        assert_eq!((count, seen), (Ok(4), 4));
        assert_eq!(sensor.sent.len(), 1 + 5 + 4 * (1 + 3) + 1);
        assert_eq!(sensor.sent.first(), Some(&Command::StartCapture));
        assert_eq!(sensor.sent.last(), Some(&Command::StopCapture));
    }

    #[test]
    fn it_can_stop_after_the_first_picture() {
        let mut sensor = fake(0);
        let count = capture(&mut sensor, || true, |_| ControlFlow::Break(()));
        assert_eq!(count, Ok(1));
        assert_eq!(sensor.sent.last(), Some(&Command::StopCapture));
    }

    #[test]
    fn no_finger_gives_no_pictures() {
        let mut sensor = fake(usize::MAX);
        let count = capture(&mut sensor, for_at_most(Duration::from_millis(5)), |_| {
            panic!("no finger")
        });
        assert_eq!(count, Ok(0));
        assert_eq!(sensor.sent.last(), Some(&Command::StopCapture));
    }

    #[test]
    fn the_sensor_is_stopped_after_an_error() {
        let mut sensor = fake(0);
        sensor.parts[1][0] = 5;
        let result = capture(&mut sensor, || true, |_| ControlFlow::Continue(()));
        assert_eq!(result, Err(Error::Status(5)));
        assert_eq!(sensor.sent.last(), Some(&Command::StopCapture));
    }

    /// Sends pictures all the time, like the real one. Every picture has the same strong pattern.
    struct Noisy {
        fingers: std::vec::IntoIter<Option<Image>>,
        parts: Vec<Vec<u8>>,
        taken: usize,
        blank: Arc<Blank>,
    }

    /// It changes within one capture, like that of the real sensor.
    fn pattern(i: usize, place: usize) -> f64 {
        f64::from((i * 7919 % 113) as u8) - 56.0 + f64::from((i * 31 % (1 + 20 * place)) as u8)
    }

    fn with_pattern(finger: Option<&Image>, place: usize) -> Image {
        // With a finger, the pattern of the real sensor gets weaker.
        let gain = if finger.is_some() { 0.75 } else { 1.0 };
        let pixel = |i| {
            let finger = finger.map_or(0.0, |f| (f64::from(f.pixels()[i]) - 128.0) / 2.0);
            (110.0 + gain * pattern(i, place) + finger).clamp(0.0, 255.0) as u8
        };
        Image::new((0..112 * 112).map(pixel).collect()).unwrap()
    }

    impl Noisy {
        fn new(fingers: Vec<Option<Image>>) -> Self {
            Noisy {
                fingers: fingers.into_iter(),
                parts: vec![],
                taken: 0,
                blank: Arc::new(Blank::average(&[(0..FRAMES).map(|n| with_pattern(None, n)).collect()]).unwrap()),
            }
        }
    }

    impl Link for Noisy {
        fn send(&mut self, command: Command) -> Result<Vec<u8>> {
            match command {
                Command::StartCapture => self.taken = 0,
                Command::PollFrame => {
                    self.taken += 1;
                    assert!(self.taken <= FRAMES, "one round has only four pictures");
                    let finger = self.fingers.next().flatten();
                    self.parts = raw_answers(&with_pattern(finger.as_ref(), self.taken - 1), 1);
                    self.parts.reverse();
                    return Ok(vec![0; 6]);
                }
                Command::ReadFrame => return Ok(self.parts.pop().unwrap()),
                _ => {}
            }
            Ok(vec![0, 0])
        }

        fn blank(&self) -> Option<Arc<Blank>> {
            Some(self.blank.clone())
        }
    }

    fn pictures_of(fingers: Vec<Option<Image>>) -> Vec<Image> {
        let mut images = vec![];
        let count = capture(&mut Noisy::new(fingers), for_at_most(Duration::from_secs(5)), |i| {
            images.push(i);
            ControlFlow::Continue(())
        });
        assert_eq!(count, Ok(images.len()));
        images
    }

    #[test]
    fn an_empty_sensor_is_not_a_finger() {
        let wait = for_at_most(Duration::from_millis(50));
        let count = capture(&mut Noisy::new(vec![]), wait, |_| panic!("no finger"));
        assert_eq!(count, Ok(0));
    }

    #[test]
    fn a_finger_may_come_in_any_round() {
        for empty in 0..9 {
            let mut fingers: Vec<_> = (0..empty).map(|_| None).collect();
            fingers.extend((0..6).map(|_| Some(picture(1, (0.0, 0.0), 0.0))));
            assert_eq!(pictures_of(fingers).len(), FRAMES, "{empty}");
        }
    }

    #[test]
    fn lifting_the_finger_ends_the_touch() {
        let finger = || Some(picture(1, (0.0, 0.0), 0.0));
        assert_eq!(pictures_of(vec![None, finger(), finger(), None]).len(), 2);
    }

    #[test]
    fn the_pattern_does_not_make_fingers_alike() {
        let features = |seed, shift| {
            let image = pictures_of(vec![Some(picture(seed, (shift, 0.0), 0.0))]).remove(0);
            Features::of(&image).unwrap()
        };
        let enrolled = features(1, 0.0);
        assert!(features(1, 3.0).score(&enrolled).unwrap() >= THRESHOLD);
        assert!(features(2, 0.0).score(&enrolled).unwrap() < THRESHOLD);
    }

    /// Plays back a private recording made with the Python version.
    struct Recording(std::vec::IntoIter<(Vec<u8>, Vec<u8>)>);

    impl Link for Recording {
        fn send(&mut self, command: Command) -> Result<Vec<u8>> {
            let (sent, reply) = self.0.next().ok_or(Error::DeviceLost)?;
            assert!(
                command.bytes() == sent,
                "{command:?} is not what Python sent here"
            );
            Ok(reply)
        }
    }

    /// Developer check: FP0081_LOG is a log of the Python version. Every complete capture in it
    /// must need the same commands. Prints a checksum of all pictures, to compare with Python.
    #[test]
    #[ignore = "needs a private recording"]
    fn recorded_captures() {
        use sha2::{Digest, Sha256};
        let log = std::fs::read_to_string(std::env::var("FP0081_LOG").unwrap()).unwrap();
        let hex = |marker| {
            log.lines()
                .filter_map(move |l| l.split_once(marker))
                .map(|(_, hex)| crate::pairing::tests::from_hex(hex.trim()))
        };
        let exchanges: Vec<_> = hex(">tls> 17: ").zip(hex("<tls< 17: ")).collect();
        let captures = exchanges
            .iter()
            .filter(|(sent, _)| sent == Command::StartCapture.bytes())
            .count();
        let mut sensor = Recording(exchanges.into_iter());
        load_program(&mut sensor).unwrap();
        let (mut hash, mut images) = (Sha256::new(), 0);
        for _ in 0..captures {
            // Python ended some captures early, because of a short time limit. Those are skipped.
            let polls = sensor.0.as_slice()[1..]
                .iter()
                .take_while(|(sent, _)| sent[0] == 0x78);
            let ready = polls
                .clone()
                .filter(|(sent, reply)| sent == Command::PollFrame.bytes() && reply[0] == 0)
                .count();
            if ready != FRAMES {
                sensor.0.nth(polls.count() + 1);
                continue;
            }
            images += capture(
                &mut sensor,
                || true,
                |image| {
                    hash.update(image.pixels());
                    ControlFlow::Continue(())
                },
            )
            .unwrap();
        }
        let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        println!("CHECK {images} {hash}");
    }
}
