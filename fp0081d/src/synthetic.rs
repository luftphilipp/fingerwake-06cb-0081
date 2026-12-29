//! Made-up fingers and a pretend sensor for tests, so that no real fingerprint is ever needed.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::command::Command;
use crate::error::{Error, Result};
use crate::image::{Image, HEIGHT, WIDTH};
use crate::sensor::{Device, Link};

/// A made-up "finger": soft blobs at positions that depend on `seed`, seen by a sensor that
/// is shifted and turned. No real fingerprint is used.
pub fn picture(seed: u32, shift: (f64, f64), turn: f64) -> Image {
    let mut state = seed;
    let mut random = |limit: f64| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(state >> 8) / f64::from(1 << 24) * limit
    };
    let blobs: Vec<_> = (0..260)
        .map(|_| {
            let sign = if random(1.0) < 0.5 { -1.0 } else { 1.0 };
            (
                random(160.0) - 80.0,
                random(160.0) - 80.0,
                2.0 + random(3.0),
                sign,
            )
        })
        .collect();
    let (sin, cos) = turn.sin_cos();
    let mut pixels = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (dx, dy) = (x as f64 - 56.0 + shift.0, y as f64 - 56.0 + shift.1);
            let (u, v) = (dx * cos - dy * sin, dx * sin + dy * cos);
            let sum: f64 = blobs
                .iter()
                .map(|&(bx, by, r, sign)| {
                    sign * (-((u - bx).powi(2) + (v - by).powi(2)) / (2.0 * r * r)).exp()
                })
                .sum();
            pixels.push((128.0 + 50.0 * sum) as u8);
        }
    }
    Image::new(pixels).unwrap()
}

/// The three answers in which the sensor would send this picture.
pub fn raw_answers(image: &Image, frame_number: u8) -> Vec<Vec<u8>> {
    let rows: Vec<_> = image.pixels().chunks(WIDTH).enumerate().collect();
    rows.chunks(40)
        .map(|rows| {
            let size = (rows.len() * (WIDTH + 8)) as u16;
            let [a, b] = size.to_le_bytes();
            let mut answer = vec![0, 0, a, b, 0, 0];
            for (y, row) in rows {
                answer.extend([0x01, 0xfe, *y as u8 + 1, frame_number, 0xb8, 0xfa, 0x11, 0]);
                answer.extend(*row);
            }
            answer
        })
        .collect()
}

/// A pretend sensor. Each item received is one touch: up to four pictures, or none at all to
/// pretend that the sensor was unplugged.
pub struct SimulatedSensor {
    touches: Arc<Mutex<Receiver<Vec<Image>>>>,
    pictures: Vec<Image>,
    parts: Vec<Vec<u8>>,
}

impl SimulatedSensor {
    pub fn new(touches: &Arc<Mutex<Receiver<Vec<Image>>>>) -> Self {
        SimulatedSensor {
            touches: touches.clone(),
            pictures: Vec::new(),
            parts: Vec::new(),
        }
    }
}

impl Link for SimulatedSensor {
    fn send(&mut self, command: Command) -> Result<Vec<u8>> {
        Ok(match command {
            Command::PollFrame => {
                if self.pictures.is_empty() {
                    if let Ok(mut touch) = self.touches.lock().expect("no panic").try_recv() {
                        if touch.is_empty() {
                            return Err(Error::DeviceLost);
                        }
                        touch.reverse();
                        self.pictures = touch;
                    }
                }
                match self.pictures.pop() {
                    Some(image) => {
                        self.parts = raw_answers(&image, 1);
                        self.parts.reverse();
                        vec![0; 6]
                    }
                    None => vec![1, 0, 0, 0, 0, 0],
                }
            }
            Command::ReadFrame => self.parts.pop().ok_or(Error::Timeout)?,
            Command::StopCapture => {
                self.pictures.clear();
                vec![0, 0]
            }
            _ => vec![0, 0],
        })
    }
}

impl Device for SimulatedSensor {
    fn restart(self) -> Result<Duration> {
        Ok(Duration::ZERO)
    }
}
