//! Calls the C++ code in `cpp/matcher.cpp`. This is the only file with `unsafe` code: the
//! compiler cannot check what C++ does, so each `unsafe` block says why it is correct.
#![allow(unsafe_code)]

use std::ffi::c_int;
use std::marker::{PhantomData, PhantomPinned};
use std::ptr::NonNull;

use crate::error::{Error, Result};
use crate::image::{CleanImage, CLEAN_HEIGHT, CLEAN_WIDTH};

/// Bytes that describe what one point looks like.
pub const LOOKS: usize = 128;

/// The C++ struct. Rust never looks inside; it only keeps a pointer to it.
#[repr(C)]
struct RawFeatures {
    _private: [u8; 0],
    _marker: PhantomData<(*mut u8, PhantomPinned)>,
}

unsafe extern "C" {
    fn fp_features_new(pixels: *const u8, width: c_int, height: c_int) -> *mut RawFeatures;
    fn fp_features_count(features: *const RawFeatures) -> c_int;
    fn fp_features_copy(
        features: *const RawFeatures,
        count: c_int,
        places: *mut f32,
        looks: *mut u8,
    ) -> c_int;
    fn fp_features_restore(count: c_int, places: *const f32, looks: *const u8) -> *mut RawFeatures;
    fn fp_features_free(features: *mut RawFeatures);
    fn fp_features_score(probe: *const RawFeatures, enrolled: *const RawFeatures) -> c_int;
}

/// The recognisable points of one picture. Frees the C++ memory when it goes out of scope.
pub struct RawPoints(NonNull<RawFeatures>);

impl RawPoints {
    pub fn find(image: &CleanImage) -> Result<Self> {
        let pixels = image.pixels();
        assert_eq!(pixels.len(), CLEAN_WIDTH * CLEAN_HEIGHT);
        // SAFETY: `pixels` holds exactly width * height bytes (checked above), stays alive during
        // the call, and is only read. C++ keeps no pointer to it.
        let raw = unsafe {
            fp_features_new(pixels.as_ptr(), CLEAN_WIDTH as c_int, CLEAN_HEIGHT as c_int)
        };
        NonNull::new(raw).map(RawPoints).ok_or(Error::Matcher)
    }

    /// The points as plain numbers: x and y of each, and what each looks like (`LOOKS` bytes).
    pub fn numbers(&self) -> Result<(Vec<f32>, Vec<u8>)> {
        // SAFETY: the pointer is valid until `drop`, and is only read.
        let count = unsafe { fp_features_count(self.0.as_ptr()) };
        let n = usize::try_from(count).map_err(|_| Error::Matcher)?;
        let (mut places, mut looks) = (vec![0.0; n * 2], vec![0; n * LOOKS]);
        // SAFETY: as above. C++ writes exactly count * 2 floats and count * LOOKS bytes, which is
        // the size of the two buffers, or nothing if `count` is wrong.
        let result = unsafe {
            fp_features_copy(
                self.0.as_ptr(),
                count,
                places.as_mut_ptr(),
                looks.as_mut_ptr(),
            )
        };
        (result == 0)
            .then_some((places, looks))
            .ok_or(Error::Matcher)
    }

    /// The reverse of `numbers`.
    pub fn restore(places: &[f32], looks: &[u8]) -> Result<Self> {
        let n = places.len() / 2;
        assert!(places.len() == n * 2 && looks.len() == n * LOOKS);
        let count = c_int::try_from(n).map_err(|_| Error::Matcher)?;
        // SAFETY: the buffers hold exactly what C++ reads for `count` points (checked above). It
        // copies them and keeps no pointer.
        let raw = unsafe { fp_features_restore(count, places.as_ptr(), looks.as_ptr()) };
        NonNull::new(raw).map(RawPoints).ok_or(Error::Matcher)
    }

    pub fn score(&self, enrolled: &RawPoints) -> Result<u32> {
        // SAFETY: both pointers came from C++ and are freed only in `drop`, so they
        // are valid here. The function only reads them.
        let score = unsafe { fp_features_score(self.0.as_ptr(), enrolled.0.as_ptr()) };
        u32::try_from(score).map_err(|_| Error::Matcher)
    }
}

impl Drop for RawPoints {
    fn drop(&mut self) {
        // SAFETY: the pointer came from C++, and `drop` runs only once.
        unsafe { fp_features_free(self.0.as_ptr()) }
    }
}
