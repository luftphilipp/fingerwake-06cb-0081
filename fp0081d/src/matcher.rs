//! Decides whether two pictures show the same finger.

use std::fmt;

use crate::error::Result;
use crate::image::{Image, CLEAN_HEIGHT, CLEAN_WIDTH};
use crate::opencv::{RawPoints, LOOKS};

/// A finger is accepted from this score on. Tuned together with the matcher settings in
/// `cpp/matcher.cpp` on one laptop: other fingers and mirrored pictures reached at most 6 in 416
/// comparisons, the same finger had a median of 45. That is little data from one person.
pub const THRESHOLD: u32 = 15;
/// The first bytes of a file with points.
const FILE_START: &[u8] = b"fp0081 points 1\n";
/// Real pictures have a few hundred.
const MOST_POINTS: usize = 10_000;
/// How many comparisons must reach `THRESHOLD` before a touch is accepted: one new picture against
/// two enrolled ones, or two new pictures. A single lucky comparison is not enough.
pub const NEEDED_HITS: u32 = 2;

/// What the matcher needs to know about one picture.
pub struct Features(RawPoints);

// The points describe a real finger, so they must not reach a log either.
impl fmt::Debug for Features {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Features(hidden)")
    }
}

impl Features {
    pub fn of(image: &Image) -> Result<Self> {
        RawPoints::find(&image.clean()).map(Features)
    }

    /// The points as bytes, for a file. A picture of the finger cannot simply be read from them,
    /// but they are still private data.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let (places, looks) = self.0.numbers()?;
        let mut bytes = FILE_START.to_vec();
        bytes.extend(((places.len() / 2) as u32).to_le_bytes());
        places.iter().for_each(|p| bytes.extend(p.to_le_bytes()));
        bytes.extend(looks);
        Ok(bytes)
    }

    /// The reverse of `to_bytes`. `None` if the bytes are damaged.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (count, rest) = bytes.strip_prefix(FILE_START)?.split_first_chunk::<4>()?;
        let count = usize::try_from(u32::from_le_bytes(*count)).ok()?;
        if count > MOST_POINTS || rest.len() != count * (8 + LOOKS) {
            return None;
        }
        let (places, looks) = rest.split_at(count * 8);
        let places: Vec<f32> = places
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let limit = CLEAN_WIDTH.max(CLEAN_HEIGHT) as f32;
        if !places.iter().all(|p| (0.0..=limit).contains(p)) {
            return None;
        }
        RawPoints::restore(&places, looks).ok().map(Features)
    }

    /// How many points agree between this touch and one enrolled picture.
    pub fn score(&self, enrolled: &Features) -> Result<u32> {
        self.0.score(&enrolled.0)
    }

    /// The best score against all enrolled pictures of one finger. 0 if there are none.
    pub fn best_score<'a>(&self, enrolled: impl IntoIterator<Item = &'a Features>) -> Result<u32> {
        let mut best = 0;
        for picture in enrolled {
            best = best.max(self.score(picture)?);
        }
        Ok(best)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{HEIGHT, WIDTH};
    use crate::synthetic::picture;

    fn features(seed: u32, shift: (f64, f64), turn: f64) -> Features {
        Features::of(&picture(seed, shift, turn)).unwrap()
    }

    /// These numbers belong to the ratio of 0.85 and were calculated by this code itself. With 0.75
    /// it gave the same as the first version in Python: 71, 46, 60, 18, 8. If a new OpenCV version changes them, `THRESHOLD` must be
    /// checked again.
    ///
    /// The turned pictures (0.1 is about 6 degrees, 0.3 about 17) score low because these soft
    /// blobs are not like real ridges. Real captures keep matching up to 20 degrees; see section 7
    /// of `docs/01-analysis.md`.
    #[test]
    fn scores_stay_the_same() {
        let enrolled = features(1, (0.0, 0.0), 0.0);
        for (shift, turn, expected) in [
            ((0.0, 0.0), 0.0, 71),
            ((9.0, -6.0), 0.0, 49),
            ((4.0, 5.0), 0.0, 60),
            ((4.0, 5.0), 0.1, 29),
            ((4.0, 5.0), 0.3, 14),
        ] {
            let score = features(1, shift, turn).score(&enrolled).unwrap();
            assert_eq!(score, expected, "shift {shift:?} turn {turn}");
        }
    }

    #[test]
    fn saved_points_give_the_same_scores() {
        let enrolled = features(1, (0.0, 0.0), 0.0);
        let bytes = enrolled.to_bytes().unwrap();
        let loaded = Features::from_bytes(&bytes).unwrap();
        assert!(loaded.to_bytes().unwrap() == bytes);
        for (seed, shift) in [(1, 0.0), (1, 4.0), (1, 9.0), (2, 0.0), (3, 0.0)] {
            let touch = features(seed, (shift, 1.0), 0.0);
            assert_eq!(
                touch.score(&loaded).unwrap(),
                touch.score(&enrolled).unwrap()
            );
        }
        let blank = Features::of(&Image::new(vec![90; WIDTH * HEIGHT]).unwrap()).unwrap();
        let blank = Features::from_bytes(&blank.to_bytes().unwrap()).unwrap();
        assert_eq!(blank.score(&enrolled).unwrap(), 0);
    }

    #[test]
    fn damaged_points_are_refused() {
        let good = features(1, (0.0, 0.0), 0.0).to_bytes().unwrap();
        for length in 0..good.len() {
            assert!(Features::from_bytes(&good[..length]).is_none());
        }
        let place = FILE_START.len() + 4;
        for (at, bytes) in [
            (0, *b"xp00"),
            (FILE_START.len(), u32::MAX.to_le_bytes()),
            (place, f32::NAN.to_le_bytes()),
            (place, f32::INFINITY.to_le_bytes()),
            (place, (-1.0f32).to_le_bytes()),
        ] {
            let mut bad = good.clone();
            bad[at..at + 4].copy_from_slice(&bytes);
            assert!(Features::from_bytes(&bad).is_none(), "{at} {bytes:?}");
        }
    }

    #[test]
    fn different_fingers_are_rejected() {
        let enrolled = features(1, (0.0, 0.0), 0.0);
        for seed in 2..12 {
            let score = features(seed, (0.0, 0.0), 0.0).score(&enrolled).unwrap();
            assert!(score < THRESHOLD, "seed {seed}: {score}");
        }
    }

    #[test]
    fn a_blank_picture_never_matches() {
        let blank = Features::of(&Image::new(vec![90; WIDTH * HEIGHT]).unwrap()).unwrap();
        assert_eq!(blank.score(&blank).unwrap(), 0);
        assert_eq!(blank.score(&features(1, (0.0, 0.0), 0.0)).unwrap(), 0);
    }

    #[test]
    fn best_score_uses_the_best_picture() {
        let touch = features(1, (3.0, 2.0), 0.0);
        let enrolled = [features(2, (0.0, 0.0), 0.0), features(1, (0.0, 0.0), 0.0)];
        assert!(touch.best_score(&enrolled).unwrap() >= THRESHOLD);
        assert_eq!(touch.best_score(&enrolled[..0]).unwrap(), 0);
    }

    #[test]
    fn printing_features_shows_nothing() {
        assert_eq!(
            format!("{:?}", features(1, (0.0, 0.0), 0.0)),
            "Features(hidden)"
        );
    }
}
