//! LEGY encrypted transport (`https://gf.line.naver.jp/enc`) for JWT access tokens.
//! Matches LINE's `x-le: 7` / `x-lap: 5` / `x-lcs: 0008...` framing byte-for-byte.
use super::crypto;
use anyhow::{Context, Result, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};

pub const LEGY_HOST: &str = "https://legy.line-apps.com";
pub const LEGY_ENC_URL: &str = "https://gf.line.naver.jp/enc";
pub const LEGY_LE: u8 = 7;
pub const LEGY_LAP: &str = "5";
const LEGY_LCS_PREFIX: &str = "0008";
const LEGY_IV: [u8; 16] = [
    78, 9, 72, 62, 56, 245, 255, 114, 128, 18, 123, 158, 251, 92, 45, 51,
];

// 2048-bit RSA modulus from LINE's public key (exponent = 65537).
const LINE_RSA_MODULUS: [u8; 256] = [
    0xb0, 0xc0, 0xba, 0x1c, 0x06, 0x1e, 0x32, 0xae, 0x11, 0xe7, 0xd7, 0xb6, 0xc9, 0x1c, 0x3a, 0x5b,
    0x53, 0x96, 0x4f, 0x6b, 0x7d, 0x69, 0xea, 0x62, 0x02, 0x9e, 0x1f, 0x6d, 0x20, 0x97, 0xcd, 0x18,
    0xfb, 0x03, 0x6f, 0x41, 0x38, 0x01, 0x40, 0xbc, 0xa9, 0x73, 0x02, 0xe6, 0xf8, 0xa3, 0x13, 0x75,
    0xdc, 0xdb, 0x7c, 0x75, 0xb7, 0x01, 0xf8, 0x80, 0x80, 0xb9, 0xfc, 0x83, 0x9c, 0xde, 0x4d, 0x77,
    0x7f, 0xaf, 0x5e, 0x00, 0xf1, 0x11, 0x76, 0x7f, 0xb3, 0x1d, 0xbf, 0xc2, 0xe1, 0x5b, 0x0b, 0x70,
    0x77, 0x7a, 0xf4, 0x8d, 0x29, 0x1e, 0x21, 0x29, 0xcb, 0x3c, 0xd2, 0xcb, 0x91, 0xb3, 0xc6, 0x8b,
    0xe8, 0x47, 0x96, 0x8b, 0xe6, 0xc0, 0x53, 0x6a, 0x18, 0x21, 0xce, 0xfc, 0x05, 0xba, 0xa1, 0x37,
    0x3c, 0x74, 0x58, 0x2c, 0xd9, 0x48, 0x96, 0xcc, 0x04, 0x5c, 0x35, 0x56, 0x5b, 0x14, 0xfc, 0x74,
    0x3f, 0x5d, 0xd8, 0x94, 0xb9, 0xfa, 0x29, 0x97, 0x94, 0x12, 0x6b, 0x44, 0xb6, 0xe3, 0xa5, 0xd7,
    0x9b, 0x02, 0x66, 0x99, 0x74, 0x4e, 0xd2, 0xfe, 0xdb, 0x36, 0xfa, 0xf1, 0x68, 0xd5, 0x74, 0x71,
    0xbb, 0xe2, 0x1a, 0x43, 0xaf, 0x4e, 0x50, 0x6d, 0xd7, 0xe4, 0x5e, 0xac, 0x81, 0x47, 0x31, 0x3c,
    0x37, 0x4b, 0x02, 0xc3, 0x9c, 0x23, 0xa8, 0x95, 0x3c, 0xf7, 0x0a, 0xe1, 0x39, 0x57, 0x63, 0xab,
    0x3d, 0x90, 0xa6, 0x0b, 0x49, 0xe5, 0x98, 0xf4, 0x73, 0xc1, 0x47, 0xf1, 0xa3, 0x1c, 0x6c, 0xff,
    0xaa, 0x85, 0x76, 0x96, 0x4d, 0xa0, 0xe4, 0x47, 0xfe, 0xce, 0x66, 0x41, 0xe9, 0xd2, 0xca, 0xa3,
    0xe4, 0x98, 0x7f, 0x13, 0x04, 0xe9, 0x47, 0x25, 0x63, 0xc7, 0xdd, 0xe3, 0x75, 0x93, 0xa6, 0x99,
    0x22, 0x52, 0xb9, 0x4b, 0x9e, 0x26, 0x71, 0x46, 0xff, 0xa0, 0xd4, 0x51, 0xab, 0xdc, 0x03, 0xd7,
];

