//! Pure-Rust X25519, AES-CBC/ECB, Letter Sealing V1/V2, and E2EE key unwrapping.
use crate::client::thrift::TStructExt;
use aes::{
    Aes128, Aes256,
    cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray},
};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, Payload},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const BASEPOINT: [u8; 32] = {
    let mut b = [0u8; 32];
    b[0] = 9;
    b
};

// Curve25519 field element in TweetNaCl's 16-limb signed representation (mod 2^255 - 19).
type Fe = [i64; 16];

const FE_0: Fe = [0; 16];
const FE_1: Fe = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const FE_121665: Fe = [0xdb41, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

fn car25519(o: &mut Fe) {
    for i in 0..16 {
        o[i] += 1 << 16;
        let c = o[i] >> 16;
        if i < 15 {
            o[i + 1] += c - 1;
        } else {
            o[0] += 38 * (c - 1);
        }
        o[i] -= c << 16;
    }
}

fn sel25519(p: &mut Fe, q: &mut Fe, b: i64) {
    let c = !(b - 1);
    for i in 0..16 {
        let t = c & (p[i] ^ q[i]);
        p[i] ^= t;
        q[i] ^= t;
    }
}

fn unpack25519(n: &[u8; 32]) -> Fe {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = i64::from(n[2 * i]) + (i64::from(n[2 * i + 1]) << 8);
    }
    o[15] &= 0x7fff;
    o
}

fn pack25519(mut t: Fe) -> [u8; 32] {
    car25519(&mut t);
    car25519(&mut t);
    car25519(&mut t);
    let mut m = [0i64; 16];
    for _ in 0..2 {
        m[0] = t[0] - 0xffed;
        for i in 1..15 {
            m[i] = t[i] - 0xffff - ((m[i - 1] >> 16) & 1);
            m[i - 1] &= 0xffff;
        }
        m[15] = t[15] - 0x7fff - ((m[14] >> 16) & 1);
        let b = (m[15] >> 16) & 1;
        m[14] &= 0xffff;
        sel25519(&mut t, &mut m, 1 - b);
    }
    let mut o = [0u8; 32];
    for i in 0..16 {
        o[2 * i] = (t[i] & 0xff) as u8;
        o[2 * i + 1] = ((t[i] >> 8) & 0xff) as u8;
    }
    o
}

fn fe_add(a: &Fe, b: &Fe) -> Fe {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = a[i] + b[i];
    }
    o
}

fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = a[i] - b[i];
    }
    o
}

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let mut t = [0i64; 31];
    for i in 0..16 {
        for j in 0..16 {
            t[i + j] += a[i] * b[j];
        }
    }
    for i in 0..15 {
        t[i] += 38 * t[i + 16];
    }
    let mut o = [0i64; 16];
    o.copy_from_slice(&t[..16]);
    car25519(&mut o);
    car25519(&mut o);
    o
}

fn fe_sq(a: &Fe) -> Fe {
    fe_mul(a, a)
}

fn fe_inv(i: &Fe) -> Fe {
    let mut c = *i;
    for a in (0..=253).rev() {
        c = fe_sq(&c);
        if a != 2 && a != 4 {
            c = fe_mul(&c, i);
        }
    }
    c
}

fn montgomery_ladder(scalar: &[u8; 32], public: &[u8; 32]) -> [u8; 32] {
    let x = unpack25519(public);
    let mut a = FE_1;
    let mut b = x;
    let mut c = FE_0;
    let mut d = FE_1;

    for i in (0..=254).rev() {
        let r = i64::from((scalar[i >> 3] >> (i & 7)) & 1);
        sel25519(&mut a, &mut b, r);
        sel25519(&mut c, &mut d, r);
        let e = fe_add(&a, &c);
        let mut t_a = fe_sub(&a, &c);
        let mut t_c = fe_add(&b, &d);
        let t_b = fe_sub(&b, &d);
        let t_d = fe_sq(&e);
        let t_f = fe_sq(&t_a);
        t_a = fe_mul(&t_c, &t_a);
        t_c = fe_mul(&t_b, &e);
        let new_e = fe_add(&t_a, &t_c);
        let new_a = fe_sub(&t_a, &t_c);
        let new_b = fe_sq(&new_a);
        let new_c = fe_sub(&t_d, &t_f);
        let out_a = fe_mul(&t_d, &t_f);
        let out_c = fe_mul(&fe_add(&t_d, &fe_mul(&new_c, &FE_121665)), &new_c);
        let out_b = fe_sq(&new_e);
        let out_d = fe_mul(&new_b, &x);
        a = out_a;
        b = out_b;
        c = out_c;
        d = out_d;
        sel25519(&mut a, &mut b, r);
        sel25519(&mut c, &mut d, r);
    }

    pack25519(fe_mul(&a, &fe_inv(&c)))
}

