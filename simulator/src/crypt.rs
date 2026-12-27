use aes::Aes128;
use aes::cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes_gcm::Aes128Gcm;
use aes_gcm::aead::{AeadInOut, Nonce, Tag};
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub type Secret = [u8; 16];

pub fn encrypt_block(secret: &Secret, bytes: [u8; 16]) -> [u8; 16] {
    let mut block: Block<Aes128> = bytes.into();
    Aes128::new(secret.into()).encrypt_block(&mut block);
    block.into()
}

pub fn encrypt(secret: &Secret, plain: &[u8]) -> Vec<u8> {
    let filler = 16 - plain.len() % 16;
    let mut padded = plain.to_vec();
    padded.resize(plain.len() + filler, filler as u8);
    padded.as_chunks::<16>().0.iter().flat_map(|chunk| encrypt_block(secret, *chunk)).collect()
}

pub fn decrypt(secret: &Secret, sealed: &[u8]) -> Option<Vec<u8>> {
    let (chunks, []) = sealed.as_chunks::<16>() else { return None };
    let cipher = Aes128::new(secret.into());
    let mut plain = Vec::with_capacity(sealed.len());
    for chunk in chunks {
        let mut block: Block<Aes128> = (*chunk).into();
        cipher.decrypt_block(&mut block);
        plain.extend_from_slice(&block);
    }
    let filler = usize::from(*plain.last()?);
    let is_padded = (1..=16).contains(&filler) && plain.iter().rev().take(filler).all(|byte| usize::from(*byte) == filler);
    is_padded.then(|| plain[..plain.len() - filler].to_vec())
}

pub fn lock(secret: &Secret, nonce: &[u8; 12], extra: &[u8], plain: &[u8]) -> (Vec<u8>, [u8; 16]) {
    let mut sealed = plain.to_vec();
    let nonce: &Nonce<Aes128Gcm> = nonce.into();
    let tag = Aes128Gcm::new(secret.into()).encrypt_inout_detached(nonce, extra, sealed.as_mut_slice().into()).unwrap();
    (sealed, tag.into())
}

pub fn unlock(secret: &Secret, nonce: &[u8; 12], extra: &[u8], sealed: &[u8], tag: [u8; 16]) -> Option<Vec<u8>> {
    let mut plain = sealed.to_vec();
    let nonce: &Nonce<Aes128Gcm> = nonce.into();
    let tag: Tag<Aes128Gcm> = tag.into();
    Aes128Gcm::new(secret.into()).decrypt_inout_detached(nonce, extra, plain.as_mut_slice().into(), &tag).ok()?;
    Some(plain)
}

pub fn hash(secret: &Secret, bytes: &[u8]) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret).unwrap();
    mac.update(bytes);
    mac.finalize().into_bytes().to_vec()
}

pub fn dice<const COUNT: usize>() -> [u8; COUNT] {
    let mut bytes = [0; COUNT];
    getrandom::fill(&mut bytes).unwrap();
    bytes
}