/// Standard FIPS 180-4 SHA-1 (used only for RSA-OAEP-SHA1 `x-lcs` key wrapping).
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xefcdab89;
    let mut h2: u32 = 0x98badcfe;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xc3d2e1f0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32),
                _ => (b ^ c ^ d, 0xca62c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn mgf1_sha1(seed: &[u8], out: &mut [u8]) {
    let mut buf = Vec::with_capacity(seed.len() + 4);
    for (counter, chunk) in (0_u32..).zip(out.chunks_mut(20)) {
        buf.clear();
        buf.extend_from_slice(seed);
        buf.extend_from_slice(&counter.to_be_bytes());
        let digest = sha1(&buf);
        chunk.copy_from_slice(&digest[..chunk.len()]);
    }
}

// 2048-bit unsigned integer helpers (little-endian u64 limbs).
const LIMBS: usize = 32;

fn be_to_limbs(bytes: &[u8; 256]) -> [u64; LIMBS] {
    let mut out = [0u64; LIMBS];
    for (i, limb) in out.iter_mut().enumerate() {
        let start = 256 - (i + 1) * 8;
        *limb = u64::from_be_bytes(bytes[start..start + 8].try_into().unwrap());
    }
    out
}

fn limbs_to_be(limbs: &[u64; LIMBS]) -> [u8; 256] {
    let mut out = [0u8; 256];
    for (i, &limb) in limbs.iter().enumerate() {
        let start = 256 - (i + 1) * 8;
        out[start..start + 8].copy_from_slice(&limb.to_be_bytes());
    }
    out
}

fn cmp_ge(a: &[u64; LIMBS], b: &[u64; LIMBS]) -> bool {
    for i in (0..LIMBS).rev() {
        if a[i] != b[i] {
            return a[i] > b[i];
        }
    }
    true
}

fn sub_in_place(a: &mut [u64; LIMBS], b: &[u64; LIMBS]) {
    let mut borrow = 0u128;
    for i in 0..LIMBS {
        let ai = u128::from(a[i]);
        let bi = u128::from(b[i]) + borrow;
        if ai >= bi {
            a[i] = (ai - bi) as u64;
            borrow = 0;
        } else {
            a[i] = ((1u128 << 64) + ai - bi) as u64;
            borrow = 1;
        }
    }
}

fn mul_mod_2048(a: &[u64; LIMBS], b: &[u64; LIMBS], m: &[u64; LIMBS]) -> [u64; LIMBS] {
    let mut prod = [0u64; LIMBS * 2];
    for i in 0..LIMBS {
        let mut carry = 0u128;
        for j in 0..LIMBS {
            let cur = u128::from(prod[i + j]) + u128::from(a[i]) * u128::from(b[j]) + carry;
            prod[i + j] = cur as u64;
            carry = cur >> 64;
        }
        prod[i + LIMBS] = (u128::from(prod[i + LIMBS]) + carry) as u64;
    }

    // Bitwise restoring reduction of the 4096-bit product modulo m.
    let mut rem = [0u64; LIMBS];
    for bit_idx in (0..4096).rev() {
        let word = bit_idx / 64;
        let bit = bit_idx % 64;
        let top = rem[LIMBS - 1] >> 63;
        for i in (1..LIMBS).rev() {
            rem[i] = (rem[i] << 1) | (rem[i - 1] >> 63);
        }
        rem[0] = (rem[0] << 1) | ((prod[word] >> bit) & 1);
        if top != 0 || cmp_ge(&rem, m) {
            sub_in_place(&mut rem, m);
        }
    }
    rem
}

fn rsa_oaep_sha1_encrypt(modulus_be: &[u8; 256], message: &[u8], seed: &[u8; 20]) -> [u8; 256] {
    const HLEN: usize = 20;
    const K: usize = 256;
    const DB_LEN: usize = K - HLEN - 1;
    let lhash = sha1(b"");
    let mut db = [0u8; DB_LEN];
    db[..HLEN].copy_from_slice(&lhash);
    let ps_len = DB_LEN - HLEN - 1 - message.len();
    db[HLEN + ps_len] = 0x01;
    db[HLEN + ps_len + 1..].copy_from_slice(message);

    let mut db_mask = [0u8; DB_LEN];
    mgf1_sha1(seed, &mut db_mask);
    for (d, &m) in db.iter_mut().zip(db_mask.iter()) {
        *d ^= m;
    }

    let mut seed_mask = [0u8; HLEN];
    mgf1_sha1(&db, &mut seed_mask);
    let mut masked_seed = *seed;
    for (s, &m) in masked_seed.iter_mut().zip(seed_mask.iter()) {
        *s ^= m;
    }

    let mut em = [0u8; K];
    em[0] = 0;
    em[1..1 + HLEN].copy_from_slice(&masked_seed);
    em[1 + HLEN..].copy_from_slice(&db);

    // m^65537 mod N = (m^(2^16) * m) mod N.
    let n = be_to_limbs(modulus_be);
    let base = be_to_limbs(&em);
    let mut acc = base;
    for _ in 0..16 {
        acc = mul_mod_2048(&acc, &acc, &n);
    }
    acc = mul_mod_2048(&acc, &base, &n);
    limbs_to_be(&acc)
}

pub fn xxhash32(data: &[u8], seed: u32) -> u32 {
    const P1: u32 = 0x9e3779b1;
    const P2: u32 = 0x85ebca77;
    const P3: u32 = 0xc2b2ae3d;
    const P4: u32 = 0x27d4eb2f;
    const P5: u32 = 0x165667b1;

    let round = |acc: u32, input: u32| -> u32 {
        acc.wrapping_add(input.wrapping_mul(P2))
            .rotate_left(13)
            .wrapping_mul(P1)
    };
    let read_u32 =
        |off: usize| -> u32 { u32::from_le_bytes(data[off..off + 4].try_into().unwrap()) };

    let len = data.len();
    let mut off = 0usize;
    let mut h32 = if len >= 16 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while off + 16 <= len {
            v1 = round(v1, read_u32(off));
            off += 4;
            v2 = round(v2, read_u32(off));
            off += 4;
            v3 = round(v3, read_u32(off));
            off += 4;
            v4 = round(v4, read_u32(off));
            off += 4;
        }
        v1.rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18))
    } else {
        seed.wrapping_add(P5)
    };
    h32 = h32.wrapping_add(len as u32);
    while off + 4 <= len {
        h32 = h32
            .wrapping_add(read_u32(off).wrapping_mul(P3))
            .rotate_left(17)
            .wrapping_mul(P4);
        off += 4;
    }
    while off < len {
        h32 = h32
            .wrapping_add(u32::from(data[off]).wrapping_mul(P5))
            .rotate_left(11)
            .wrapping_mul(P1);
        off += 1;
    }
    h32 ^= h32 >> 15;
    h32 = h32.wrapping_mul(P2);
    h32 ^= h32 >> 13;
    h32 = h32.wrapping_mul(P3);
    h32 ^= h32 >> 16;
    h32
}

