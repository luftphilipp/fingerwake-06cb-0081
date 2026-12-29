//! The fingerprint picture, and cleaning it up for the matcher.
//!
//! The limit for accepting a finger was tuned on the pictures that `Image::clean` makes, so its
//! result must stay the same.

use std::fmt;

use crate::capture::FRAMES;
use crate::error::{Error, Result};

pub const WIDTH: usize = 112;
pub const HEIGHT: usize = 112;
/// Size of the cleaned picture: twice as wide and twice as high.
pub const CLEAN_WIDTH: usize = WIDTH * 2;
pub const CLEAN_HEIGHT: usize = HEIGHT * 2;

/// The local average looks this many pixels in each direction.
const RADIUS: usize = 10;
/// Contrast beyond this many standard deviations is cut off.
const LIMIT: f64 = 2.5;
/// Pictures with less contrast than this are blank (no finger).
/// Measured with the empty picture taken away: about 3 without a finger, 21 with one.
const MIN_CONTRAST: f64 = 14.0;

/// One 112x112 picture, one byte per pixel, row by row.
pub struct Image(Vec<u8>);

/// A cleaned picture of `CLEAN_WIDTH` x `CLEAN_HEIGHT`.
pub struct CleanImage(Vec<u8>);

/// What the empty sensor shows. This sensor sends pictures all the time, and each one contains the
/// same strong pattern. Without taking it away, all fingers would look alike. The pattern changes a
/// little within one capture, so there is one empty picture for each of its places.
pub struct Blank(Vec<Vec<f32>>);

impl Blank {
    /// A picture that differs less than this from the empty one shows no finger.
    pub const FINGER: f64 = 8.0;
    /// The empty sensor itself should stay below this.
    pub const STEADY: f64 = 5.0;

    /// `rounds` are complete captures of the empty sensor.
    pub fn average(rounds: &[Vec<Image>]) -> Result<Self> {
        if rounds.is_empty() || rounds.iter().any(|r| r.len() != FRAMES) {
            return Err(Error::Protocol("no complete pictures of the empty sensor"));
        }
        let mean = |place: usize, i: usize| {
            let sum: f64 = rounds.iter().map(|r| f64::from(r[place].0[i])).sum();
            (sum / rounds.len() as f64) as f32
        };
        let picture = |place| (0..WIDTH * HEIGHT).map(|i| mean(place, i)).collect();
        Ok(Blank((0..FRAMES).map(picture).collect()))
    }

    /// How much a picture differs from the empty sensor, without row and column stripes.
    /// `place` is the place of the picture in its capture, from 0.
    pub fn difference(&self, place: usize, image: &Image) -> f64 {
        let mut a = self.subtract(place, image);
        remove_row_offsets(&mut a);
        remove_column_offsets(&mut a);
        contrast(&a)
    }

    /// The picture without the pattern of the empty sensor. With a finger on it, the sensor often
    /// works with a lower gain (measured: 0.73 to 0.95), and the pattern is weaker by the same
    /// factor. So find that factor first; taking away too much would leave the pattern behind.
    pub fn remove(&self, place: usize, image: &Image) -> Image {
        let to_byte = |v: f64| (v + 128.0).round().clamp(0.0, 255.0) as u8;
        let mut a = image.as_floats();
        let mut b: Vec<f64> = self.0[place].iter().map(|&v| f64::from(v)).collect();
        for picture in [&mut a, &mut b] {
            remove_row_offsets(picture);
            remove_column_offsets(picture);
        }
        let product = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(x, y)| x * y).sum::<f64>();
        let gain = (product(&a, &b) / product(&b, &b).max(1.0)).clamp(0.0, 1.5);
        Image(a.iter().zip(&b).map(|(a, b)| to_byte(a - gain * b)).collect())
    }

    fn subtract(&self, place: usize, image: &Image) -> Vec<f64> {
        let pairs = image.0.iter().zip(&self.0[place]);
        pairs.map(|(&p, &b)| f64::from(p) - f64::from(b)).collect()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.iter().flatten().flat_map(|v| v.to_le_bytes()).collect()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (values, rest) = bytes.as_chunks::<4>();
        let values: Vec<f32> = values.iter().map(|v| f32::from_le_bytes(*v)).collect();
        let fits = rest.is_empty() && values.len() == FRAMES * WIDTH * HEIGHT;
        let pictures = values.chunks(WIDTH * HEIGHT).map(<[f32]>::to_vec).collect();
        (fits && values.iter().all(|v| (0.0..=255.0).contains(v))).then_some(Blank(pictures))
    }
}

/// Standard deviation of values whose average is 0.
fn contrast(a: &[f64]) -> f64 {
    (a.iter().map(|v| v * v).sum::<f64>() / a.len() as f64).sqrt()
}

