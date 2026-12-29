//! The encrypted connection to the sensor.
//!
//! It looks like TLS 1.2 but differs in several places, so a normal TLS library cannot be used.
//! The differences are marked with "Not standard". Two round trips open a session:
//!
//!   we:     Hello
//!   sensor: Hello, "send me your certificate", done
//!   we:     certificate, one-time key, signature, then encrypted: Finished
//!   sensor: encrypted: Finished
//!
//! After that every command and answer is encrypted and carries a MAC, so it cannot be read or
//! changed on the USB cable.

use std::fmt;

use getrandom::SysRng;
use p256::ecdh::diffie_hellman;
use p256::ecdsa::signature::hazmat::PrehashSigner;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::rand_core::{CryptoRng, UnwrapErr};
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::SecretKey;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::command::Command;
use crate::crypto::{decrypt, encrypt, mac, mac_is_valid, prf, Key, BLOCK, MAC};
use crate::error::{Error, Result};
use crate::pairing::Pairing;
use crate::usb::Transport;

/// Random numbers from the kernel. If it cannot give any, the program ends.
pub type OsRng = UnwrapErr<SysRng>;

const CHANGE_CIPHER: u8 = 0x14;
const HANDSHAKE: u8 = 0x16;
const DATA: u8 = 0x17;
const VERSION: [u8; 2] = [3, 3];
/// Comes before every handshake message we send.
const HANDSHAKE_COMMAND: [u8; 4] = [0x44, 0, 0, 0];

/// Bytes that may be sent to the sensor. The field is private: other modules can only get a
/// packet from a `Command` or from an open `Session`, never from bytes of their own.
pub struct Packet(Vec<u8>);

impl Packet {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

/// An unencrypted command.
impl From<Command> for Packet {
    fn from(command: Command) -> Self {
        Packet(command.bytes().to_vec())
    }
}

/// Keys for one direction.
struct Direction {
    mac_key: Key,
    key: Key,
}

impl Direction {
    /// Encrypts one record: [iv] encrypted([data] [MAC] [padding]).
    fn seal(&self, kind: u8, data: &[u8], rng: &mut impl CryptoRng) -> Vec<u8> {
        let mut plain = data.to_vec();
        plain.extend(mac(&*self.mac_key, &[&mac_header(kind, data), data]));
        // 1 to 16 bytes of padding, each holding the count minus one.
        let padding = BLOCK - plain.len() % BLOCK;
        plain.resize(plain.len() + padding, padding as u8 - 1);

        let mut iv = [0; BLOCK];
        rng.fill_bytes(&mut iv);
        encrypt(&self.key, &iv, &mut plain);
        record(kind, &[&iv, &plain])
    }

    /// Checks and decrypts the content of one record.
    fn open(&self, kind: u8, content: &[u8]) -> Result<Vec<u8>> {
        const BAD: Error = Error::Protocol("an encrypted answer is damaged");
        let plain = decrypt(&self.key, content).ok_or(BAD)?;
        let last = *plain.last().ok_or(BAD)?;
        let end = plain.len().checked_sub(usize::from(last) + 1).ok_or(BAD)?;
        let (rest, padding) = plain.split_at(end);
        let (data, mac) = rest.split_last_chunk::<MAC>().ok_or(BAD)?;
        let valid = mac_is_valid(&*self.mac_key, &[&mac_header(kind, data), data], mac);
        if !valid || padding.iter().any(|&p| p != last) {
            return Err(BAD);
        }
        Ok(data.to_vec())
    }
}

/// Not standard: real TLS also counts the records here.
fn mac_header(kind: u8, data: &[u8]) -> [u8; 5] {
    let [a, b] = (data.len() as u16).to_be_bytes();
    [kind, VERSION[0], VERSION[1], a, b]
}

/// [kind] [version] [size u16] [content]
fn record(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let content = parts.concat();
    let size = u16::try_from(content.len()).expect("our commands are much smaller than 64 KiB");
    [&[kind], &VERSION[..], &size.to_be_bytes(), &content].concat()
}

/// Splits an answer into its records.
fn records(mut reply: &[u8]) -> Result<Vec<(u8, &[u8])>> {
    // Instead of a record, the sensor may answer with an unencrypted status.
    if let &[a, b] = reply {
        return Err(match u16::from_le_bytes([a, b]) {
            0 => Error::Protocol("the answer is not encrypted"),
            status => Error::Status(status),
        });
    }
    const CUT: Error = Error::Protocol("an encrypted answer is cut off");
    let mut found = Vec::new();
    while !reply.is_empty() {
        let (&[kind, v0, v1, s0, s1], rest) = reply.split_first_chunk::<5>().ok_or(CUT)?;
        if [v0, v1] != VERSION {
            return Err(Error::Protocol("an encrypted answer has a wrong version"));
        }
        let size = usize::from(u16::from_be_bytes([s0, s1]));
        let (content, rest) = rest.split_at_checked(size).ok_or(CUT)?;
        found.push((kind, content));
        reply = rest;
    }
    Ok(found)
}

/// One handshake message: [kind] [size u24] [body]
fn message(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let [_, a, b, c] = (body.len() as u32).to_be_bytes();
    [&[kind, a, b, c], &body[..]].concat()
}

/// A new random key for one session. Almost every 32 bytes are a valid one; if not, take the next.
fn new_key(rng: &mut impl CryptoRng) -> SecretKey {
    let mut bytes = Zeroizing::new([0; 32]);
    loop {
        rng.fill_bytes(&mut *bytes);
        if let Ok(key) = SecretKey::from_slice(&*bytes) {
            return key;
        }
    }
}

/// An open encrypted connection. `R` makes the random numbers: `OsRng`, except in tests.
pub struct Session<R> {
    ours: Direction,
    sensors: Direction,
    rng: R,
}

impl<R> fmt::Debug for Session<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Session(hidden)")
    }
}

