//! Turns the sensor's answers into checked values. Works on plain bytes, so no sensor is needed.

use crate::error::{Error, Result};

/// Reads little-endian numbers from a byte slice and fails, instead of crashing, at the end.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (head, rest) = self
            .0
            .split_first_chunk::<N>()
            .ok_or(Error::Protocol("answer is too short"))?;
        self.0 = rest;
        Ok(*head)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take()?))
    }
}

/// Checks the 16-bit status every answer starts with, and returns the rest.
pub fn check_status(reply: &[u8]) -> Result<&[u8]> {
    let mut r = Reader(reply);
    match r.u16()? {
        0 => Ok(r.0),
        status => Err(Error::Status(status)),
    }
}

/// Like `check_status`, but gives the status itself.
pub fn status(reply: &[u8]) -> Result<u16> {
    Reader(reply).u16()
}

/// The answer to a flash read: status, size, two zero bytes, data.
pub fn flash_data(reply: &[u8]) -> Result<&[u8]> {
    let mut r = Reader(check_status(reply)?);
    let size = r.u32()?;
    if r.u16()? != 0 || r.0.len() != size as usize {
        return Err(Error::Protocol("flash data has a wrong size"));
    }
    Ok(r.0)
}

#[derive(Debug, PartialEq, Eq)]
pub struct RomInfo {
    pub timestamp: u32,
    pub build: u32,
    pub major: u8,
    pub minor: u8,
    pub product: u8,
}

impl RomInfo {
    pub fn parse(reply: &[u8]) -> Result<Self> {
        let mut r = Reader(check_status(reply)?);
        let (timestamp, build) = (r.u32()?, r.u32()?);
        let (major, minor) = (r.u8()?, r.u8()?);
        r.u8()?; // meaning unknown
        let product = r.u8()?;
        // More bytes follow. Their meaning is not known, so they are neither used nor printed.
        Ok(RomInfo {
            timestamp,
            build,
            major,
            minor,
            product,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Partition {
    pub id: u8,
    pub kind: u8,
    pub access: u16,
    pub offset: u32,
    pub size: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct FlashInfo {
    pub jedec: (u16, u16),
    pub blocks: u16,
    pub block_size: u16,
    pub partitions: Vec<Partition>,
}

impl FlashInfo {
    pub fn parse(reply: &[u8]) -> Result<Self> {
        let mut r = Reader(check_status(reply)?);
        let jedec = (r.u16()?, r.u16()?);
        let blocks = r.u16()?;
        r.u16()?; // meaning unknown
        let block_size = r.u16()?;
        r.u16()?; // meaning unknown
        let count = r.u16()?;
        let mut partitions = Vec::new();
        for _ in 0..count {
            partitions.push(Partition {
                id: r.u8()?,
                kind: r.u8()?,
                access: r.u16()?,
                offset: r.u32()?,
                size: r.u32()?,
            });
        }
        if !r.0.is_empty() {
            return Err(Error::Protocol("extra data after the partition list"));
        }
        Ok(FlashInfo {
            jedec,
            blocks,
            block_size,
            partitions,
        })
    }

    /// An empty partition list means "never paired". That is an error, never a reason to format.
    pub fn require_paired(&self) -> Result<()> {
        if self.partitions.is_empty() {
            return Err(Error::NotPaired);
        }
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn rom_reply() -> Vec<u8> {
        // status, time 0x11223344, build 5, version 6.7, ?, product 0x30, then unknown bytes
        let mut b = vec![0, 0, 0x44, 0x33, 0x22, 0x11, 5, 0, 0, 0, 6, 7, 1, 0x30];
        b.extend([0; 20]);
        b
    }

    pub fn flash_reply(partitions: u16) -> Vec<u8> {
        let mut b = vec![0, 0];
        for v in [0x00c8, 0x4014, 0x0100, 1, 0x1000, 2, partitions] {
            b.extend(u16::to_le_bytes(v));
        }
        for i in 1..=partitions {
            b.extend([i as u8, 4, 7, 0]);
            b.extend((u32::from(i) * 0x1000).to_le_bytes());
            b.extend(0x1000u32.to_le_bytes());
        }
        b
    }

    #[test]
    fn reads_rom_info() {
        let r = RomInfo::parse(&rom_reply()).unwrap();
        let want = RomInfo {
            timestamp: 0x11223344,
            build: 5,
            major: 6,
            minor: 7,
            product: 0x30,
        };
        assert_eq!(r, want);
    }

    #[test]
    fn reads_partitions() {
        let f = FlashInfo::parse(&flash_reply(5)).unwrap();
        assert_eq!(
            (f.blocks, f.block_size, f.partitions.len()),
            (0x100, 0x1000, 5)
        );
        let last = Partition {
            id: 5,
            kind: 4,
            access: 7,
            offset: 0x5000,
            size: 0x1000,
        };
        assert_eq!(f.partitions[4], last);
        assert_eq!(f.require_paired(), Ok(()));
    }

    #[test]
    fn unpaired_sensor_is_an_error() {
        let f = FlashInfo::parse(&flash_reply(0)).unwrap();
        assert_eq!(f.require_paired(), Err(Error::NotPaired));
    }

    #[test]
    fn error_status_is_reported() {
        assert_eq!(RomInfo::parse(&[0x4f, 0x04]), Err(Error::Status(0x044f)));
    }

    #[test]
    fn cut_answers_never_crash() {
        let (rom, flash) = (rom_reply(), flash_reply(5));
        for n in 0..14 {
            assert!(RomInfo::parse(&rom[..n]).is_err(), "rom cut at {n}");
        }
        for n in 0..flash.len() {
            assert!(FlashInfo::parse(&flash[..n]).is_err(), "flash cut at {n}");
        }
    }

    #[test]
    fn extra_data_is_rejected() {
        let mut b = flash_reply(2);
        b.push(0);
        assert!(matches!(FlashInfo::parse(&b), Err(Error::Protocol(_))));
    }
}
