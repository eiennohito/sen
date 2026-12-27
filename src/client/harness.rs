use super::e2ee::{Channel, decrypt_body};
use super::*;

pub fn benchmark_history(
    _wasm: &[u8],
    version: &str,
    fixture: &Value,
    to: &str,
    from: &str,
) -> Result<f64> {
    let mut api = Api::new(version)?;
    let started = Instant::now();
    let shared: [u8; 32] = decode(required(fixture, "shared_secret")?)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid shared secret length"))?;
    api.cache_channel(
        Channel::Direct {
            mid: from.into(),
            own_key_id: 99,
            peer_key_id: 42,
        },
        shared,
    );
    let ct = decode(required(fixture, "ciphertext")?)?;
    let mut failed = 0;
    for index in 0..50 {
        let receiver = if index % 10 == 0 { 1000u32 } else { 99 };
        let raw = json!({"to":to,"from":from,"contentType":0,"contentMetadata":{"e2eeVersion":"2"},"chunks":[
            STANDARD.encode(&ct[..16]), STANDARD.encode(&ct[28..]),
            STANDARD.encode(&ct[16..28]), STANDARD.encode(42u32.to_be_bytes()), STANDARD.encode(receiver.to_be_bytes())]});
        match decrypt_body(&mut api, to, to, &raw) {
            Ok(body) => ensure!(body["text"].is_string(), "missing fixture text"),
            Err(_) => {
                failed += 1;
            }
        }
    }
    ensure!(
        failed == 5 && api.channels.len() == 1,
        "item failures dropped cached channels"
    );
    Ok(started.elapsed().as_secs_f64() * 1000.)
}