impl<R: CryptoRng> Session<R> {
    /// Does the handshake.
    pub fn open(sensor: &mut impl Transport, pairing: &Pairing, mut rng: R) -> Result<Self> {
        // The running hash of all handshake messages. Both sides prove at the end that they saw
        // the same ones.
        let mut seen = Sha256::new();

        // 1. Say hello.
        let mut client_random = [0; 32];
        rng.fill_bytes(&mut client_random);
        let hello = client_hello(&client_random);
        seen.update(&hello);
        let reply = sensor.exchange(&handshake_packet(&[&record(HANDSHAKE, &[&hello])]))?;

        // 2. Read the sensor's hello.
        let &[(HANDSHAKE, hello)] = &records(&reply)?[..] else {
            return Err(Error::Protocol("unexpected answer to the hello"));
        };
        let server_random = parse_server_hello(hello)?;
        seen.update(hello);

        // 3. Make a one-time key. Together with the sensor's key it gives a secret that only the
        // two of us know, and from that come the four session keys.
        let one_time = new_key(&mut rng);
        let shared = diffie_hellman(one_time.to_nonzero_scalar(), pairing.sensor_key.as_affine());
        let randoms = [client_random, server_random].concat();
        let master: Zeroizing<[u8; 48]> =
            prf(shared.raw_secret_bytes(), b"master secret", &randoms);
        let keys: Zeroizing<[u8; 128]> = prf(&*master, b"key expansion", &randoms);
        let key = |n: usize| {
            let mut key = Key::default();
            key.copy_from_slice(&keys[n * 32..][..32]);
            key
        };
        let ours = Direction {
            mac_key: key(0),
            key: key(2),
        };
        let sensors = Direction {
            mac_key: key(1),
            key: key(3),
        };

        // 4. Prove who we are: certificate, one-time key, signature over everything so far.
        let mut proof = certificate_message(&pairing.certificate);
        // Always 65 bytes: 04, x, y. (Python drops zeros at the start of x or y.)
        let point = one_time.public_key().to_sec1_point(false);
        proof.extend(message(0x10, &[point.as_bytes()]));
        seen.update(&proof);
        let signature: Signature = SigningKey::from(&pairing.private_key)
            .sign_prehash(&seen.clone().finalize())
            .map_err(|_| Error::Protocol("signing failed"))?;
        let signature = message(0x0f, &[signature.to_der().as_bytes()]);
        seen.update(&signature);
        proof.extend(signature);

        let seen = seen.finalize();
        let finished = |label: &[u8]| {
            let check: Zeroizing<[u8; 12]> = prf(&*master, label, &seen);
            message(0x14, &[&*check])
        };
        let reply = sensor.exchange(&handshake_packet(&[
            &record(HANDSHAKE, &[&proof]),
            &record(CHANGE_CIPHER, &[&[1]]),
            &ours.seal(HANDSHAKE, &finished(b"client finished"), &mut rng),
        ]))?;

        // 5. Check the sensor's proof.
        let &[(CHANGE_CIPHER, [1]), (HANDSHAKE, proof)] = &records(&reply)?[..] else {
            return Err(Error::Protocol("unexpected end of the handshake"));
        };
        // Not standard: in real TLS the sensor's hash would include our Finished message.
        if sensors.open(HANDSHAKE, proof)? != finished(b"server finished") {
            return Err(Error::Protocol("the sensor failed the final check"));
        }
        Ok(Session { ours, sensors, rng })
    }

