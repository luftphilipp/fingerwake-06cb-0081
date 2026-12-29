//! Everything that can go wrong, as separate types, so callers can react differently.

use std::fmt;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// No 06cb:0081 is plugged in, or it disappeared.
    DeviceLost,
    /// This user may not open the USB device.
    NoPermission,
    /// Another program is using the sensor.
    Busy,
    /// The sensor did not answer in time.
    Timeout,
    /// The sensor answered with an error status.
    Status(u16),
    /// The answer does not have the expected form.
    Protocol(&'static str),
    /// The sensor has no partitions, so it was never paired. We never format it here.
    NotPaired,
    /// The programs for the sensor are missing or not the known ones.
    NoPrograms,
    /// There is no usable picture of the empty sensor.
    NoBlank,
    /// The pictures of the empty sensor differ too much from each other.
    NotSteady,
    /// The laptop's name or serial number could not be read (only root may read the serial).
    NoHostIdentity,
    /// The pairing data was made by another computer, or by another system on this one.
    OtherPairing,
    /// Reading or writing a file or socket failed. The text says what we were doing.
    File(&'static str, std::io::ErrorKind),
    /// The connection to D-Bus or fprintd failed.
    DBus,
    /// OpenCV failed while comparing pictures.
    Matcher,
    /// Any other USB problem.
    Usb(rusb::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::DeviceLost => write!(f, "sensor 06cb:0081 not found"),
            Error::NoPermission => write!(f, "no permission to open the sensor"),
            Error::Busy => write!(f, "the sensor is in use by another program"),
            Error::Timeout => write!(f, "the sensor did not answer in time"),
            Error::Status(s) => write!(f, "the sensor returned error status {s:#06x}"),
            Error::Protocol(what) => write!(f, "unexpected answer from the sensor: {what}"),
            Error::NotPaired => write!(f, "the sensor is not paired (it has no partitions)"),
            Error::NoPrograms => write!(f, "the programs for the sensor are missing; run: fp0081"),
            Error::NoBlank => {
                write!(f, "no picture of the empty sensor; run: fp0081 calibrate")
            }
            Error::NotSteady => write!(f, "the empty sensor is not steady"),
            Error::NoHostIdentity => {
                write!(f, "cannot read this laptop's serial number (run as root)")
            }
            Error::OtherPairing => write!(f, "the sensor is paired with another computer"),
            Error::File(what, kind) => write!(f, "{what}: {kind}"),
            Error::DBus => write!(f, "the D-Bus connection failed"),
            Error::Matcher => write!(f, "comparing the pictures failed"),
            Error::Usb(e) => write!(f, "USB error: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusb::Error> for Error {
    fn from(e: rusb::Error) -> Self {
        match e {
            rusb::Error::NoDevice | rusb::Error::NotFound => Error::DeviceLost,
            rusb::Error::Access => Error::NoPermission,
            rusb::Error::Busy => Error::Busy,
            rusb::Error::Timeout => Error::Timeout,
            other => Error::Usb(other),
        }
    }
}