pub fn legy_hmac(key: &[u8; 16], data: &[u8]) -> [u8; 4] {
    let mut inner = Vec::with_capacity(16 + data.len());
    let mut outer = [0u8; 20];
    for i in 0..16 {
        inner.push(0x36 ^ key[i]);
        outer[i] = 0x5c ^ key[i];
    }
    inner.extend_from_slice(data);
    let inner_hash = xxhash32(&inner, 0).to_be_bytes();
    outer[16..20].copy_from_slice(&inner_hash);
    xxhash32(&outer, 0).to_be_bytes()
}

pub fn encode_legy_headers(headers: &[(&str, &str)]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&(headers.len() as u16).to_be_bytes());
    for &(k, v) in headers {
        body.extend_from_slice(&(k.len() as u16).to_be_bytes());
        body.extend_from_slice(k.as_bytes());
        body.extend_from_slice(&(v.len() as u16).to_be_bytes());
        body.extend_from_slice(v.as_bytes());
    }
    let mut out = Vec::with_capacity(2 + body.len());
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

pub type LegyDecoded = (Vec<(String, String)>, Vec<u8>);

pub fn decode_legy_headers(data: &[u8]) -> Result<LegyDecoded> {
    ensure!(data.len() >= 4, "truncated LEGY header block");
    let data_len = usize::from(u16::from_be_bytes([data[0], data[1]])) + 2;
    ensure!(data_len <= data.len(), "LEGY header length out of bounds");
    let count = usize::from(u16::from_be_bytes([data[2], data[3]]));
    let mut off = 4usize;
    let mut headers = Vec::with_capacity(count);
    for _ in 0..count {
        ensure!(off + 2 <= data_len, "truncated LEGY header key length");
        let klen = usize::from(u16::from_be_bytes([data[off], data[off + 1]]));
        off += 2;
        ensure!(off + klen + 2 <= data_len, "truncated LEGY header key");
        let key = std::str::from_utf8(&data[off..off + klen])
            .context("non-UTF8 LEGY header key")?
            .to_owned();
        off += klen;
        let vlen = usize::from(u16::from_be_bytes([data[off], data[off + 1]]));
        off += 2;
        ensure!(off + vlen <= data_len, "truncated LEGY header value");
        let val = std::str::from_utf8(&data[off..off + vlen])
            .context("non-UTF8 LEGY header value")?
            .to_owned();
        off += vlen;
        headers.push((key, val));
    }
    Ok((headers, data[data_len..].to_vec()))
}