    /// Sends one command and returns the answer, both encrypted.
    pub fn exchange(&mut self, sensor: &mut impl Transport, command: Command) -> Result<Vec<u8>> {
        let packet = Packet(self.ours.seal(DATA, command.bytes(), &mut self.rng));
        let reply = sensor.exchange(&packet)?;
        let mut answer = Vec::new();
        for (kind, content) in records(&reply)? {
            if kind != DATA {
                return Err(Error::Protocol("unexpected kind of encrypted answer"));
            }
            answer.extend(self.sensors.open(DATA, content)?);
        }
        // Every real answer has at least a status. Without this check, an answer that proves
        // nothing (no encrypted part at all) would be passed on.
        if answer.is_empty() {
            return Err(Error::Protocol("empty answer"));
        }
        Ok(answer)
    }
}

fn handshake_packet(records: &[&[u8]]) -> Packet {
    Packet([&HANDSHAKE_COMMAND, &records.concat()[..]].concat())
}

fn client_hello(random: &[u8; 32]) -> Vec<u8> {
    message(
        0x01,
        &[
            &VERSION,
            random,
            &[7, 0, 0, 0, 0, 0, 0, 0],             // session id: 7 zeros
            &[0, 6, 0xc0, 0x05, 0, 0x3d, 0, 0x8d], // three cipher suites; c005 gets chosen
            &[0],                                  // no compression
            // Not standard: the extensions are 12 bytes long, but the sensor expects 10 here.
            &[0, 10],
            &[0, 0x04, 0, 2, 0, 0x17],
            &[0, 0x0b, 0, 2, 1, 0],
        ],
    )
}

/// Checks the sensor's three messages and returns its random number.
fn parse_server_hello(content: &[u8]) -> Result<[u8; 32]> {
    const WRONG: Error = Error::Protocol("the sensor's hello has a wrong form");
    // Hello: 45 bytes. Then: certificate wanted (ECDSA with SHA-256, any issuer). Then: done.
    let content = content.strip_prefix(&[0x02, 0, 0, 45]).ok_or(WRONG)?;
    let (hello, rest) = content.split_at_checked(45).ok_or(WRONG)?;
    if rest != [0x0d, 0, 0, 4, 0x01, 0x40, 0, 0, 0x0e, 0, 0, 0] {
        return Err(WRONG);
    }
    let hello = hello.strip_prefix(&VERSION).ok_or(WRONG)?;
    let (random, hello) = hello.split_first_chunk::<32>().ok_or(WRONG)?;
    // [7] [session id, 7 bytes] [cipher suite c005] [no compression]
    if hello[0] != 7 || hello[8..] != [0xc0, 0x05, 0] {
        return Err(WRONG);
    }
    Ok(*random)
}

