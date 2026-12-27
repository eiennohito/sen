//! Pure-Rust Letter Sealing message envelopes, keys, and cached ECDH shared secrets.
use super::*;

pub(super) struct DecryptError {
    pub(super) stage: &'static str,
    pub(super) error: anyhow::Error,
}

trait StageExt<T> {
    fn stage(self, label: &'static str) -> std::result::Result<T, DecryptError>;
}

impl<T> StageExt<T> for Result<T> {
    fn stage(self, label: &'static str) -> std::result::Result<T, DecryptError> {
        self.map_err(|error| DecryptError {
            stage: label,
            error,
        })
    }
}

fn fail(stage: &'static str, msg: &'static str) -> DecryptError {
    DecryptError {
        stage,
        error: anyhow::anyhow!(msg),
    }
}

pub(super) struct Envelope {
    pub(super) sender: u64,
    pub(super) receiver: u64,
    pub(super) version: u64,
    pub(super) salt: Vec<u8>,
    pub(super) body: Vec<u8>,
    pub(super) tag_or_nonce: Vec<u8>,
}

impl Envelope {
    pub(super) fn parse(message: &Value) -> Result<Self> {
        let chunks = message["chunks"].as_array().context("missing chunks")?;
        ensure!(chunks.len() == 5, "expected five encrypted message chunks");
        let chunks = chunks
            .iter()
            .map(|c| decode(c.as_str().context("non-string chunk")?))
            .collect::<Result<Vec<_>>>()?;
        let key_id = |bytes: &[u8]| -> Result<u64> {
            ensure!(!bytes.is_empty() && bytes.len() <= 8, "invalid key ID size");
            let mut buf = [0u8; 8];
            buf[8 - bytes.len()..].copy_from_slice(bytes);
            Ok(u64::from_be_bytes(buf))
        };
        let version = match &message["contentMetadata"]["e2eeVersion"] {
            Value::Null => {
                if chunks[0].len() == 8 && chunks[2].len() == 16 {
                    1
                } else {
                    2
                }
            }
            value => crate::client::wire_number(value).context("invalid E2EE version")?,
        };
        ensure!(matches!(version, 1 | 2), "unsupported E2EE version");
        Ok(Self {
            sender: key_id(&chunks[3])?,
            receiver: key_id(&chunks[4])?,
            version,
            salt: chunks[0].clone(),
            body: chunks[1].clone(),
            tag_or_nonce: chunks[2].clone(),
        })
    }
}

pub(super) fn talk_cached(
    api: &mut Api,
    cache_key: &str,
    method: &str,
    args: &TStruct,
) -> Result<TValue> {
    if let Some(cached) = api.key_cache.get(cache_key)
        && let Ok(bytes) = decode(cached.as_str().unwrap_or_default())
        && let Ok(mut s) = thrift::read_struct_prefix(&bytes)
        && let Some(val) = s.remove(&0)
    {
        return Ok(val);
    }
    let val = api.call_talk(method, args)?;
    if api.key_cache.len() >= 256 {
        api.key_cache.clear();
    }
    let wrapped = thrift::struct_fields([(0, val.clone())]);
    api.key_cache.insert(
        cache_key.to_owned(),
        Value::String(STANDARD.encode(thrift::write_struct(&wrapped))),
    );
    Ok(val)
}

pub(super) fn check_latest_own_key(api: &mut Api) -> Result<()> {
    let Some(local_max) = api.state.e2ee_keys.iter().map(|k| k.id).max() else {
        return Ok(());
    };
    let value = api.call_talk("getE2EEPublicKeys", &TStruct::new())?;
    let Some(entries) = value.as_list() else {
        return Ok(());
    };
    let server_max = entries
        .iter()
        .filter_map(|entry| {
            entry
                .as_struct()
                .and_then(|s| s.i32_field(2))
                .map(|id| u64::from(id as u32))
        })
        .max();
    if server_max.is_some_and(|server| server > local_max) {
        return Err(crate::client::error::Failure::SignedOut(
            crate::client::error::SignOutReason::E2eeKeysOutdated,
        )
        .into());
    }
    Ok(())
}

pub(super) fn own_private_key(api: &Api, id: u64) -> Result<[u8; 32]> {
    let key = api
        .state
        .e2ee_keys
        .iter()
        .find(|key| key.id == id)
        .context("matching own key unavailable")?;
    key_private_bytes(key)
}

fn own_public_key(api: &Api, id: u64) -> Result<[u8; 32]> {
    let priv_key = own_private_key(api, id)?;
    Ok(crypto::x25519_base(&priv_key))
}

fn own_key_diagnostic(
    api: &mut Api,
    id: u64,
    other_id: Option<u64>,
    mode: &'static str,
    outgoing: bool,
    version: u64,
) -> crate::client::error::Failure {
    let local_min = api.state.e2ee_keys.iter().map(|k| k.id).min();
    let local_max = api.state.e2ee_keys.iter().map(|k| k.id).max();
    let rel = if id == 0 {
        "zero"
    } else {
        match (local_min, local_max) {
            (None, _) | (_, None) => "empty",
            (Some(min), _) if id < min => "older",
            (_, Some(max)) if id > max => "newer",
            _ => "gap",
        }
    };
    let other_matches_own =
        other_id.is_some_and(|other| api.state.e2ee_keys.iter().any(|k| k.id == other));
    let server_summary = if api.state.e2ee_keys.is_empty()
        || api.state.token_v3_issue_result.access_token.is_empty()
    {
        "server=skipped".to_owned()
    } else {
        match talk_cached(api, "own-keys", "getE2EEPublicKeys", &TStruct::new()) {
            Ok(value) => {
                if let Some(entries) = value.as_list() {
                    let matched = entries
                        .iter()
                        .filter_map(TValue::as_struct)
                        .find(|entry| entry.i32_field(2).map(|k| u64::from(k as u32)) == Some(id));
                    let server_has_key = matched.is_some();
                    let server_key_ver = matched
                        .and_then(|entry| entry.i32_field(1))
                        .map_or_else(|| "none".to_owned(), |v| v.to_string());
                    let server_max = entries
                        .iter()
                        .filter_map(TValue::as_struct)
                        .filter_map(|entry| entry.i32_field(2).map(|k| u64::from(k as u32)))
                        .max();
                    let server_newer =
                        matches!((server_max, local_max), (Some(s), Some(l)) if s > l);
                    format!(
                        "server_count={}:server_has_key={server_has_key}:server_key_ver={server_key_ver}:server_newer={server_newer}",
                        entries.len()
                    )
                } else {
                    "server=nonarray".to_owned()
                }
            }
            Err(_) => "server=err".to_owned(),
        }
    };
    crate::client::error::Failure::Bug(format!(
        "own-key-missing:mode={mode}:outgoing={outgoing}:v={version}:rel={rel}:other_matches_own={other_matches_own}:local_keys={}:{server_summary}",
        api.state.e2ee_keys.len()
    ))
}

fn require_own_key(
    api: &mut Api,
    id: u64,
    other_id: Option<u64>,
    mode: &'static str,
    outgoing: bool,
    version: u64,
) -> std::result::Result<[u8; 32], DecryptError> {
    if api.state.e2ee_keys.iter().any(|k| k.id == id) {
        return own_private_key(api, id).stage("own-key");
    }
    Err(DecryptError {
        stage: "own-key",
        error: own_key_diagnostic(api, id, other_id, mode, outgoing, version).into(),
    })
}

pub(super) fn public_key(api: &mut Api, mid: &str, id: u64) -> Result<[u8; 32]> {
    let cache_key = format!("pk:{mid}:{id}");
    let args = wire::args_get_e2ee_public_key(mid, 1, id as i32);
    let val = talk_cached(api, &cache_key, "getE2EEPublicKey", &args)?;
    let key = val.as_struct().context("invalid E2EEPublicKey")?;
    ensure!(
        key.i32_field(2).map(|k| u64::from(k as u32)) == Some(id),
        "public key ID mismatch"
    );
    let bytes = key.bytes_field(4).context("missing keyData")?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid public key size"))
}

/// Shared secret cache identity is shared by incoming messages, outgoing echoes, and sends.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Channel {
    Direct {
        mid: String,
        own_key_id: u64,
        peer_key_id: u64,
    },
    Group {
        mid: String,
        group_key_id: u64,
        sender: String,
        sender_key_id: u64,
    },
}

