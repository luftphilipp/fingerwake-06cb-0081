//! Steps that need several commands. Works with the real sensor or a fake one.

use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use getrandom::SysRng;
use p256::elliptic_curve::rand_core::UnwrapErr;

use crate::command::Command;
use crate::error::{Error, Result};
use crate::image::Blank;
use crate::pairing::{HostIdentity, Pairing};
use crate::reply::{check_status, flash_data, status, FlashInfo, RomInfo};
use crate::secure::{OsRng, Session};
use crate::usb::{Transport, UsbSensor};

/// "There is no firmware extension", the normal answer of this sensor.
const NO_EXTENSION: u16 = 0x04b0;

/// Reads the version and the partition list. Changes nothing on the sensor.
pub fn read_info(sensor: &mut impl Transport) -> Result<(RomInfo, FlashInfo)> {
    let rom = RomInfo::parse(&sensor.exchange(&Command::RomInfo.into())?)?;
    let flash = FlashInfo::parse(&sensor.exchange(&Command::FlashInfo.into())?)?;
    Ok((rom, flash))
}

/// The steps before the handshake, in the same order as the original driver. Returns the pairing
/// data. Changes nothing on the sensor.
fn prepare(sensor: &mut impl Transport) -> Result<Vec<u8>> {
    let mut send = |command: Command| sensor.exchange(&command.into());
    // No partitions means never paired. Python would format the sensor here; we only stop.
    FlashInfo::parse(&send(Command::FlashInfo)?)?.require_paired()?;
    check_status(&send(Command::RomInfo)?)?;
    check_status(&send(Command::Unknown19)?)?;
    match status(&send(Command::FirmwareExtension)?)? {
        0 | NO_EXTENSION => {}
        other => return Err(Error::Status(other)),
    }
    check_status(&send(Command::Init)?)?;
    Ok(flash_data(&send(Command::ReadPairing)?)?.to_vec())
}

/// Anything that carries commands to a sensor that is ready to take pictures.
pub trait Link {
    fn send(&mut self, command: Command) -> Result<Vec<u8>>;

    /// What the empty sensor shows, if that must be taken away from each picture.
    fn blank(&self) -> Option<Arc<Blank>> {
        None
    }
}

/// A sensor that can be put back to idle.
pub trait Device: Link {
    /// Restarts the sensor, so that nothing keeps running on it, and waits until it is back.
    /// Returns how long that took.
    fn restart(self) -> Result<Duration>;
}

/// The real sensor with an open encrypted session.
pub struct Connection {
    usb: UsbSensor,
    session: Session<OsRng>,
    blank: Option<Arc<Blank>>,
}

impl Connection {
    /// Without `blank`, pictures come as the sensor sends them.
    pub fn open(host: &HostIdentity, blank: Option<Arc<Blank>>) -> Result<Self> {
        let mut usb = UsbSensor::open()?;
        let pairing = Pairing::parse(&prepare(&mut usb)?, host)?;
        let session = Session::open(&mut usb, &pairing, UnwrapErr(SysRng))?;
        Ok(Connection {
            usb,
            session,
            blank,
        })
    }
}

impl Device for Connection {
    fn restart(mut self) -> Result<Duration> {
        check_status(&self.send(Command::Restart)?)?;
        self.usb.wait_for_restart()
    }
}

impl Link for Connection {
    fn send(&mut self, command: Command) -> Result<Vec<u8>> {
        self.session.exchange(&mut self.usb, command)
    }

    fn blank(&self) -> Option<Arc<Blank>> {
        self.blank.clone()
    }
}

