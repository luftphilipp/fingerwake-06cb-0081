//! Small helpers around the encryption libraries, used by `pairing` and `secure`.

use aes::cipher::block_padding::NoPadding;
use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

pub const BLOCK: usize = 16;
pub const MAC: usize = 32;

/// A secret key. Overwritten with zeros when it is no longer used.
pub type Key = Zeroizing<[u8; 32]>;

fn hmac(key: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes any key size");
    parts.iter().for_each(|p| mac.update(p));
    mac
}

/// A checksum that only someone with the key can make.
pub fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; MAC] {
    hmac(key, parts).finalize().into_bytes().into()
}

/// Checks a `mac` without revealing through timing where it differs.
pub fn mac_is_valid(key: &[u8], parts: &[&[u8]], expected: &[u8]) -> bool {
    hmac(key, parts).verify_slice(expected).is_ok()
}

/// The TLS 1.2 function that turns one secret into as many key bytes as needed.
pub fn prf<const N: usize>(secret: &[u8], label: &[u8], seed: &[u8]) -> Zeroizing<[u8; N]> {
    let mut out = Zeroizing::new([0; N]);
    let mut a = mac(secret, &[label, seed]);
    for chunk in out.chunks_mut(MAC) {
        chunk.copy_from_slice(&mac(secret, &[&a, label, seed])[..chunk.len()]);
        a = mac(secret, &[&a]);
    }
    out
}

/// AES-256-CBC. `data` must already be padded to whole blocks.
pub fn encrypt(key: &Key, iv: &[u8; BLOCK], data: &mut [u8]) {
    let length = data.len();
    cbc::Encryptor::<aes::Aes256>::new((&**key).into(), iv.into())
        .encrypt_padded::<NoPadding>(data, length)
        .expect("data is padded to whole blocks");
}

/// AES-256-CBC for `iv + data`. None if the size is not whole blocks or there is no data.
pub fn decrypt(key: &Key, iv_and_data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let (iv, data) = iv_and_data.split_first_chunk::<BLOCK>()?;
    if data.is_empty() {
        return None;
    }
    let mut out = Zeroizing::new(data.to_vec());
    cbc::Decryptor::<aes::Aes256>::new((&**key).into(), iv.into())
        .decrypt_padded::<NoPadding>(&mut out)
        .ok()?;
    Some(out)
}