/// Montgomery ladder over all 256 bits of `scalar` (matches LINE app group-key ECDH).
fn montgomery_ladder_unclamped(scalar: &[u8; 32], public: &[u8; 32]) -> [u8; 32] {
    let x = unpack25519(public);
    let mut x2 = FE_1;
    let mut z2 = FE_0;
    let mut x3 = x;
    let mut z3 = FE_1;
    let mut swap = 0i64;

    for i in (0..=255).rev() {
        let bit = i64::from((scalar[i >> 3] >> (i & 7)) & 1);
        swap ^= bit;
        sel25519(&mut x2, &mut x3, swap);
        sel25519(&mut z2, &mut z3, swap);
        swap = bit;

        let a = fe_add(&x2, &z2);
        let aa = fe_sq(&a);
        let b = fe_sub(&x2, &z2);
        let bb = fe_sq(&b);
        let e = fe_sub(&aa, &bb);
        let c = fe_add(&x3, &z3);
        let d = fe_sub(&x3, &z3);
        let da = fe_mul(&d, &a);
        let cb = fe_mul(&c, &b);
        x3 = fe_sq(&fe_add(&da, &cb));
        z3 = fe_mul(&x, &fe_sq(&fe_sub(&da, &cb)));
        x2 = fe_mul(&aa, &bb);
        z2 = fe_mul(&e, &fe_add(&aa, &fe_mul(&FE_121665, &e)));
    }
    sel25519(&mut x2, &mut x3, swap);
    sel25519(&mut z2, &mut z3, swap);

    pack25519(fe_mul(&x2, &fe_inv(&z2)))
}

pub fn clamp_x25519(key: &mut [u8; 32]) {
    key[0] &= 248;
    key[31] &= 127;
    key[31] |= 64;
}

pub fn is_clamped_x25519(key: &[u8; 32]) -> bool {
    (key[0] & 7) == 0 && (key[31] & 192) == 64
}

pub fn x25519(private: &[u8; 32], public: &[u8; 32]) -> [u8; 32] {
    let mut scalar = *private;
    clamp_x25519(&mut scalar);
    montgomery_ladder(&scalar, public)
}

pub fn x25519_unclamped(private: &[u8; 32], public: &[u8; 32]) -> [u8; 32] {
    montgomery_ladder_unclamped(private, public)
}

pub fn x25519_base(private: &[u8; 32]) -> [u8; 32] {
    x25519(private, &BASEPOINT)
}

pub fn generate_x25519_keypair() -> Result<([u8; 32], [u8; 32])> {
    let mut private = [0u8; 32];
    crate::fill_random(&mut private)?;
    clamp_x25519(&mut private);
    let public = x25519_base(&private);
    Ok((private, public))
}

pub fn ecdh_direct(private: &[u8; 32], public: &[u8; 32]) -> [u8; 32] {
    x25519(private, public)
}

