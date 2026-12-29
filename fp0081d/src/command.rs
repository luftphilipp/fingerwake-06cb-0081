//! The complete list of commands this program can send.
//!
//! This is a safety rule: a command that is not in this enum cannot be sent, because
//! `Transport::exchange` only accepts a `Packet`, and a packet can only be made from a `Command`
//! or by the handshake in `secure`. Nothing here erases, partitions or writes
//! the sensor's flash, and nothing resets its pairing.

//!
//! Three of them are programs or settings that are not part of this project. `load_programs` reads
//! them from files made by `setup/sensor_programs.py`, and refuses signed programs other than the
//! two known ones, because other signed programs can erase the sensor or allow writing.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

pub const PROGRAMS: &str = "/var/lib/fp0081/programs";
const INIT: &str = "854b90943a8b865ca237b686112381d15460f715c88147ff6d83d7b8d264b1db";
const CAPTURE_PROGRAM: &str = "106d036c2b177f6d2380d3148c8737d7e1462ad7c1df6b8f93912e76f1ddcdb4";
/// The capture command starts with its number, 120 bytes per row, and no limit of rows.
const CAPTURE_START: [u8; 5] = [2, 120, 0, 0, 0];
const LONGEST_CAPTURE: usize = 16_000;

struct Programs {
    init: Vec<u8>,
    capture_program: Vec<u8>,
    capture: Vec<u8>,
}

static LOADED: OnceLock<Programs> = OnceLock::new();

/// Must succeed before the sensor is opened. `check` runs before there is a capture command.
pub fn load_programs(folder: &Path, with_capture: bool) -> Result<()> {
    let programs = read_programs(folder, with_capture)?;
    // Loading twice is harmless: only one version can pass the checks, or it is the same sensor.
    let _ = LOADED.set(programs);
    Ok(())
}

fn read_programs(folder: &Path, with_capture: bool) -> Result<Programs> {
    let read = |name: &str| fs::read(folder.join(name)).map_err(|_| Error::NoPrograms);
    let programs = Programs {
        init: read("init.bin")?,
        capture_program: read("capture_program.bin")?,
        capture: match with_capture {
            true => read("capture.bin")?,
            false => CAPTURE_START.to_vec(),
        },
    };
    let is = |data: &[u8], expected: &str| {
        let hash = Sha256::digest(data);
        hash.iter().map(|b| format!("{b:02x}")).collect::<String>() == expected
    };
    let good = is(&programs.init, INIT)
        && is(&programs.capture_program, CAPTURE_PROGRAM)
        && programs.capture.starts_with(&CAPTURE_START)
        && programs.capture.len() <= LONGEST_CAPTURE;
    good.then_some(programs).ok_or(Error::NoPrograms)
}

/// The tests never load real programs, so there they are only short stand-ins.
fn loaded(test: &'static [u8], program: fn(&Programs) -> &[u8]) -> &'static [u8] {
    match LOADED.get() {
        Some(programs) => program(programs),
        None if cfg!(test) => test,
        None => panic!("the programs were not loaded"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Read the ROM version. Changes nothing.
    RomInfo,
    /// Read the flash size and the partition list. Changes nothing.
    FlashInfo,
    /// Read the 4096 bytes of pairing data (partition 1). Changes nothing.
    ReadPairing,
    /// Asked by the original driver at the start. Its meaning is unknown; only the status is used.
    Unknown19,
    /// Ask about a firmware extension. This sensor has none and answers status 04b0.
    FirmwareExtension,
    /// A signed Synaptics program (485 bytes) that must run before anything else.
    Init,
    /// The signed Synaptics program (6677 bytes) that takes pictures. Lives in the sensor's
    /// memory only and is gone after a restart.
    CaptureProgram,
    /// Start taking pictures. Holds the settings and this sensor's own calibration.
    StartCapture,
    /// Is a picture ready? Status 0 is yes, 1 is not yet.
    PollFrame,
    /// Read the next part of a picture, up to 4800 bytes.
    ReadFrame,
    /// Stop taking pictures.
    StopCapture,
    /// Restart the sensor. It leaves the USB bus for a moment. Erases nothing.
    Restart,
}

impl Command {
    /// Every command, so tests can check the whole list.
    #[cfg(test)]
    pub const ALL: [Command; 12] = [
        Command::RomInfo,
        Command::FlashInfo,
        Command::ReadPairing,
        Command::Unknown19,
        Command::FirmwareExtension,
        Command::Init,
        Command::CaptureProgram,
        Command::StartCapture,
        Command::PollFrame,
        Command::ReadFrame,
        Command::StopCapture,
        Command::Restart,
    ];

    /// The bytes sent over USB.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Command::RomInfo => &[0x01],
            Command::FlashInfo => &[0x3e],
            // read, partition 1, always 1, u16 0, u32 address 0, u32 size 0x1000
            Command::ReadPairing => &[0x40, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0x10, 0, 0],
            Command::Unknown19 => &[0x19],
            Command::FirmwareExtension => &[0x43, 0x02],
            Command::Init => loaded(&[0x06, 1], |p| &p.init),
            Command::CaptureProgram => loaded(&[0x06, 2], |p| &p.capture_program),
            Command::StartCapture => loaded(&[0x02, 120], |p| &p.capture),
            Command::PollFrame => &[0x78, 0, 0, 0, 0],
            Command::ReadFrame => &[0x78, 0xc0, 0x12, 0, 0],
            Command::StopCapture => &[0x04],
            Command::Restart => &[0x05, 0x02, 0x00],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_dangerous_command_exists() {
        // 08 write register, 10 reset step, 3f erase, 41 write flash, 42 write signature,
        // 4f partition
        let dangerous = [0x08, 0x10, 0x3f, 0x41, 0x42, 0x4f];
        for c in Command::ALL {
            assert!(!dangerous.contains(&c.bytes()[0]), "{c:?}");
            // 06 runs a signed program, and only these two may exist.
            let signed = matches!(c, Command::Init | Command::CaptureProgram);
            assert_eq!(c.bytes()[0] == 0x06, signed, "{c:?}");
            assert!(c.bytes().len() <= 13, "{c:?}");
        }
    }

    #[test]
    fn unknown_programs_are_refused() {
        let folder = std::env::temp_dir().join(format!("fp0081-programs-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let missing = read_programs(&folder, true).err();
        for name in ["init.bin", "capture_program.bin", "capture.bin"] {
            fs::write(folder.join(name), [0x06, 2, 0, 0, 1]).unwrap();
        }
        let wrong = read_programs(&folder, true).err();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(missing, Some(Error::NoPrograms));
        assert_eq!(wrong, Some(Error::NoPrograms));
    }

    /// FP0081_PROGRAMS is a folder made by `setup/sensor_programs.py`.
    #[test]
    #[ignore = "needs the programs from Lenovo's driver"]
    fn real_programs_are_accepted() {
        read_programs(
            Path::new(&std::env::var("FP0081_PROGRAMS").unwrap()),
            true,
        )
        .unwrap();
    }
}