/// Runs `action`, and once more if the sensor gave an error or no answer. The first command after
/// another program was stopped in the middle of a session can fail like that.
pub fn with_one_retry<T>(wait: Duration, mut action: impl FnMut() -> Result<T>) -> Result<T> {
    match action() {
        Err(e @ (Error::Status(_) | Error::Timeout | Error::Protocol(_))) => {
            eprintln!("first try failed ({e}); trying once more...");
            sleep(wait);
            action()
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply;
    use crate::secure::Packet;

    /// Answers like the sensor and remembers what was sent.
    struct Fake {
        partitions: u16,
        sent: Vec<Vec<u8>>,
    }

    impl Transport for Fake {
        fn exchange(&mut self, packet: &Packet) -> Result<Vec<u8>> {
            self.sent.push(packet.bytes().to_vec());
            Ok(match packet.bytes() {
                [0x01] => reply::tests::rom_reply(),
                [0x3e] => reply::tests::flash_reply(self.partitions),
                _ => panic!("unexpected command"),
            })
        }
    }

    #[test]
    fn info_sends_only_the_two_read_commands() {
        let mut fake = Fake {
            partitions: 0,
            sent: vec![],
        };
        let (_, flash) = read_info(&mut fake).unwrap();
        assert_eq!(flash.require_paired(), Err(Error::NotPaired));
        assert_eq!(fake.sent, [[0x01], [0x3e]]);
    }

    /// Answers the start commands. `bad` is the place of one that fails.
    struct Starting {
        bad: Option<usize>,
        sent: Vec<Vec<u8>>,
    }

    impl Transport for Starting {
        fn exchange(&mut self, packet: &Packet) -> Result<Vec<u8>> {
            self.sent.push(packet.bytes().to_vec());
            if self.bad == Some(self.sent.len() - 1) {
                return Ok(vec![0x05, 0x04]);
            }
            Ok(match packet.bytes()[0] {
                0x01 => reply::tests::rom_reply(),
                0x3e => reply::tests::flash_reply(5),
                0x43 => vec![0xb0, 0x04],
                0x40 => vec![0, 0, 3, 0, 0, 0, 0, 0, 7, 8, 9],
                _ => vec![0, 0],
            })
        }
    }

    #[test]
    fn start_sends_the_commands_in_the_drivers_order() {
        let mut sensor = Starting {
            bad: None,
            sent: vec![],
        };
        assert_eq!(prepare(&mut sensor).unwrap(), [7, 8, 9]);
        let first: Vec<u8> = sensor.sent.iter().map(|s| s[0]).collect();
        assert_eq!(first, [0x3e, 0x01, 0x19, 0x43, 0x06, 0x40]);
    }

    #[test]
    fn start_stops_at_the_first_error() {
        for n in 0..6 {
            let mut sensor = Starting {
                bad: Some(n),
                sent: vec![],
            };
            assert_eq!(prepare(&mut sensor), Err(Error::Status(0x0405)));
            assert_eq!(sensor.sent.len(), n + 1);
        }
    }

    #[test]
    fn a_sensor_that_was_never_paired_is_left_alone() {
        let mut fake = Fake {
            partitions: 0,
            sent: vec![],
        };
        assert_eq!(prepare(&mut fake), Err(Error::NotPaired));
        assert_eq!(fake.sent, [[0x3e]]);
    }

    #[test]
    fn retries_once_and_only_for_sensor_errors() {
        let count = |error: fn() -> Error| {
            let mut tries = 0;
            let result: Result<()> = with_one_retry(Duration::ZERO, || {
                tries += 1;
                Err(error())
            });
            assert_eq!(result, Err(error()));
            tries
        };
        assert_eq!(count(|| Error::Status(0x0315)), 2);
        assert_eq!(count(|| Error::Timeout), 2);
        assert_eq!(count(|| Error::Busy), 1);
        assert_eq!(count(|| Error::NotPaired), 1);
    }

    /// Developer check against private recordings: FP0081_ROM and FP0081_FLASH hold hex answers.
    #[test]
    #[ignore = "needs recorded answers in the environment"]
    fn recorded_answers() {
        let get = |name| {
            let hex: String = std::env::var(name).unwrap();
            let bytes = (0..hex.len()).step_by(2);
            bytes
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect::<Vec<u8>>()
        };
        println!("{:?}", RomInfo::parse(&get("FP0081_ROM")).unwrap());
        println!("{:?}", FlashInfo::parse(&get("FP0081_FLASH")).unwrap());
    }
}