pub fn ecdh_group(group_private: &[u8; 32], public: &[u8; 32]) -> [u8; 32] {
    if is_clamped_x25519(group_private) {
        x25519(group_private, public)
    } else {
        x25519_unclamped(group_private, public)
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn pkcs7_pad(data: &[u8]) -> Vec<u8> {
    let pad = 16 - (data.len() % 16);
    let mut out = Vec::with_capacity(data.len() + pad);
    out.extend_from_slice(data);
    out.resize(data.len() + pad, pad as u8);
    out
}

fn pkcs7_unpad(data: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        !data.is_empty() && data.len().is_multiple_of(16),
        "invalid padded block length"
    );
    let pad = *data.last().unwrap() as usize;
    let mut bad = u8::from(pad == 0 || pad > 16 || pad > data.len());
    let start = data.len().saturating_sub(pad.min(16));
    for (i, &b) in data[data.len() - 16..].iter().enumerate() {
        let idx = data.len() - 16 + i;
        if idx >= start {
            bad |= b ^ (pad as u8);
        }
    }
    ensure!(bad == 0, "invalid PKCS#7 padding");
    Ok(data[..data.len() - pad].to_vec())
}

fn cbc_encrypt_with<C: BlockEncrypt>(cipher: &C, iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let mut buf = pkcs7_pad(plaintext);
    let mut prev = *iv;
    for chunk in buf.as_chunks_mut::<16>().0 {
        for (b, &p) in chunk.iter_mut().zip(prev.iter()) {
            *b ^= p;
        }
        cipher.encrypt_block(GenericArray::from_mut_slice(chunk));
        prev = *chunk;
    }
    buf
}

fn cbc_decrypt_raw_with<C: BlockDecrypt>(
    cipher: &C,
    iv: &[u8; 16],
    ciphertext: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        !ciphertext.is_empty() && ciphertext.len().is_multiple_of(16),
        "invalid AES-CBC ciphertext length"
    );
    let mut out = ciphertext.to_vec();
    let mut prev = *iv;
    for chunk in out.as_chunks_mut::<16>().0 {
        let next_prev = *chunk;
        cipher.decrypt_block(GenericArray::from_mut_slice(chunk));
        for (b, &p) in chunk.iter_mut().zip(prev.iter()) {
            *b ^= p;
        }
        prev = next_prev;
    }
    Ok(out)
}

pub fn aes256_cbc_encrypt_pkcs7(key: &[u8; 32], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let cipher = Aes256::new_from_slice(key).expect("32-byte key");
    cbc_encrypt_with(&cipher, iv, plaintext)
}

pub fn aes256_cbc_decrypt_raw(key: &[u8; 32], iv: &[u8; 16], ciphertext: &[u8]) -> Result<Vec<u8>> {
    let cipher = Aes256::new_from_slice(key).expect("32-byte key");
    cbc_decrypt_raw_with(&cipher, iv, ciphertext)
}

pub fn aes256_cbc_decrypt_pkcs7(
    key: &[u8; 32],
    iv: &[u8; 16],
    ciphertext: &[u8],
) -> Result<Vec<u8>> {
    let raw = aes256_cbc_decrypt_raw(key, iv, ciphertext)?;
    pkcs7_unpad(&raw)
}

pub fn aes256_ecb_encrypt_block(key: &[u8; 32], block: &[u8; 16]) -> [u8; 16] {
    let cipher = Aes256::new_from_slice(key).expect("32-byte key");
    let mut out = *block;
    cipher.encrypt_block(GenericArray::from_mut_slice(&mut out));
    out
}

pub(crate) fn aes128_cbc_encrypt_pkcs7(key: &[u8; 16], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let cipher = Aes128::new_from_slice(key).expect("16-byte key");
    cbc_encrypt_with(&cipher, iv, plaintext)
}

pub(crate) fn aes128_cbc_decrypt_pkcs7(
    key: &[u8; 16],
    iv: &[u8; 16],
    ciphertext: &[u8],
) -> Result<Vec<u8>> {
    let cipher = Aes128::new_from_slice(key).expect("16-byte key");
    let raw = cbc_decrypt_raw_with(&cipher, iv, ciphertext)?;
    pkcs7_unpad(&raw)
}

pub fn sha256_concat(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

pub fn xor_fold_16(digest: &[u8; 32]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = digest[i] ^ digest[i + 16];
    }
    out
}

pub fn encrypt_v1(shared: &[u8; 32], salt: &[u8; 8], plaintext: &[u8]) -> (Vec<u8>, [u8; 16]) {
    let key = sha256_concat(&[shared, salt, b"Key"]);
    let iv = xor_fold_16(&sha256_concat(&[shared, salt, b"IV"]));
    let enc = aes256_cbc_encrypt_pkcs7(&key, &iv, plaintext);
    let digest = sha256_concat(&[&enc]);
    let mac = aes256_ecb_encrypt_block(&key, &xor_fold_16(&digest));
    (enc, mac)
}

