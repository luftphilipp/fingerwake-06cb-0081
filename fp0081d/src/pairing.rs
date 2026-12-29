//! Reads the pairing data stored on the sensor.
//!
//! Pairing gave this laptop a private key and a certificate. Both are kept in partition 1 of the
//! sensor, the private key encrypted with a key made from the laptop's name and serial number.
//! This file only reads them. Nothing here can change or create a pairing.

use std::fmt;
use std::fs;

use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::{FieldBytes, PublicKey, Sec1Point, SecretKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::crypto::{decrypt, mac_is_valid, prf, Key, MAC};
use crate::error::{Error, Result};

/// Constants from the original driver, the same for every sensor.
const SECRET: [u8; 32] = [
    0x71, 0x7c, 0xd7, 0x2d, 0x09, 0x62, 0xbc, 0x4a, 0x28, 0x46, 0x13, 0x8d, 0xbb, 0x2c, 0x24, 0x19,
    0x25, 0x12, 0xa7, 0x64, 0x07, 0x06, 0x5f, 0x38, 0x38, 0x46, 0x13, 0x9d, 0x4b, 0xec, 0x20, 0x33,
];
const SIGN_SEED: [u8; 32] = [
    0x3a, 0x4c, 0x76, 0xb7, 0x6a, 0x97, 0x98, 0x1d, 0x12, 0x74, 0x24, 0x7e, 0x16, 0x66, 0x10, 0xe7,
    0x7f, 0x4d, 0x9c, 0x9d, 0x07, 0xd3, 0xc7, 0x28, 0xe5, 0x32, 0x91, 0x6b, 0xdd, 0x28, 0xb4, 0x54,
];
/// Synaptics' public key. It signed the key of every genuine sensor. (0x04, x, y)
const SYNAPTICS: [u8; 65] = [
    0x04, 0xf7, 0x27, 0x65, 0x3b, 0x4e, 0x16, 0xce, 0x06, 0x65, 0xa6, 0x89, 0x4d, 0x7f, 0x3a, 0x30,
    0xd7, 0xd0, 0xa0, 0xbe, 0x31, 0x0d, 0x12, 0x92, 0xa7, 0x43, 0x67, 0x1f, 0xdf, 0x69, 0xf6, 0xa8,
    0xd3, 0xa8, 0x55, 0x38, 0xf8, 0xb6, 0xbe, 0xc5, 0x0d, 0x6e, 0xef, 0x8b, 0xd5, 0xf4, 0xd0, 0x7a,
    0x88, 0x62, 0x43, 0xc5, 0x8b, 0x23, 0x93, 0x94, 0x8d, 0xf7, 0x61, 0xa8, 0x47, 0x21, 0xa6, 0xca,
    0x94,
];

const BLOCK_CERTIFICATE: u16 = 3;
const BLOCK_PRIVATE_KEY: u16 = 4;
const BLOCK_SENSOR_KEY: u16 = 6;
const BLOCK_END: u16 = 0xffff;
/// Bytes of the sensor's key block that are covered by the signature.
const SIGNED_KEY: usize = 0x90;

/// What identifies this laptop: `name\0serial\0`.
pub struct HostIdentity(Zeroizing<Vec<u8>>);

impl HostIdentity {
    /// Reads the name and serial number from the BIOS. Needs root.
    pub fn read() -> Result<Self> {
        let get = |name: &str| fs::read_to_string(format!("/sys/class/dmi/id/{name}"));
        match (get("product_name"), get("product_serial")) {
            (Ok(name), Ok(serial)) => Self::new(name.trim(), serial.trim()),
            // The Python version silently used a fixed identity here.
            _ => Err(Error::NoHostIdentity),
        }
    }

    pub fn new(name: &str, serial: &str) -> Result<Self> {
        if name.is_empty() || serial.is_empty() || !name.is_ascii() || !serial.is_ascii() {
            return Err(Error::NoHostIdentity);
        }
        Ok(Self(Zeroizing::new(
            [name.as_bytes(), &[0], serial.as_bytes(), &[0]].concat(),
        )))
    }
}

/// Everything the handshake needs from the pairing data.
pub struct Pairing {
    /// Sent to the sensor as it is.
    pub(crate) certificate: Vec<u8>,
    /// Proves to the sensor that we are the paired laptop.
    pub(crate) private_key: SecretKey,
    /// The sensor's own key.
    pub(crate) sensor_key: PublicKey,
}

// Secrets must never reach a log.
impl fmt::Debug for Pairing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pairing(hidden)")
    }
}

