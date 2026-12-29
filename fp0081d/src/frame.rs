//! Turns the sensor's raw answers into a picture.
//!
//! One picture arrives in several answers. Each answer is
//!   `[status u16] [length u16] [0 u16]` followed by whole rows of 120 bytes,
//! and each row is
//!   `01 fe <row 1..112> <frame number> <4 bytes, not fully understood>` followed by 112 pixels.
//!
//! The Python version trusts this layout. Here every part we understand is checked, so damaged
//! data gives an error and never a wrong picture.

use crate::error::{Error, Result};
use crate::image::{Image, HEIGHT, WIDTH};
use crate::reply::check_status;

const ROW_HEADER: usize = 8;
const ROW: usize = ROW_HEADER + WIDTH;
const ROW_MARK: [u8; 2] = [0x01, 0xfe];

/// Builds one picture from all the answers that belong to it.
pub fn parse_frame<R: AsRef<[u8]>>(replies: &[R]) -> Result<Image> {
    let mut pixels = Vec::with_capacity(WIDTH * HEIGHT);
    let mut frame_number = None;
    let mut rows = 0;

    for reply in replies {
        for row in rows_of(reply.as_ref())?.as_chunks::<ROW>().0 {
            let (header, row_pixels) = row.split_at(ROW_HEADER);
            rows += 1;
            if header[..2] != ROW_MARK {
                return Err(Error::Protocol("image row does not start with 01 fe"));
            }
            if usize::from(header[2]) != rows {
                return Err(Error::Protocol("image row is missing or out of order"));
            }
            // The first row says which frame this is; all others must agree.
            if *frame_number.get_or_insert(header[3]) != header[3] {
                return Err(Error::Protocol("rows of two different frames are mixed"));
            }
            pixels.extend_from_slice(row_pixels);
        }
    }
    Image::new(pixels)
}

/// Checks the header of one answer and returns its rows.
fn rows_of(reply: &[u8]) -> Result<&[u8]> {
    let body = check_status(reply)?;
    let Some((&[len0, len1, 0, 0], rows)) = body.split_first_chunk::<4>() else {
        return Err(Error::Protocol("image answer has a wrong header"));
    };
    if usize::from(u16::from_le_bytes([len0, len1])) != rows.len() {
        return Err(Error::Protocol("image answer has a wrong length"));
    }
    if rows.is_empty() || rows.len() % ROW != 0 {
        return Err(Error::Protocol("image answer does not hold whole rows"));
    }
    Ok(rows)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A made-up picture: no real fingerprint is ever used in these tests.
    fn pixel(x: usize, y: usize) -> u8 {
        (x * 3 + y * 7) as u8
    }

    /// Answers holding 40, 40 and 32 rows, as the sensor sends them.
    pub fn replies() -> Vec<Vec<u8>> {
        let mut y = 0;
        [40, 40, 32]
            .iter()
            .map(|&count| {
                let mut r = vec![0, 0];
                r.extend(((count * ROW) as u16).to_le_bytes());
                r.extend([0, 0]);
                for _ in 0..count {
                    r.extend([0x01, 0xfe, y as u8 + 1, 4, 0xb8, 0xfa, 0x11, 0]);
                    r.extend((0..WIDTH).map(|x| pixel(x, y)));
                    y += 1;
                }
                r
            })
            .collect()
    }

    fn problem(replies: &[Vec<u8>]) -> &'static str {
        match parse_frame(replies) {
            Err(Error::Protocol(what)) => what,
            other => panic!("expected a protocol error, got {other:?}"),
        }
    }

    #[test]
    fn reads_every_pixel_in_place() {
        let image = parse_frame(&replies()).unwrap();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                assert_eq!(image.pixels()[y * WIDTH + x], pixel(x, y), "x {x} y {y}");
            }
        }
    }

    #[test]
    fn missing_answer_is_rejected() {
        let mut r = replies();
        r.pop();
        assert!(problem(&r).contains("112"));
        let mut r = replies();
        r.remove(1);
        assert!(problem(&r).contains("out of order"));
    }

    #[test]
    fn damaged_headers_are_rejected() {
        // position in the first answer, and the word expected in the message
        for (at, word) in [
            (2, "length"),
            (4, "header"),
            (6, "01 fe"),
            (8, "order"),
            (9, "mixed"),
        ] {
            let mut r = replies();
            r[0][at] ^= 0x40;
            assert!(problem(&r).contains(word), "byte {at}: {}", problem(&r));
        }
    }

    #[test]
    fn error_status_is_reported() {
        let mut r = replies();
        r[1][0] = 5;
        assert_eq!(parse_frame(&r).err(), Some(Error::Status(5)));
    }

    #[test]
    fn cut_answers_never_crash() {
        let full = replies();
        for n in 0..full[2].len() {
            let mut r = full.clone();
            r[2].truncate(n);
            assert!(parse_frame(&r).is_err(), "cut at {n}");
        }
        assert!(parse_frame::<Vec<u8>>(&[]).is_err());
    }
}