pub fn decrypt_v1(
    shared: &[u8; 32],
    salt: &[u8; 8],
    enc_data: &[u8],
    mac: &[u8; 16],
) -> Result<Vec<u8>> {
    let key = sha256_concat(&[shared, salt, b"Key"]);
    let iv = xor_fold_16(&sha256_concat(&[shared, salt, b"IV"]));
    let digest = sha256_concat(&[enc_data]);
    let expected = aes256_ecb_encrypt_block(&key, &xor_fold_16(&digest));
    ensure!(ct_eq(&expected, mac), "Letter Sealing V1 MAC mismatch");
    aes256_cbc_decrypt_pkcs7(&key, &iv, enc_data)
}

pub fn aad_v2(
    to: &str,
    from: &str,
    sender_key_id: u32,
    receiver_key_id: u32,
    spec_version: u32,
    content_type: u32,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(to.len() + from.len() + 16);
    aad.extend_from_slice(to.as_bytes());
    aad.extend_from_slice(from.as_bytes());
    aad.extend_from_slice(&sender_key_id.to_be_bytes());
    aad.extend_from_slice(&receiver_key_id.to_be_bytes());
    aad.extend_from_slice(&spec_version.to_be_bytes());
    aad.extend_from_slice(&content_type.to_be_bytes());
    aad
}

pub fn encrypt_v2(
    shared: &[u8; 32],
    salt: &[u8; 16],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let key = sha256_concat(&[shared, salt, b"Key"]);
    let cipher = Aes256Gcm::new_from_slice(&key).expect("32-byte key");
    cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("Letter Sealing V2 encryption failed"))
}