fn fetch_group_shared_key(api: &mut Api, mid: &str, group_id: u64) -> Result<TValue> {
    let cache_key = format!("gk:{mid}:{group_id}");
    let args_v2 = wire::args_get_e2ee_group_shared_key(2, mid, group_id as i32);
    match talk_cached(api, &cache_key, "getE2EEGroupSharedKey", &args_v2) {
        Ok(val) => Ok(val),
        Err(err) => {
            let fallback = err
                .downcast_ref::<RpcError>()
                .is_some_and(|e| matches!(e.code, 0 | 5));
            if fallback {
                let args_v1 = wire::args_get_e2ee_group_shared_key(1, mid, group_id as i32);
                talk_cached(api, &cache_key, "getE2EEGroupSharedKey", &args_v1)
            } else {
                Err(err)
            }
        }
    }
}

pub(super) fn message_channel(
    api: &mut Api,
    my_mid: &str,
    id: &Channel,
    outgoing: bool,
    version: u64,
) -> std::result::Result<[u8; 32], DecryptError> {
    if let Some(secret) = api.cached_channel(id) {
        return Ok(secret);
    }
    let secret = match id {
        Channel::Group {
            mid,
            group_key_id: group,
            sender,
            sender_key_id,
        } => {
            let shared_val = fetch_group_shared_key(api, mid, *group).stage("group-key")?;
            let shared = shared_val
                .as_struct()
                .context("invalid E2EEGroupSharedKey")
                .stage("group-key")?;
            if shared.i32_field(2).map(|k| u64::from(k as u32)) != Some(*group) {
                return Err(fail("group-key", "group key ID mismatch"));
            }
            let receiver = shared.str_field(5).unwrap_or_default();
            if receiver != my_mid {
                return Err(fail("group-key", "group key receiver mismatch"));
            }
            let private_id = shared
                .i32_field(6)
                .map(|k| u64::from(k as u32))
                .context("missing receiver key ID")
                .stage("group-key")?;
            let creator_id = shared
                .i32_field(4)
                .map(|k| u64::from(k as u32))
                .context("missing creator key ID")
                .stage("group-key")?;
            let creator = shared
                .str_field(3)
                .filter(|s| !s.is_empty())
                .context("missing creator")
                .stage("group-key")?;
            let creator_pub = if creator == my_mid {
                own_public_key(api, creator_id).or_else(|_| public_key(api, creator, creator_id))
            } else {
                public_key(api, creator, creator_id)
            }
            .stage("public-key")?;
            let my_priv = require_own_key(api, private_id, None, "group", outgoing, version)?;
            let encrypted_shared = shared
                .bytes_field(7)
                .context("missing encryptedSharedKey")
                .stage("group-key")?;
            let group_priv =
                crypto::unwrap_group_shared_key(&my_priv, &creator_pub, encrypted_shared)
                    .stage("group-key")?;
            let sender_pub = if sender == my_mid {
                let own = require_own_key(api, *sender_key_id, None, "group", outgoing, version)?;
                crypto::x25519_base(&own)
            } else {
                public_key(api, sender, *sender_key_id).stage("public-key")?
            };
            crypto::ecdh_group(&group_priv, &sender_pub)
        }
        Channel::Direct {
            mid,
            own_key_id,
            peer_key_id,
        } => {
            let my_priv = require_own_key(
                api,
                *own_key_id,
                Some(*peer_key_id),
                "direct",
                outgoing,
                version,
            )?;
            let peer_pub = if mid == my_mid {
                own_public_key(api, *peer_key_id).or_else(|_| public_key(api, mid, *peer_key_id))
            } else {
                public_key(api, mid, *peer_key_id)
            }
            .stage("public-key")?;
            crypto::ecdh_direct(&my_priv, &peer_pub)
        }
    };
    api.cache_channel(id.clone(), secret);
    Ok(secret)
}