impl Pairing {
    pub fn parse(data: &[u8], host: &HostIdentity) -> Result<Self> {
        Self::parse_signed_by(data, host, &SYNAPTICS)
    }

    /// `signer` is always Synaptics, except in tests with a made-up sensor.
    pub(crate) fn parse_signed_by(
        mut data: &[u8],
        host: &HostIdentity,
        signer: &[u8],
    ) -> Result<Self> {
        let (mut certificate, mut private_key, mut sensor_key) = (None, None, None);
        while !data.is_empty() {
            // [id u16] [size u16] [SHA-256 of the body] [body]
            let Some((&[i0, i1, s0, s1], rest)) = data.split_first_chunk::<4>() else {
                return Err(Error::Protocol("pairing data is cut off"));
            };
            let id = u16::from_le_bytes([i0, i1]);
            if id == BLOCK_END {
                break;
            }
            let size = usize::from(u16::from_le_bytes([s0, s1]));
            let Some((hash, rest)) = rest.split_first_chunk::<32>() else {
                return Err(Error::Protocol("pairing data is cut off"));
            };
            let Some((body, rest)) = rest.split_at_checked(size) else {
                return Err(Error::Protocol("pairing data is cut off"));
            };
            if Sha256::digest(body)[..] != hash[..] {
                return Err(Error::Protocol("pairing data is damaged"));
            }
            let repeated = match id {
                BLOCK_CERTIFICATE => certificate.replace(body.to_vec()).is_some(),
                BLOCK_PRIVATE_KEY => private_key.replace(open_private_key(body, host)?).is_some(),
                BLOCK_SENSOR_KEY => sensor_key
                    .replace(check_sensor_key(body, signer)?)
                    .is_some(),
                // 0, 1 and 2 are empty; 5 is the same on every sensor.
                _ => false,
            };
            if repeated {
                return Err(Error::Protocol("pairing data has the same block twice"));
            }
            data = rest;
        }
        match (certificate, private_key, sensor_key) {
            (Some(certificate), Some(private_key), Some(sensor_key)) => Ok(Pairing {
                certificate,
                private_key,
                sensor_key,
            }),
            _ => Err(Error::NotPaired),
        }
    }
}

/// Block 4: `02` [iv] [encrypted x, y, d] [MAC].
fn open_private_key(body: &[u8], host: &HostIdentity) -> Result<SecretKey> {
    const DAMAGED: Error = Error::Protocol("private key block has a wrong form");
    let key: Key = prf(&SECRET, b"GWK", &host.0);
    let mac_key: Key = prf(&*key, b"GWK_SIGN", &SIGN_SEED);

    // Its checksum was right, so another first byte is another format, not damage. Lenovo's Windows
    // driver has left format 1 with 326 bytes on a Yoga 720-15IKB. Only a new pairing helps.
    let sealed = match body.split_first() {
        Some((2, sealed)) => sealed,
        Some(_) => return Err(Error::OtherPairing),
        None => return Err(DAMAGED),
    };
    let (encrypted, mac) = sealed.split_last_chunk::<MAC>().ok_or(DAMAGED)?;
    if !mac_is_valid(&*mac_key, &[encrypted], mac) {
        return Err(Error::OtherPairing);
    }
    let plain = decrypt(&key, encrypted).ok_or(DAMAGED)?;
    // x, y and d of 32 bytes each, then padding. Only d is needed.
    let d = plain.get(0x40..0x60).ok_or(DAMAGED)?;
    let mut big_endian = Zeroizing::new([0; 32]);
    big_endian.copy_from_slice(d);
    big_endian.reverse();
    SecretKey::from_slice(&*big_endian).map_err(|_| DAMAGED)
}

