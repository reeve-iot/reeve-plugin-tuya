use aes::Aes128;
use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyInit, block_padding::NoPadding, block_padding::Pkcs7};
use aes_gcm::Aes128Gcm;
use aes_gcm::aead::{Aead, Payload};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::key::Key;

pub const NONCE: usize = 12;
pub const TAG: usize = 16;

pub fn seal_blocks(text: &[u8], key: &Key) -> Vec<u8> {
    ecb::Encryptor::<Aes128>::new(&key.0.into()).encrypt_padded_vec::<Pkcs7>(text)
}

pub fn open_blocks(data: &[u8], key: &Key) -> Option<Vec<u8>> {
    ecb::Decryptor::<Aes128>::new(&key.0.into()).decrypt_padded_vec::<Pkcs7>(data).ok()
}

pub fn seal_one_block(block: &[u8; 16], key: &Key) -> [u8; 16] {
    let sealed = ecb::Encryptor::<Aes128>::new(&key.0.into()).encrypt_padded_vec::<NoPadding>(block);
    sealed.try_into().expect("one block stays one block")
}

pub fn seal_with_tag(text: &[u8], header: &[u8], nonce: &[u8; NONCE], key: &Key) -> Vec<u8> {
    Aes128Gcm::new(&key.0.into())
        .encrypt(&(*nonce).into(), Payload { msg: text, aad: header })
        .expect("a message of the protocol is short enough for AES-GCM")
}

pub fn open_with_tag(data: &[u8], header: &[u8], nonce: &[u8; NONCE], key: &Key) -> Option<Vec<u8>> {
    Aes128Gcm::new(&key.0.into()).decrypt(&(*nonce).into(), Payload { msg: data, aad: header }).ok()
}

pub fn sign(message: &[u8], key: &Key) -> [u8; 32] {
    signer(message, key).finalize().into_bytes().into()
}

pub fn is_signed(message: &[u8], signature: &[u8], key: &Key) -> bool {
    signer(message, key).verify_slice(signature).is_ok()
}

pub fn random<const LENGTH: usize>() -> [u8; LENGTH] {
    let mut bytes = [0; LENGTH];
    getrandom::fill(&mut bytes).expect("the operating system provides random bytes");
    bytes
}

fn signer(message: &[u8], key: &Key) -> Hmac<Sha256> {
    Hmac::new_from_slice(&key.0).expect("HMAC takes a key of any length").chain_update(message)
}