fn certificate_message(certificate: &[u8]) -> Vec<u8> {
    // Not standard: both sizes leave out the two bytes `ac 16`, whose meaning is unknown.
    let [_, a, b, c] = (certificate.len() as u32).to_be_bytes();
    message(0x0b, &[&[a, b, c, a, b, c, 0xac, 0x16], certificate])
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use std::convert::Infallible;

    use p256::elliptic_curve::rand_core::{TryCryptoRng, TryRng};

    use super::*;
    use crate::pairing::tests::{bytes, vectors};

    /// Hands out the same "random" bytes that Python used.
    struct Fixed(VecDeque<u8>);

    impl TryRng for Fixed {
        type Error = Infallible;
        fn try_next_u32(&mut self) -> std::result::Result<u32, Infallible> {
            unimplemented!()
        }
        fn try_next_u64(&mut self) -> std::result::Result<u64, Infallible> {
            unimplemented!()
        }
        fn try_fill_bytes(&mut self, out: &mut [u8]) -> std::result::Result<(), Infallible> {
            out.fill_with(|| self.0.pop_front().expect("more random bytes than Python"));
            Ok(())
        }
    }
    impl TryCryptoRng for Fixed {}

    /// Plays back the recorded answers, and checks that we send what Python sent.
    struct Playback(VecDeque<(Vec<u8>, Vec<u8>)>);

    impl Transport for Playback {
        fn exchange(&mut self, packet: &Packet) -> Result<Vec<u8>> {
            let (sent, reply) = self.0.pop_front().expect("no more answers recorded");
            // Invented data, so showing where it differs is fine.
            let same = packet
                .bytes()
                .iter()
                .zip(&sent)
                .take_while(|(a, b)| a == b)
                .count();
            assert!(
                packet.bytes() == sent,
                "packet differs from Python at byte {same} ({} and {} bytes long)",
                packet.bytes().len(),
                sent.len()
            );
            Ok(reply)
        }
    }

    fn setup() -> (Playback, Pairing, Fixed) {
        let exchanges = bytes("send").into_iter().zip(bytes("reply")).collect();
        let random = bytes("random").remove(0).into();
        (Playback(exchanges), vectors(), Fixed(random))
    }

    /// Opens the session with one byte of answer `n` changed (`at` counts from the end if < 0).
    fn open_with(n: usize, change: impl Fn(&mut Vec<u8>)) -> Result<()> {
        let (mut sensor, pairing, rng) = setup();
        change(&mut sensor.0[n].1);
        Session::open(&mut sensor, &pairing, rng).map(|_| ())
    }

    #[test]
    fn sends_the_same_bytes_as_python() {
        let (mut sensor, pairing, rng) = setup();
        let mut session = Session::open(&mut sensor, &pairing, rng).unwrap();
        for (command, answer) in bytes("command").iter().zip(bytes("answer")) {
            let command = match command[..] {
                [0x01] => Command::RomInfo,
                _ => Command::FlashInfo,
            };
            assert!(session.exchange(&mut sensor, command).unwrap() == answer);
        }
        assert!(sensor.0.is_empty());
        assert!(session.rng.0.is_empty());
    }

    #[test]
    fn empty_answers_are_refused() {
        let (mut sensor, pairing, rng) = setup();
        let mut session = Session::open(&mut sensor, &pairing, rng).unwrap();
        sensor.0[0].1.clear();
        let first = match bytes("command")[0][..] {
            [0x01] => Command::RomInfo,
            _ => Command::FlashInfo,
        };
        let answer = session.exchange(&mut sensor, first);
        assert!(matches!(answer, Err(Error::Protocol("empty answer"))));
    }

    #[test]
    fn every_changed_byte_in_the_final_answer_is_noticed() {
        let length = setup().0 .0[1].1.len();
        for at in 0..length {
            assert!(open_with(1, |r| r[at] ^= 1).is_err(), "byte {at}");
        }
    }

    #[test]
    fn a_changed_hello_is_noticed() {
        // The random number starts at byte 11 and the session id at 44: a change there is noticed
        // only later, because the keys and the hash no longer fit. `Playback` cannot show that,
        // so those bytes are left out here.
        let length = setup().0 .0[0].1.len();
        for at in (0..11).chain([43]).chain(51..length) {
            assert!(open_with(0, |r| r[at] ^= 1).is_err(), "byte {at}");
        }
    }

    #[test]
    fn every_changed_byte_in_an_answer_is_noticed() {
        let (mut sensor, pairing, rng) = setup();
        let session = Session::open(&mut sensor, &pairing, rng).unwrap();
        let good = &sensor.0[3].1;
        assert!(session.sensors.open(DATA, &good[5..]).is_ok());
        for at in 5..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(session.sensors.open(DATA, &bad[5..]).is_err(), "byte {at}");
        }
        // The same answer under another record type must not be accepted either.
        assert!(session.sensors.open(HANDSHAKE, &good[5..]).is_err());
    }

    #[test]
    fn cut_answers_never_crash() {
        for n in 0..2 {
            for length in 0..setup().0 .0[n].1.len() {
                assert!(
                    open_with(n, |r| r.truncate(length)).is_err(),
                    "{n} {length}"
                );
            }
        }
    }

    #[test]
    fn unencrypted_status_is_reported() {
        assert_eq!(
            open_with(0, |r| *r = vec![0x15, 0x03]),
            Err(Error::Status(0x0315))
        );
        assert!(matches!(
            open_with(1, |r| *r = vec![0, 0]),
            Err(Error::Protocol(_))
        ));
    }

    #[test]
    fn printing_shows_no_secrets() {
        let (mut sensor, pairing, rng) = setup();
        assert_eq!(format!("{pairing:?}"), "Pairing(hidden)");
        let session = Session::open(&mut sensor, &pairing, rng).unwrap();
        assert_eq!(format!("{session:?}"), "Session(hidden)");
    }
}