// Fingerprints must never reach a log, so printing one shows only this text.
impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Image(hidden)")
    }
}
impl fmt::Debug for CleanImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CleanImage(hidden)")
    }
}

impl CleanImage {
    pub fn pixels(&self) -> &[u8] {
        &self.0
    }
}

impl Image {
    pub fn new(pixels: Vec<u8>) -> Result<Self> {
        if pixels.len() != WIDTH * HEIGHT {
            return Err(Error::Protocol("image is not 112x112"));
        }
        Ok(Image(pixels))
    }

    pub fn pixels(&self) -> &[u8] {
        &self.0
    }

    pub fn contrast(&self) -> f64 {
        let mut a = self.as_floats();
        remove_row_offsets(&mut a);
        // Every row now has average 0, so the whole picture does too.
        contrast(&a)
    }

    /// False for blank or nearly blank pictures.
    pub fn is_good_enough(&self) -> bool {
        self.contrast() >= MIN_CONTRAST
    }

    /// Removes stripes, evens out the contrast and doubles the size.
    pub fn clean(&self) -> CleanImage {
        // 1. The sensor adds a different offset to each row and column: remove both.
        let mut a = self.as_floats();
        remove_row_offsets(&mut a);
        remove_column_offsets(&mut a);

        // 2. Compare each pixel with its surroundings: (value - average) / standard deviation.
        let average = blur(&a);
        for (v, m) in a.iter_mut().zip(&average) {
            *v -= m;
        }
        let squares: Vec<f64> = a.iter().map(|v| v * v).collect();
        for (v, variance) in a.iter_mut().zip(blur(&squares)) {
            // The tiny extra value avoids dividing by zero in flat areas.
            *v = (*v / (variance.sqrt() + 1e-3)).clamp(-LIMIT, LIMIT);
        }

        // 3. Double the size, then map -2.5..2.5 to 0..255.
        let big = enlarge(&a);
        let to_byte = |v: f64| ((v + LIMIT) * (255.0 / (2.0 * LIMIT))) as u8;
        CleanImage(big.into_iter().map(to_byte).collect())
    }

    fn as_floats(&self) -> Vec<f64> {
        self.0.iter().map(|&p| f64::from(p)).collect()
    }
}

fn remove_row_offsets(a: &mut [f64]) {
    for row in a.as_chunks_mut::<WIDTH>().0 {
        let mean = row.iter().sum::<f64>() / WIDTH as f64;
        row.iter_mut().for_each(|v| *v -= mean);
    }
}

fn remove_column_offsets(a: &mut [f64]) {
    for x in 0..WIDTH {
        let mean = a.iter().skip(x).step_by(WIDTH).sum::<f64>() / HEIGHT as f64;
        a.iter_mut().skip(x).step_by(WIDTH).for_each(|v| *v -= mean);
    }
}

/// Average over a square of 21x21 pixels: first down the columns, then along the rows.
fn blur(a: &[f64]) -> Vec<f64> {
    let down = average_along(a, HEIGHT, WIDTH, |y, x| y * WIDTH + x);
    average_along(&down, WIDTH, HEIGHT, |x, y| y * WIDTH + x)
}

/// Averages 21 neighbours along one direction. `index(i, line)` finds pixel `i` of a line.
fn average_along(
    a: &[f64],
    length: usize,
    lines: usize,
    index: impl Fn(usize, usize) -> usize,
) -> Vec<f64> {
    let window = 2 * RADIUS + 1;
    let mut out = vec![0.0; a.len()];
    for line in 0..lines {
        for i in 0..length {
            let sum: f64 = (0..window)
                .map(|k| a[index(mirror(i + k, length), line)])
                .sum();
            out[index(i, line)] = sum / window as f64;
        }
    }
    out
}

/// Position `shifted - RADIUS`, mirrored at the edges: -1 becomes 1, `length` becomes `length - 2`.
fn mirror(shifted: usize, length: usize) -> usize {
    let i = shifted.abs_diff(RADIUS);
    if i < length {
        i
    } else {
        2 * (length - 1) - i
    }
}

/// Doubles the size; new pixels are blended from their neighbours.
fn enlarge(a: &[f64]) -> Vec<f64> {
    let (xs, ys) = (
        positions(WIDTH, CLEAN_WIDTH),
        positions(HEIGHT, CLEAN_HEIGHT),
    );
    let mut wide = Vec::with_capacity(CLEAN_WIDTH * HEIGHT);
    for row in a.as_chunks::<WIDTH>().0 {
        wide.extend(xs.iter().map(|&(i, t)| row[i] + (row[i + 1] - row[i]) * t));
    }
    let mut out = Vec::with_capacity(CLEAN_WIDTH * CLEAN_HEIGHT);
    for &(j, t) in &ys {
        let upper = &wide[j * CLEAN_WIDTH..][..CLEAN_WIDTH];
        let lower = &wide[(j + 1) * CLEAN_WIDTH..][..CLEAN_WIDTH];
        out.extend(upper.iter().zip(lower).map(|(u, l)| u + (l - u) * t));
    }
    out
}