pub fn is_jwt(token: &str) -> bool {
    let mut parts = token.trim().split('.');
    let (Some(h), Some(p), Some(_sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let decode = |s: &str| {
        URL_SAFE_NO_PAD
            .decode(s.trim_end_matches('='))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    };
    let (Some(header), Some(payload)) = (decode(h), decode(p)) else {
        return false;
    };
    header["alg"].is_string()
        && ["ver", "scp", "exp", "iat", "sub", "iss", "aud"]
            .iter()
            .any(|k| !payload[k].is_null())
}

pub fn resolve_access_token(token: &str) -> &str {
    let trimmed = token.trim();
    if let Some((_, rest)) = trimmed.split_once(':')
        && is_jwt(rest)
    {
        return rest;
    }
    trimmed
}

/// LINE shut down the legacy `/enc` gateway (HTTP 404 across hosts/devices/HTTP versions);
/// native `DESKTOPMAC` V3 JWT requests go directly to `https://legy.line-apps.com` over TLS
/// with `x-line-access`.
pub fn uses_encrypted_transport(_path: &str, _token: &str) -> bool {
    false
}

#[derive(Clone)]
pub(crate) struct LegyCipher {
    aes_key: [u8; 16],
    x_lcs: String,
}

impl LegyCipher {
    pub fn new() -> Result<Self> {
        let mut aes_key = [0u8; 16];
        let mut seed = [0u8; 20];
        crate::fill_random(&mut aes_key)?;
        crate::fill_random(&mut seed)?;
        let wrapped = rsa_oaep_sha1_encrypt(&LINE_RSA_MODULUS, &aes_key, &seed);
        let x_lcs = format!("{LEGY_LCS_PREFIX}{}", STANDARD.encode(wrapped));
        Ok(Self { aes_key, x_lcs })
    }

    pub fn x_lcs(&self) -> &str {
        &self.x_lcs
    }

    pub fn encrypt_request(&self, path: &str, access_token: &str, body: &[u8]) -> Vec<u8> {
        let header_bytes = encode_legy_headers(&[("x-lpqs", path), ("x-lt", access_token)]);
        let mut payload = Vec::with_capacity(1 + header_bytes.len() + body.len());
        payload.push(LEGY_LE);
        payload.extend_from_slice(&header_bytes);
        payload.extend_from_slice(body);
        let mut encrypted = crypto::aes128_cbc_encrypt_pkcs7(&self.aes_key, &LEGY_IV, &payload);
        let tag = legy_hmac(&self.aes_key, &encrypted);
        encrypted.extend_from_slice(&tag);
        encrypted
    }

    pub fn decrypt_response(&self, body: &[u8]) -> Result<LegyDecoded> {
        if body.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let plain = crypto::aes128_cbc_decrypt_pkcs7(&self.aes_key, &LEGY_IV, body)?;
        ensure!(!plain.is_empty(), "empty decrypted LEGY response");
        decode_legy_headers(&plain[1..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha1_matches_rfc3174_vectors() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn xxhash32_and_legy_hmac_match_linejs() {
        assert_eq!(xxhash32(b"", 0), 0x02cc5d05);
        assert_eq!(xxhash32(b"abc", 0), 0x32d153ff);
        assert_eq!(xxhash32(b"hello, legy encrypted transport!", 0), 0xac38345a);
        let key: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        assert_eq!(hex(&legy_hmac(&key, b"")), "d6e7cece");
        assert_eq!(
            hex(&legy_hmac(&key, b"hello, legy encrypted transport!")),
            "efc09c6b"
        );
    }

    #[test]
    fn legy_headers_and_cipher_roundtrip() -> Result<()> {
        let headers = [("x-lpqs", "/S4"), ("x-lt", "tok.en.val")];
        let mut encoded = encode_legy_headers(&headers);
        encoded.extend_from_slice(b"thrift-payload");
        let (decoded_headers, payload) = decode_legy_headers(&encoded)?;
        assert_eq!(
            decoded_headers,
            vec![
                ("x-lpqs".into(), "/S4".into()),
                ("x-lt".into(), "tok.en.val".into())
            ]
        );
        assert_eq!(payload, b"thrift-payload");

        let cipher = LegyCipher::new()?;
        assert!(cipher.x_lcs().starts_with("0008"));
        let wrapped = cipher.encrypt_request("/S4", "jwt-token", b"\x82\x21\x00");
        assert!(wrapped.len() > 4);
        // Strip the 4-byte trailing xxhash HMAC (server response omits it).
        let (inner, body) = cipher.decrypt_response(&wrapped[..wrapped.len() - 4])?;
        assert_eq!(inner[0], ("x-lpqs".into(), "/S4".into()));
        assert_eq!(inner[1], ("x-lt".into(), "jwt-token".into()));
        assert_eq!(body, b"\x82\x21\x00");
        Ok(())
    }

    #[test]
    fn detects_jwt_and_encrypted_paths() {
        let jwt = format!(
            "{}.{}.sig",
            URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256"}"#),
            URL_SAFE_NO_PAD.encode(br#"{"sub":"u123","exp":9999999999}"#)
        );
        assert!(is_jwt(&jwt));
        assert!(!is_jwt("synthetic"));
        assert_eq!(resolve_access_token(&jwt), jwt);
        assert_eq!(resolve_access_token(&format!("  u123:{jwt}  ")), jwt);
        assert_eq!(resolve_access_token("synthetic"), "synthetic");
        assert!(!uses_encrypted_transport("/S4", &jwt));
        assert!(!uses_encrypted_transport("/SYNC4", &jwt));
        assert!(!uses_encrypted_transport("/RE4", &jwt));
        assert!(!uses_encrypted_transport("/S4", "synthetic"));
    }

    #[test]
    fn rsa_oaep_sha1_matches_node_private_decrypt() -> Result<()> {
        let script = r#"
const crypto = require("crypto");
const { publicKey, privateKey } = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
const der = publicKey.export({ type: "pkcs1", format: "der" });
const modStart = der.indexOf(Buffer.from([0x02, 0x82, 0x01, 0x01, 0x00])) + 5;
const mod = der.subarray(modStart, modStart + 256);
console.log(JSON.stringify({
  mod: mod.toString("base64"),
  priv: privateKey.export({ type: "pkcs8", format: "pem" })
}));
"#;
        let out = std::process::Command::new("node")
            .args(["-e", script])
            .output();
        let Ok(out) = out else { return Ok(()) };
        if !out.status.success() {
            return Ok(());
        }
        let info: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        let modulus: [u8; 256] = STANDARD
            .decode(info["mod"].as_str().unwrap())?
            .try_into()
            .unwrap();
        let msg = b"0123456789abcdef";
        let seed = [0x5au8; 20];
        let ct = rsa_oaep_sha1_encrypt(&modulus, msg, &seed);
        let verify_script = r#"
const crypto = require("crypto");
const input = JSON.parse(require("fs").readFileSync(0, "utf8"));
const plain = crypto.privateDecrypt(
  { key: input.priv, padding: crypto.constants.RSA_PKCS1_OAEP_PADDING, oaepHash: "sha1" },
  Buffer.from(input.ct, "base64")
);
process.stdout.write(plain);
"#;
        use std::io::Write;
        let mut child = std::process::Command::new("node")
            .args(["-e", verify_script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(
            serde_json::json!({
                "priv": info["priv"],
                "ct": STANDARD.encode(ct),
            })
            .to_string()
            .as_bytes(),
        )?;
        let verify_out = child.wait_with_output()?;
        assert!(verify_out.status.success());
        assert_eq!(verify_out.stdout, msg);
        Ok(())
    }
}