pub(super) fn decrypt(
    api: &mut Api,
    my_mid: &str,
    chat_hint: &str,
    message: &Value,
    envelope: &Envelope,
) -> std::result::Result<Vec<u8>, DecryptError> {
    let from = required(message, "from").stage("envelope")?;
    let outgoing = from == my_mid;
    let to = message["to"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(if outgoing { chat_hint } else { my_mid });
    if to.is_empty() {
        return Err(fail("envelope", "missing to"));
    }
    let chat_mid = if outgoing {
        to
    } else if to == my_mid {
        from
    } else {
        to
    };
    let direct = crate::store::mid_kind(chat_mid) == Some(crate::store::MidKind::User);
    let (private_id, public_id) = if outgoing {
        (envelope.sender, envelope.receiver)
    } else {
        (envelope.receiver, envelope.sender)
    };
    let shared = message_channel(
        api,
        my_mid,
        &if direct {
            Channel::Direct {
                mid: chat_mid.into(),
                own_key_id: private_id,
                peer_key_id: public_id,
            }
        } else {
            Channel::Group {
                mid: chat_mid.into(),
                group_key_id: envelope.receiver,
                sender: from.into(),
                sender_key_id: envelope.sender,
            }
        },
        outgoing,
        envelope.version,
    )?;
    if envelope.version == 1 {
        let salt: [u8; 8] = envelope
            .salt
            .as_slice()
            .try_into()
            .map_err(|_| fail("decrypt-v1", "invalid V1 salt length"))?;
        let mac: [u8; 16] = envelope
            .tag_or_nonce
            .as_slice()
            .try_into()
            .map_err(|_| fail("decrypt-v1", "invalid V1 MAC length"))?;
        crypto::decrypt_v1(&shared, &salt, &envelope.body, &mac).stage("decrypt-v1")
    } else {
        let salt: [u8; 16] = envelope
            .salt
            .as_slice()
            .try_into()
            .map_err(|_| fail("decrypt-v2", "invalid V2 salt length"))?;
        let nonce: [u8; 12] = envelope
            .tag_or_nonce
            .as_slice()
            .try_into()
            .map_err(|_| fail("decrypt-v2", "invalid V2 nonce length"))?;
        let content_type: u32 = crate::client::wire_number(&message["contentType"]).unwrap_or(0);
        let aad = crypto::aad_v2(
            to,
            from,
            envelope.sender as u32,
            envelope.receiver as u32,
            2,
            content_type,
        );
        crypto::decrypt_v2(&shared, &salt, &nonce, &aad, &envelope.body).stage("decrypt-v2")
    }
}

fn escape_json_controls(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_string {
            if escaped {
                escaped = false;
                out.push(ch);
            } else if ch == '\\' {
                escaped = true;
                out.push(ch);
            } else if ch == '"' {
                in_string = false;
                out.push(ch);
            } else if (ch as u32) < 0x20 {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", ch as u32);
            } else {
                out.push(ch);
            }
        } else {
            if ch == '"' {
                in_string = true;
            }
            out.push(ch);
        }
    }
    Some(out)
}