/// Block 6: the sensor's public key, signed by Synaptics.
fn check_sensor_key(body: &[u8], signer: &[u8]) -> Result<PublicKey> {
    const DAMAGED: Error = Error::Protocol("sensor key block has a wrong form");
    let (key, rest) = body.split_at_checked(SIGNED_KEY).ok_or(DAMAGED)?;
    let (length, rest) = rest.split_first_chunk::<4>().ok_or(DAMAGED)?;
    let length = u32::from_le_bytes(*length) as usize;
    let signature = rest.get(..length).ok_or(DAMAGED)?;

    let signature = Signature::from_der(signature).map_err(|_| DAMAGED)?;
    VerifyingKey::from_sec1_bytes(signer)
        .and_then(|signer| signer.verify(key, &signature))
        .map_err(|_| Error::Protocol("the sensor's key is not signed by Synaptics"))?;

    let number = |at: usize| {
        let mut n = FieldBytes::default();
        n.copy_from_slice(&key[at..at + 32]);
        n.reverse(); // stored little-endian
        n
    };
    let point = Sec1Point::from_affine_coordinates(&number(0x08), &number(0x4c), false);
    PublicKey::from_sec1_bytes(point.as_bytes()).map_err(|_| DAMAGED)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// All values with this name from `tests/data/session.txt`, which holds only invented keys.
    pub fn bytes(name: &str) -> Vec<Vec<u8>> {
        include_str!("../tests/data/session.txt")
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter(|(n, _)| *n == name)
            .map(|(_, hex)| from_hex(hex))
            .collect()
    }

    pub fn from_hex(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    fn host() -> HostIdentity {
        let text = |name| String::from_utf8(bytes(name).remove(0)).unwrap();
        HostIdentity::new(&text("name"), &text("serial")).unwrap()
    }

    fn parse(data: &[u8]) -> Result<Pairing> {
        Pairing::parse_signed_by(data, &host(), &bytes("signer")[0])
    }

    /// The made-up pairing.
    pub fn vectors() -> Pairing {
        parse(&bytes("partition")[0]).unwrap()
    }

    #[test]
    fn another_laptop_is_refused() {
        let other = HostIdentity::new("Made-up Laptop", "TEST1235").unwrap();
        let result = Pairing::parse_signed_by(&bytes("partition")[0], &other, &bytes("signer")[0]);
        assert_eq!(result.err(), Some(Error::OtherPairing));
    }

    #[test]
    fn a_sensor_not_signed_by_synaptics_is_refused() {
        let error = Pairing::parse(&bytes("partition")[0], &host()).err();
        assert!(matches!(error, Some(Error::Protocol(e)) if e.contains("Synaptics")));
    }

    #[test]
    fn a_key_in_the_format_of_windows_means_other_pairing() {
        let result = open_private_key(&[1; 326], &host());
        assert_eq!(result.err(), Some(Error::OtherPairing));
    }

    #[test]
    fn missing_identity_is_an_error() {
        for (name, serial) in [("", "1"), ("a", ""), ("a", "\u{e9}")] {
            assert_eq!(
                HostIdentity::new(name, serial).err(),
                Some(Error::NoHostIdentity)
            );
        }
    }

    #[test]
    fn empty_or_cut_data_never_crashes() {
        let data = bytes("partition").remove(0);
        assert_eq!(parse(&[]).err(), Some(Error::NotPaired));
        assert_eq!(parse(&[0xff; 4096]).err(), Some(Error::NotPaired));
        // The seven blocks end here; what follows is only filler.
        let end = data.iter().rposition(|&b| b != 0xff).unwrap() + 1;
        for length in 0..end {
            assert!(parse(&data[..length]).is_err(), "{length}");
        }
        assert!(parse(&data[..end]).is_ok());
    }

    #[test]
    fn changed_data_is_noticed() {
        let data = bytes("partition").remove(0);
        let end = data.iter().rposition(|&b| b != 0xff).unwrap() + 1;
        for at in 0..end {
            let mut bad = data.clone();
            bad[at] ^= 1;
            // A changed id of a block that is not used is harmless; everything else is an error.
            if let Ok(pairing) = parse(&bad) {
                let good = vectors();
                assert!(pairing.certificate == good.certificate, "byte {at}");
                assert!(pairing.private_key == good.private_key, "byte {at}");
                assert!(pairing.sensor_key == good.sensor_key, "byte {at}");
            }
        }
    }

    /// Developer check with a private recording: FP0081_PAIRING holds the answer to
    /// `ReadPairing` as hex, FP0081_NAME and FP0081_SERIAL the laptop it was paired with.
    #[test]
    #[ignore = "needs a recorded answer in the environment"]
    fn recorded_pairing() {
        let get = |name| std::env::var(name).unwrap();
        let reply = from_hex(&get("FP0081_PAIRING"));
        let host = HostIdentity::new(&get("FP0081_NAME"), &get("FP0081_SERIAL")).unwrap();
        let pairing = Pairing::parse(crate::reply::flash_data(&reply).unwrap(), &host).unwrap();
        // Only checksums, to compare with Python.
        let show = |b: &[u8]| {
            Sha256::digest(b)[..6]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        };
        let parts: [String; 3] = [
            show(&pairing.certificate),
            show(&pairing.private_key.to_bytes()),
            show(&pairing.sensor_key.to_sec1_bytes()),
        ];
        println!("CHECK {}", parts.join(" "));
    }
}