pub fn decrypt_v2(
    shared: &[u8; 32],
    salt: &[u8; 16],
    nonce: &[u8; 12],
    aad: &[u8],
    ciphertext_and_tag: &[u8],
) -> Result<Vec<u8>> {
    ensure!(ciphertext_and_tag.len() >= 16, "short V2 ciphertext");
    let key = sha256_concat(&[shared, salt, b"Key"]);
    let cipher = Aes256Gcm::new_from_slice(&key).expect("32-byte key");
    cipher
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ciphertext_and_tag,
                aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("Letter Sealing V2 authentication failure"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnwrappedKey {
    pub version: u32,
    pub key_id: u64,
    pub public_key: [u8; 32],
    pub private_key: [u8; 32],
}

pub fn unwrap_keychain(
    my_private: &[u8; 32],
    peer_public: &[u8; 32],
    encrypted_keychain: &[u8],
) -> Result<Vec<UnwrappedKey>> {
    let shared = x25519(my_private, peer_public);
    let aes_key = sha256_concat(&[&shared, b"Key"]);
    let aes_iv = xor_fold_16(&sha256_concat(&[&shared, b"IV"]));
    let raw = aes256_cbc_decrypt_raw(&aes_key, &aes_iv, encrypted_keychain)?;
    let root = crate::client::thrift::read_struct_prefix(&raw).context("decode E2EEKeyChain")?;
    let entries = root
        .list_field(1)
        .context("E2EEKeyChain missing keychain list")?;
    ensure!(
        (1..=64).contains(&entries.len()),
        "unexpected keychain size {}",
        entries.len()
    );
    let mut keys = Vec::with_capacity(entries.len());
    let mut seen = BTreeSet::new();
    for entry in entries {
        let s = entry.as_struct().context("E2EEKeyChain entry not struct")?;
        let version = s.i32_field(1).unwrap_or(1) as u32;
        let key_id_i32 = s.i32_field(2).context("E2EEKey missing keyId")?;
        ensure!(seen.insert(key_id_i32), "duplicate keyId in keychain");
        let pub_bytes = s.bytes_field(4).context("E2EEKey missing publicKey")?;
        let priv_bytes = s.bytes_field(5).context("E2EEKey missing privateKey")?;
        let public_key: [u8; 32] = pub_bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid E2EE public key length"))?;
        let private_key: [u8; 32] = priv_bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid E2EE private key length"))?;
        ensure!(
            ct_eq(&x25519_base(&private_key), &public_key),
            "E2EE keychain keypair mismatch"
        );
        keys.push(UnwrappedKey {
            version,
            key_id: u64::from(key_id_i32 as u32),
            public_key,
            private_key,
        });
    }
    Ok(keys)
}

pub fn unwrap_group_shared_key(
    my_private: &[u8; 32],
    creator_public: &[u8; 32],
    encrypted_shared_key: &[u8],
) -> Result<[u8; 32]> {
    let shared = x25519(my_private, creator_public);
    let aes_key = sha256_concat(&[&shared, b"Key"]);
    let aes_iv = xor_fold_16(&sha256_concat(&[&shared, b"IV"]));
    let plain = aes256_cbc_decrypt_pkcs7(&aes_key, &aes_iv, encrypted_shared_key)?;
    plain
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid group shared key length"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::thrift;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::Value;

    fn hex_32(s: &str) -> [u8; 32] {
        assert_eq!(s.len(), 64);
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn rfc7748_x25519_vectors() {
        // RFC 7748 Section 5.2 / 6.1
        let s1 = hex_32("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
        let u1 = hex_32("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
        let o1 = hex_32("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552");
        assert_eq!(x25519(&s1, &u1), o1);

        let s2 = hex_32("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d");
        let u2 = hex_32("e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493");
        let o2 = hex_32("95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957");
        assert_eq!(x25519(&s2, &u2), o2);

        // RFC 7748 Section 6.1 Diffie-Hellman
        let alice_priv = hex_32("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let alice_pub = hex_32("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let bob_priv = hex_32("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let bob_pub = hex_32("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let shared = hex_32("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        assert_eq!(x25519_base(&alice_priv), alice_pub);
        assert_eq!(x25519_base(&bob_priv), bob_pub);
        assert_eq!(x25519(&alice_priv, &bob_pub), shared);
        assert_eq!(x25519(&bob_priv, &alice_pub), shared);
    }

    #[test]
    fn letter_sealing_v1_and_v2_match_go_fixture() -> Result<()> {
        let fixture: Value =
            serde_json::from_str(include_str!("../../fixtures/letter-sealing-v2.json"))?;
        let shared: [u8; 32] = STANDARD
            .decode(fixture["shared_secret"].as_str().unwrap())?
            .try_into()
            .unwrap();
        let plaintext = fixture["plaintext"].as_str().unwrap().as_bytes();

        // Verify peer public key derivation from fixed private key 1..=32.
        let mut peer_priv = [0u8; 32];
        for (i, b) in peer_priv.iter_mut().enumerate() {
            *b = (i + 1) as u8;
        }
        let expected_peer_pub = STANDARD.decode(fixture["peer_public_key"].as_str().unwrap())?;
        assert_eq!(x25519_base(&peer_priv).as_slice(), expected_peer_pub);
        let pub_key: [u8; 32] = STANDARD
            .decode(fixture["public_key"].as_str().unwrap())?
            .try_into()
            .unwrap();
        assert_eq!(x25519(&peer_priv, &pub_key), shared);

        // V1 exact byte match + roundtrip + tamper rejection.
        let ct_v1 = STANDARD.decode(fixture["ciphertext_v1"].as_str().unwrap())?;
        let salt1: [u8; 8] = ct_v1[..8].try_into().unwrap();
        let enc1 = &ct_v1[8..ct_v1.len() - 16];
        let mac1: [u8; 16] = ct_v1[ct_v1.len() - 16..].try_into().unwrap();
        assert_eq!(decrypt_v1(&shared, &salt1, enc1, &mac1)?, plaintext);
        let (re_enc1, re_mac1) = encrypt_v1(&shared, &salt1, plaintext);
        assert_eq!(re_enc1, enc1);
        assert_eq!(re_mac1, mac1);
        let mut bad_mac = mac1;
        bad_mac[0] ^= 1;
        assert!(decrypt_v1(&shared, &salt1, enc1, &bad_mac).is_err());

        // V2 exact byte match + roundtrip + tamper/AAD rejection.
        let ct_v2 = STANDARD.decode(fixture["ciphertext"].as_str().unwrap())?;
        let salt2: [u8; 16] = ct_v2[..16].try_into().unwrap();
        let nonce2: [u8; 12] = ct_v2[16..28].try_into().unwrap();
        let body2 = &ct_v2[28..];
        let aad = aad_v2(
            fixture["to"].as_str().unwrap(),
            fixture["from"].as_str().unwrap(),
            42,
            99,
            2,
            0,
        );
        assert_eq!(
            decrypt_v2(&shared, &salt2, &nonce2, &aad, body2)?,
            plaintext
        );
        assert_eq!(
            encrypt_v2(&shared, &salt2, &nonce2, &aad, plaintext)?,
            body2
        );

        let mut bad_body = body2.to_vec();
        *bad_body.last_mut().unwrap() ^= 1;
        assert!(decrypt_v2(&shared, &salt2, &nonce2, &aad, &bad_body).is_err());
        let bad_aad = aad_v2(
            fixture["to"].as_str().unwrap(),
            fixture["from"].as_str().unwrap(),
            43,
            99,
            2,
            0,
        );
        assert!(decrypt_v2(&shared, &salt2, &nonce2, &bad_aad, body2).is_err());
        Ok(())
    }

    #[test]
    fn keychain_and_group_key_unwrap_roundtrip() -> Result<()> {
        let (eph_priv, eph_pub) = generate_x25519_keypair()?;
        let (phone_priv, phone_pub) = generate_x25519_keypair()?;
        let (acct_priv, acct_pub) = generate_x25519_keypair()?;
        let (group_priv, _) = generate_x25519_keypair()?;

        // Encode E2EEKeyChain { 1: [ { 1: 1, 2: 77, 4: acct_pub, 5: acct_priv } ] }
        let mut entry = thrift::TStruct::new();
        entry.insert(1, thrift::TValue::I32(1));
        entry.insert(2, thrift::TValue::I32(77));
        entry.insert(4, thrift::TValue::Bytes(acct_pub.to_vec()));
        entry.insert(5, thrift::TValue::Bytes(acct_priv.to_vec()));
        let mut chain = thrift::TStruct::new();
        chain.insert(
            1,
            thrift::TValue::List(
                thrift::WireType::Struct,
                vec![thrift::TValue::Struct(entry)],
            ),
        );
        let chain_bytes = thrift::write_struct(&chain);

        let shared = x25519(&phone_priv, &eph_pub);
        let aes_key = sha256_concat(&[&shared, b"Key"]);
        let aes_iv = xor_fold_16(&sha256_concat(&[&shared, b"IV"]));
        let wrapped_chain = aes256_cbc_encrypt_pkcs7(&aes_key, &aes_iv, &chain_bytes);
        let unwrapped = unwrap_keychain(&eph_priv, &phone_pub, &wrapped_chain)?;
        assert_eq!(unwrapped.len(), 1);
        assert_eq!(unwrapped[0].key_id, 77);
        assert_eq!(unwrapped[0].public_key, acct_pub);
        assert_eq!(unwrapped[0].private_key, acct_priv);

        // Group shared key roundtrip.
        let wrapped_group = aes256_cbc_encrypt_pkcs7(&aes_key, &aes_iv, &group_priv);
        assert_eq!(
            unwrap_group_shared_key(&eph_priv, &phone_pub, &wrapped_group)?,
            group_priv
        );
        Ok(())
    }

    #[test]
    fn cross_checks_installed_wasm_when_present() -> Result<()> {
        let wasm_path = std::path::Path::new("artifacts/line-3.7.2/ltsm.wasm");
        if !wasm_path.is_file() {
            return Ok(());
        }
        use crate::runtime::{Call, Runtime};
        let wasm = std::fs::read(wasm_path)?;
        let mut rt = Runtime::new(&wasm, "3.7.2")?;
        let bytes_method =
            |rt: &mut Runtime, call: Call, ptr: u32, args: &[u64]| -> Result<Vec<u8>> {
                let h = rt.method(call, ptr, args)?;
                rt.output(h)
            };

        // Generate Alice key in WASM and Bob key in pure Rust.
        let alice = rt.static_call(Call::Curve25519KeyGenerate, &[1])?;
        let alice_pub: [u8; 32] =
            bytes_method(&mut rt, Call::Curve25519KeyGetPublicKey, alice, &[])?
                .try_into()
                .unwrap();
        let (bob_priv, bob_pub) = generate_x25519_keypair()?;
        let h_bob = rt.bytes(&bob_pub);
        let wasm_ch = rt.method(Call::Curve25519KeyCreateChannel, alice, &[h_bob])?;
        rt.release(h_bob)?;
        let rust_shared = ecdh_direct(&bob_priv, &alice_pub);

        let plaintext = r#"{"text":"cross-check wasm <-> rust 日本語 🔐"}"#.as_bytes();

        // V1: WASM -> Rust
        let h_pt = rt.bytes(plaintext);
        let v1_from_wasm = bytes_method(&mut rt, Call::E2EEChannelEncryptV1, wasm_ch, &[h_pt])?;
        rt.release(h_pt)?;
        let salt1: [u8; 8] = v1_from_wasm[..8].try_into().unwrap();
        let enc1 = &v1_from_wasm[8..v1_from_wasm.len() - 16];
        let mac1: [u8; 16] = v1_from_wasm[v1_from_wasm.len() - 16..].try_into().unwrap();
        assert_eq!(decrypt_v1(&rust_shared, &salt1, enc1, &mac1)?, plaintext);

        // V1: Rust -> WASM
        let (enc1_r, mac1_r) = encrypt_v1(&rust_shared, b"8byteSLT", plaintext);
        let mut v1_from_rust = Vec::with_capacity(8 + enc1_r.len() + 16);
        v1_from_rust.extend_from_slice(b"8byteSLT");
        v1_from_rust.extend_from_slice(&enc1_r);
        v1_from_rust.extend_from_slice(&mac1_r);
        let h_ct1 = rt.bytes(&v1_from_rust);
        assert_eq!(
            bytes_method(&mut rt, Call::E2EEChannelDecryptV1, wasm_ch, &[h_ct1])
                .context("v1 rust->wasm")?,
            plaintext
        );
        rt.release(h_ct1)?;

        // Keychain unwrap: encrypt a synthetic keychain in Rust, unwrap in BOTH WASM and Rust.
        let (acct_priv, acct_pub) = generate_x25519_keypair()?;
        let mut entry = thrift::TStruct::new();
        entry.insert(1, thrift::TValue::I32(1));
        entry.insert(2, thrift::TValue::I32(123));
        entry.insert(4, thrift::TValue::Bytes(acct_pub.to_vec()));
        entry.insert(5, thrift::TValue::Bytes(acct_priv.to_vec()));
        let mut chain = thrift::TStruct::new();
        chain.insert(
            1,
            thrift::TValue::List(
                thrift::WireType::Struct,
                vec![thrift::TValue::Struct(entry)],
            ),
        );
        let chain_bytes = thrift::write_struct(&chain);
        let k = sha256_concat(&[&rust_shared, b"Key"]);
        let iv = xor_fold_16(&sha256_concat(&[&rust_shared, b"IV"]));
        let wrapped_chain = aes256_cbc_encrypt_pkcs7(&k, &iv, &chain_bytes);

        let h_wc = rt.bytes(&wrapped_chain);
        let wasm_kc = rt
            .method(Call::E2EEChannelUnwrapE2EEKeyChain, wasm_ch, &[h_wc])
            .context("wasm unwrap keychain")?;
        rt.release(h_wc)?;
        assert_eq!(rt.method(Call::E2EEKeychainSize, wasm_kc, &[])?, 1);
        let h_k0 = rt.method(Call::E2EEKeychainGet, wasm_kc, &[0])?;
        let p_k0 = rt.object(h_k0)?;
        assert_eq!(rt.method(Call::E2EEKeyGetKeyId, p_k0, &[])?, 123);
        assert_eq!(
            bytes_method(&mut rt, Call::E2EEKeyGetPublicKey, p_k0, &[])?,
            acct_pub
        );
        let rust_kc = unwrap_keychain(&bob_priv, &alice_pub, &wrapped_chain)?;
        assert_eq!(rust_kc.len(), 1);
        assert_eq!(rust_kc[0].key_id, 123);
        assert_eq!(rust_kc[0].public_key, acct_pub);
        assert_eq!(rust_kc[0].private_key, acct_priv);

        // Group shared key unwrap: WASM vs Rust.
        let (group_priv, _) = generate_x25519_keypair()?;
        let wrapped_group = aes256_cbc_encrypt_pkcs7(&k, &iv, &group_priv);
        let h_wg = rt.bytes(&wrapped_group);
        let wasm_gk = rt
            .method(Call::E2EEChannelUnwrapGroupSharedKey, wasm_ch, &[h_wg])
            .context("wasm unwrap group key")?;
        rt.release(h_wg)?;
        let expected_group_pub = x25519_base(&group_priv);
        assert_eq!(
            bytes_method(&mut rt, Call::E2EEKeyGetPublicKey, wasm_gk, &[])?,
            expected_group_pub
        );
        assert_eq!(
            unwrap_group_shared_key(&bob_priv, &alice_pub, &wrapped_group)?,
            group_priv
        );

        // V2: Rust -> WASM and WASM -> Rust (using fixture's opaque MIDs minted in WASM).
        #[cfg(feature = "harness")]
        {
            let wrapped_mid_key = rt.read_memory(7376, 193)?;
            let h_mk = rt.bytes(&wrapped_mid_key);
            let sk = rt.static_call(Call::SecureKeyLoadKey, &[h_mk])?;
            rt.release(h_mk)?;
            let aes = rt.construct(Call::AesKeyNew, &[sk as u64])?;
            let mut encode_mid = |mid: &str| -> Result<String> {
                use base64::engine::general_purpose::URL_SAFE_NO_PAD;
                let raw: Vec<u8> = (1..33)
                    .step_by(2)
                    .map(|i| Ok(u8::from_str_radix(&mid[i..i + 2], 16)?))
                    .collect::<Result<_>>()?;
                let h = rt.bytes(&raw);
                let mut ct = bytes_method(&mut rt, Call::AesKeyEncrypt, aes, &[h])?;
                rt.release(h)?;
                ct.truncate(ct.len() - 12);
                Ok(format!(
                    "{}{}",
                    mid[..1].to_ascii_uppercase(),
                    URL_SAFE_NO_PAD.encode(ct)
                ))
            };
            let to_canonical = "u8ae764e8e69e6bd4ecdd9b6ea0c40fce";
            let from_canonical = "uf1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6";
            let to = encode_mid(to_canonical)?;
            let from = encode_mid(from_canonical)?;
            let aad = aad_v2(to_canonical, from_canonical, 42, 99, 2, 0);
            let salt2 = [0x42u8; 16];
            let mut nonce2 = [0u8; 12];
            nonce2[..8].copy_from_slice(&7u64.to_be_bytes());
            nonce2[8..].copy_from_slice(&[1, 2, 3, 4]);
            let ct_tag = encrypt_v2(&rust_shared, &salt2, &nonce2, &aad, plaintext)?;
            let mut v2_from_rust = Vec::with_capacity(28 + ct_tag.len());
            v2_from_rust.extend_from_slice(&salt2);
            v2_from_rust.extend_from_slice(&nonce2);
            v2_from_rust.extend_from_slice(&ct_tag);
            let s_to = rt.string(&to)?;
            let s_from = rt.string(&from)?;
            let h_ct2 = rt.bytes(&v2_from_rust);
            let dec = bytes_method(
                &mut rt,
                Call::E2EEChannelDecryptV2,
                wasm_ch,
                &[s_to, s_from, 42, 99, 0, h_ct2],
            )
            .context("v2 rust->wasm")?;
            rt.release(h_ct2)?;
            assert_eq!(dec, plaintext);

            let h_pt2 = rt.bytes(plaintext);
            let v2_from_wasm = bytes_method(
                &mut rt,
                Call::E2EEChannelEncryptV2,
                wasm_ch,
                &[s_to, s_from, 42, 99, 0, 99, h_pt2],
            )?;
            rt.release(h_pt2)?;
            rt.free_string(s_to)?;
            rt.free_string(s_from)?;
            assert_eq!(
                decrypt_v2(
                    &rust_shared,
                    v2_from_wasm[..16].try_into().unwrap(),
                    v2_from_wasm[16..28].try_into().unwrap(),
                    &aad,
                    &v2_from_wasm[28..],
                )?,
                plaintext
            );
        }
        Ok(())
    }
}