pub(super) fn decrypt_body(
    api: &mut Api,
    my_mid: &str,
    chat_hint: &str,
    raw: &Value,
) -> std::result::Result<Value, DecryptError> {
    let envelope = Envelope::parse(raw).stage("envelope")?;
    let bytes = decrypt(api, my_mid, chat_hint, raw, &envelope)?;
    let body: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(original) => match escape_json_controls(&bytes) {
            Some(escaped) => serde_json::from_str(&escaped)
                .map_err(anyhow::Error::from)
                .stage("json")?,
            None => return Err(original.into()).stage("json"),
        },
    };
    if !body.is_object() {
        return Err(fail("json", "invalid decrypted message"));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::thrift::{struct_fields, t_struct, write_reply};

    #[test]
    fn cached_channel_is_reusable_across_messages() -> Result<()> {
        let fixture: Value =
            serde_json::from_str(include_str!("../../fixtures/letter-sealing-v2.json"))?;
        let mut api = Api::without_crypto()?;
        let shared: [u8; 32] = decode(required(&fixture, "shared_secret")?)?
            .try_into()
            .unwrap();
        let from = required(&fixture, "from")?;
        let to = required(&fixture, "to")?;
        api.cache_channel(
            Channel::Direct {
                mid: from.into(),
                own_key_id: 99,
                peer_key_id: 42,
            },
            shared,
        );
        let (enc, mac) = crypto::encrypt_v1(
            &shared,
            b"salt1234",
            required(&fixture, "plaintext")?.as_bytes(),
        );
        let chunks = vec![
            STANDARD.encode(b"salt1234"),
            STANDARD.encode(&enc),
            STANDARD.encode(mac),
            STANDARD.encode(42u32.to_be_bytes()),
            STANDARD.encode(99u32.to_be_bytes()),
        ];
        let message =
            json!({"from":from,"to":to,"chunks":chunks,"contentMetadata":{"e2eeVersion":"1"}});
        let envelope = Envelope::parse(&message)?;
        for _ in 0..2 {
            assert_eq!(
                decrypt(&mut api, to, to, &message, &envelope).map_err(|err| err.error)?,
                required(&fixture, "plaintext")?.as_bytes()
            );
        }
        assert_eq!(api.channels.len(), 1);
        Ok(())
    }

    #[test]
    fn chunks_parse_for_v1_and_v2() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../fixtures/letter-sealing-v2.json")).unwrap();
        let ct1 = decode(fixture["ciphertext_v1"].as_str().unwrap()).unwrap();
        let env1 = Envelope::parse(&json!({
            "chunks": [
                STANDARD.encode(&ct1[..8]),
                STANDARD.encode(&ct1[8..ct1.len()-16]),
                STANDARD.encode(&ct1[ct1.len()-16..]),
                STANDARD.encode(42u32.to_be_bytes()),
                STANDARD.encode(99u32.to_be_bytes()),
            ],
            "contentMetadata": {"e2eeVersion": "1"}
        }))
        .unwrap();
        assert_eq!(env1.salt, &ct1[..8]);
        assert_eq!(env1.body, &ct1[8..ct1.len() - 16]);
        assert_eq!(env1.tag_or_nonce, &ct1[ct1.len() - 16..]);
        assert_eq!((env1.sender, env1.receiver), (42, 99));

        let ct2 = decode(fixture["ciphertext"].as_str().unwrap()).unwrap();
        let env2 = Envelope::parse(&json!({
            "chunks": [
                STANDARD.encode(&ct2[..16]),
                STANDARD.encode(&ct2[28..]),
                STANDARD.encode(&ct2[16..28]),
                STANDARD.encode(42u32.to_be_bytes()),
                STANDARD.encode(99u32.to_be_bytes()),
            ],
            "contentMetadata": {"e2eeVersion": "2"}
        }))
        .unwrap();
        assert_eq!(env2.salt, &ct2[..16]);
        assert_eq!(env2.tag_or_nonce, &ct2[16..28]);
        assert_eq!(env2.body, &ct2[28..]);
    }

    #[test]
    fn envelope_parses_variable_key_ids_inferred_v1_and_numeric_version() {
        let v1_chunks = [
            STANDARD.encode([1u8; 8]),
            STANDARD.encode([2u8; 10]),
            STANDARD.encode([3u8; 16]),
            STANDARD.encode([42u8]),
            STANDARD.encode([0x01, 0x02]),
        ];
        let inferred_v1 = Envelope::parse(&json!({"chunks": v1_chunks})).unwrap();
        assert_eq!(inferred_v1.version, 1);
        assert_eq!((inferred_v1.sender, inferred_v1.receiver), (42, 0x0102));

        let v2_chunks = [
            STANDARD.encode([1u8; 16]),
            STANDARD.encode([2u8; 10]),
            STANDARD.encode([3u8; 12]),
            STANDARD.encode(42u32.to_be_bytes()),
            STANDARD.encode(99u32.to_be_bytes()),
        ];
        let numeric_v2 =
            Envelope::parse(&json!({"chunks": v2_chunks, "contentMetadata": {"e2eeVersion": 2}}))
                .unwrap();
        assert_eq!(numeric_v2.version, 2);
        assert_eq!((numeric_v2.sender, numeric_v2.receiver), (42, 99));
    }

    #[test]
    fn control_character_escape_fixes_unescaped_controls_inside_json_strings() {
        let raw = "{\"text\":\"line1\nline2\t\\\"\x01日本\"}".as_bytes();
        assert!(serde_json::from_slice::<Value>(raw).is_err());
        let escaped = escape_json_controls(raw).unwrap();
        let parsed: Value = serde_json::from_str(&escaped).unwrap();
        assert_eq!(parsed["text"], "line1\nline2\t\"\u{0001}日本");
    }

    #[test]
    fn own_key_diagnostic_reports_non_pii_key_classification() -> Result<()> {
        use crate::client::http::test_support::{ThriftReply, server_thrift_responses};

        let mut api = Api::without_crypto()?;
        api.state.token_v3_issue_result.access_token = "synthetic-token".into();
        api.state.e2ee_keys = vec![SessionKey {
            id: 5000,
            version: 1,
            public_key: String::new(),
            private_key: None,
            exported_key: String::new(),
            rest: Default::default(),
        }];
        let steps: Vec<(&'static str, ThriftReply)> = vec![(
            wire::PATH_TALK,
            Box::new(|_| {
                let k1 = t_struct([(1, TValue::I32(1)), (2, TValue::I32(5000))]);
                let k2 = t_struct([(1, TValue::I32(1)), (2, TValue::I32(6000))]);
                let resp = write_reply(
                    "getE2EEPublicKeys",
                    &struct_fields([(0, TValue::List(thrift::WireType::Struct, vec![k1, k2]))]),
                );
                (200, resp)
            }),
        )];
        let (http, server) = server_thrift_responses(steps);
        api.http = http;

        let newer = own_key_diagnostic(&mut api, 6000, Some(5000), "direct", true, 2);
        let crate::client::error::Failure::Bug(label) = &newer else {
            panic!("expected Bug diagnostic");
        };
        assert!(label.contains("rel=newer"), "{label}");
        assert!(label.contains("other_matches_own=true"), "{label}");
        assert!(label.contains("server_has_key=true"), "{label}");
        assert!(label.contains("server_key_ver=1"), "{label}");
        assert!(label.contains("server_newer=true"), "{label}");
        assert!(
            !label.contains("6000") && !label.contains("5000"),
            "{label}"
        );

        let older = own_key_diagnostic(&mut api, 4000, Some(9999), "direct", false, 2);
        let crate::client::error::Failure::Bug(older_label) = &older else {
            panic!("expected Bug diagnostic");
        };
        assert!(older_label.contains("rel=older"), "{older_label}");
        assert!(
            older_label.contains("server_has_key=false"),
            "{older_label}"
        );
        assert!(!older_label.contains("4000"), "{older_label}");

        let zero = own_key_diagnostic(&mut api, 0, None, "direct", false, 2);
        let crate::client::error::Failure::Bug(zero_label) = &zero else {
            panic!("expected Bug diagnostic");
        };
        assert!(zero_label.contains("rel=zero"), "{zero_label}");

        server.join().unwrap();
        Ok(())
    }
}