/// For each new pixel: the old pixel before it, and how far it is towards the next one (0 to 1).
fn positions(old: usize, new: usize) -> Vec<(usize, f64)> {
    let step = (old - 1) as f64 / (new - 1) as f64;
    (0..new)
        .map(|n| {
            let at = n as f64 * step;
            let before = (at as usize).min(old - 2);
            (before, (at - before as f64).min(1.0))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made-up ridges, so no real fingerprint is needed.
    fn ridges() -> Vec<u8> {
        let at = |i: usize| {
            let (x, y) = ((i % WIDTH) as f64, (i / WIDTH) as f64);
            (128.0 + 60.0 * (x * 0.6 + (y * 0.05).sin() * 9.0).sin() * (y * 0.3).cos()) as u8
        };
        (0..WIDTH * HEIGHT).map(at).collect()
    }

    #[test]
    fn wrong_size_is_rejected() {
        assert!(Image::new(vec![0; 5]).is_err());
    }

    #[test]
    fn printing_an_image_shows_no_pixels() {
        let image = Image::new(ridges()).unwrap();
        assert_eq!(format!("{image:?}"), "Image(hidden)");
        assert_eq!(format!("{:?}", image.clean()), "CleanImage(hidden)");
    }

    #[test]
    fn blank_pictures_are_not_good_enough() {
        assert!(!Image::new(vec![90; WIDTH * HEIGHT])
            .unwrap()
            .is_good_enough());
        // Stripes only: each row has one constant value.
        let stripes = (0..WIDTH * HEIGHT).map(|i| (i / WIDTH * 2) as u8).collect();
        assert!(!Image::new(stripes).unwrap().is_good_enough());
        assert!(Image::new(ridges()).unwrap().is_good_enough());
    }

    fn four(pixels: impl Fn() -> Vec<u8>) -> Vec<Image> {
        (0..FRAMES).map(|_| Image::new(pixels()).unwrap()).collect()
    }

    #[test]
    fn the_empty_picture_survives_saving() {
        let blank = Blank::average(&[four(ridges)]).unwrap();
        let bytes = blank.to_bytes();
        assert_eq!(Blank::from_bytes(&bytes).unwrap().0, blank.0);
        assert!(Blank::from_bytes(&bytes[4..]).is_none());
        assert!(Blank::from_bytes(&bytes[1..]).is_none());
        assert!(Blank::from_bytes(&f32::NAN.to_le_bytes().repeat(FRAMES * WIDTH * HEIGHT)).is_none());
        assert!(Blank::average(&[]).is_err());
        assert!(Blank::average(&[vec![]]).is_err());
    }

    #[test]
    fn the_empty_pattern_is_taken_away() {
        let blank = Blank::average(&[four(ridges)]).unwrap();
        let same = Image::new(ridges()).unwrap();
        assert!(blank.difference(0, &same) < 0.01);
        assert!(blank.remove(3, &same).pixels().iter().all(|&p| p == 128));
        let other = Image::new((0..WIDTH * HEIGHT).map(|i| (i * i % 251) as u8).collect());
        assert!(blank.difference(0, &other.unwrap()) > Blank::FINGER);
    }

    #[test]
    fn a_flat_picture_becomes_middle_grey() {
        let clean = Image::new(vec![90; WIDTH * HEIGHT]).unwrap().clean();
        assert_eq!(clean.pixels().len(), CLEAN_WIDTH * CLEAN_HEIGHT);
        assert!(clean.pixels().iter().all(|&p| p == 127));
    }

    #[test]
    fn row_and_column_stripes_disappear() {
        let plain = ridges();
        let striped = (0..plain.len())
            .map(|i| plain[i] + (i / WIDTH % 5) as u8 * 4 + (i % WIDTH % 3) as u8 * 6)
            .collect();
        let (a, b) = (
            Image::new(plain).unwrap().clean(),
            Image::new(striped).unwrap().clean(),
        );
        assert!(a
            .pixels()
            .iter()
            .zip(b.pixels())
            .all(|(x, y)| x.abs_diff(*y) <= 1));
    }

    #[test]
    fn edges_are_mirrored() {
        assert_eq!(mirror(RADIUS, 112), 0);
        assert_eq!(mirror(RADIUS - 1, 112), 1);
        assert_eq!(mirror(RADIUS + 111, 112), 111);
        assert_eq!(mirror(RADIUS + 112, 112), 110);
    }
}
