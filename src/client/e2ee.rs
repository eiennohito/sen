//! Letter Sealing message envelopes, keys and cached channels.
use super::*;

pub(super) fn talk(api: &mut Api, method: &str, args: Value) -> Result<Value> {
    let cache_key = format!("{method}:{args}");
    let cacheable = matches!(
        method,
        "getE2EEPublicKey" | "getE2EEGroupSharedKey" | "getE2EEPublicKeysEx"
    );
    if cacheable && let Some(value) = api.key_cache.get(&cache_key) {
        return Ok(value.clone());
    }
    let value = api.call(
        &format!("/api/talk/thrift/Talk/TalkService/{method}"),
        &args,
        "",
        0,
    )?;
    if cacheable {
        if api.key_cache.len() >= 256 {
            api.key_cache.clear();
        }
        api.key_cache.insert(cache_key, value.clone());
    }
    Ok(value)
}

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
    ciphertext: Vec<u8>,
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
        let order = match version {
            1 => [0, 1, 2],
            2 => [0, 2, 1],
            _ => bail!("unsupported E2EE version"),
        };
        Ok(Self {
            sender: key_id(&chunks[3])?,
            receiver: key_id(&chunks[4])?,
            version,
            ciphertext: order.iter().flat_map(|&i| chunks[i].clone()).collect(),
        })
    }
}

pub(super) fn check_latest_own_key(api: &mut Api) -> Result<()> {
    let Some(local_max) = api.state.e2ee_keys.iter().map(|k| k.id).max() else {
        return Ok(());
    };
    let value = api.call(
        "/api/talk/thrift/Talk/TalkService/getE2EEPublicKeysEx",
        &json!([false, 0]),
        "",
        0,
    )?;
    let Some(entries) = value.as_array() else {
        return Ok(());
    };
    let server_max = entries
        .iter()
        .filter_map(|entry| crate::client::wire_number::<u64>(&entry["keyId"]))
        .max();
    if server_max.is_some_and(|server| server > local_max) {
        return Err(crate::client::error::Failure::SignedOut(
            crate::client::error::SignOutReason::E2eeKeysOutdated,
        )
        .into());
    }
    Ok(())
}

pub(super) fn own_key(api: &mut Api, id: u64) -> Result<u32> {
    if let Some(key) = api.own_keys.get(&id) {
        return Ok(*key);
    }
    let rt = &mut api.rt;
    let key = api
        .state
        .e2ee_keys
        .iter()
        .find(|key| key.id == id)
        .context("matching own key unavailable")?;
    let h = rt.bytes(&decode(&key.exported_key)?);
    let ptr = rt.static_call(Call::E2EEKeyLoadKey, &[h])?;
    rt.release(h)?;
    api.own_keys.insert(id, ptr);
    Ok(ptr)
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
        match talk(api, "getE2EEPublicKeysEx", json!([false, 0])) {
            Ok(value) => {
                if let Some(entries) = value.as_array() {
                    let matched = entries.iter().find(|entry| {
                        crate::client::wire_number::<u64>(&entry["keyId"]) == Some(id)
                    });
                    let server_has_key = matched.is_some();
                    let server_key_ver = matched
                        .and_then(|entry| crate::client::wire_number::<u64>(&entry["version"]))
                        .map_or_else(|| "none".to_owned(), |v| v.to_string());
                    let server_max = entries
                        .iter()
                        .filter_map(|entry| crate::client::wire_number::<u64>(&entry["keyId"]))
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
) -> std::result::Result<u32, DecryptError> {
    if api.own_keys.contains_key(&id) || api.state.e2ee_keys.iter().any(|k| k.id == id) {
        return own_key(api, id).stage("own-key");
    }
    Err(DecryptError {
        stage: "own-key",
        error: own_key_diagnostic(api, id, other_id, mode, outgoing, version).into(),
    })
}

fn own_public_key(api: &mut Api, id: u64) -> Result<Vec<u8>> {
    let own = own_key(api, id)?;
    bytes_method(&mut api.rt, Call::E2EEKeyGetPublicKey, own, &[])
}

pub(super) fn public_key(api: &mut Api, mid: &str, id: u64) -> Result<Vec<u8>> {
    let key = talk(api, "getE2EEPublicKey", json!([mid, 1, id]))?;
    ensure!(
        crate::client::wire_number(&key["keyId"]) == Some(id),
        "public key ID mismatch"
    );
    let bytes = decode(required(&key, "keyData")?)?;
    ensure!(bytes.len() == 32, "invalid public key size");
    Ok(bytes)
}

pub(super) fn channel(rt: &mut Runtime, key: u32, public: &[u8]) -> Result<u32> {
    let h = rt.bytes(public);
    let ptr = rt.method(Call::E2EEKeyCreateChannel, key, &[h])?;
    rt.release(h)?;
    Ok(ptr)
}

/// Channel identity is shared by incoming messages, outgoing echoes and sends.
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
pub(super) fn message_channel(
    api: &mut Api,
    my_mid: &str,
    id: &Channel,
    outgoing: bool,
    version: u64,
) -> std::result::Result<u32, DecryptError> {
    if let Some(channel) = api.cached_channel(id) {
        return Ok(channel);
    }
    let ch = match id {
        Channel::Group {
            mid,
            group_key_id: group,
            sender,
            sender_key_id,
        } => {
            let shared =
                talk(api, "getE2EEGroupSharedKey", json!([1, mid, group])).stage("group-key")?;
            if crate::client::wire_number(&shared["groupKeyId"]) != Some(*group) {
                return Err(fail("group-key", "group key ID mismatch"));
            }
            if required(&shared, "receiver").stage("group-key")? != my_mid {
                return Err(fail("group-key", "group key receiver mismatch"));
            }
            let private_id = crate::client::wire_number(&shared["receiverKeyId"])
                .context("missing receiver key ID")
                .stage("group-key")?;
            let creator_id = crate::client::wire_number(&shared["creatorKeyId"])
                .context("missing creator key ID")
                .stage("group-key")?;
            let creator = required(&shared, "creator").stage("group-key")?;
            let public = if creator == my_mid {
                own_public_key(api, creator_id).or_else(|_| public_key(api, creator, creator_id))
            } else {
                public_key(api, creator, creator_id)
            }
            .stage("public-key")?;
            let key = require_own_key(api, private_id, None, "group", outgoing, version)?;
            let transfer = channel(&mut api.rt, key, &public).stage("channel")?;
            let h = api.rt.bytes(
                &decode(required(&shared, "encryptedSharedKey").stage("group-key")?)
                    .stage("group-key")?,
            );
            let group_key = api
                .rt
                .method(Call::E2EEChannelUnwrapGroupSharedKey, transfer, &[h])
                .stage("group-key")?;
            api.rt.release(h).stage("group-key")?;
            let public = if sender == my_mid {
                let own = require_own_key(api, *sender_key_id, None, "group", outgoing, version)?;
                bytes_method(&mut api.rt, Call::E2EEKeyGetPublicKey, own, &[]).stage("own-key")?
            } else {
                public_key(api, sender, *sender_key_id).stage("public-key")?
            };
            let ch = channel(&mut api.rt, group_key, &public).stage("channel")?;
            api.rt.destroy("E2EEKey", group_key).stage("channel")?;
            api.rt.destroy("E2EEChannel", transfer).stage("channel")?;
            ch
        }
        Channel::Direct {
            mid,
            own_key_id,
            peer_key_id,
        } => {
            let key = require_own_key(
                api,
                *own_key_id,
                Some(*peer_key_id),
                "direct",
                outgoing,
                version,
            )?;
            let public = if mid == my_mid {
                own_public_key(api, *peer_key_id).or_else(|_| public_key(api, mid, *peer_key_id))
            } else {
                public_key(api, mid, *peer_key_id)
            }
            .stage("public-key")?;
            channel(&mut api.rt, key, &public).stage("channel")?
        }
    };
    api.cache_channel(id.clone(), ch).stage("channel")?;
    Ok(ch)
}

pub(super) fn decrypt(
    api: &mut Api,
    my_mid: &str,
    chat_hint: &str,
    message: &Value,
    envelope: &Envelope,
) -> std::result::Result<Vec<u8>, DecryptError> {
    api.prepare_runtime().stage("runtime")?;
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
    // The gateway's opaque MIDs retain a type prefix: U = user, C/R = group/room.
    let direct = crate::store::mid_kind(chat_mid) == Some(crate::store::MidKind::User);
    let (private_id, public_id) = if outgoing {
        (envelope.sender, envelope.receiver)
    } else {
        (envelope.receiver, envelope.sender)
    };
    let ch = message_channel(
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
    let h = api.rt.bytes(&envelope.ciphertext);
    let plaintext = if envelope.version == 1 {
        bytes_method(&mut api.rt, Call::E2EEChannelDecryptV1, ch, &[h]).stage("decrypt-v1")?
    } else {
        let to = api.rt.string(to).stage("decrypt-v2")?;
        let from = api.rt.string(from).stage("decrypt-v2")?;
        let content = crate::client::wire_number(&message["contentType"]).unwrap_or(0);
        let bytes = bytes_method(
            &mut api.rt,
            Call::E2EEChannelDecryptV2,
            ch,
            &[to, from, envelope.sender, envelope.receiver, content, h],
        )
        .stage("decrypt-v2")?;
        api.rt.free_string(to).stage("decrypt-v2")?;
        api.rt.free_string(from).stage("decrypt-v2")?;
        bytes
    };
    api.rt.release(h).stage("channel")?;
    Ok(plaintext)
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

    #[test]
    fn cached_channel_is_reusable_across_messages() -> Result<()> {
        let module = crate::test_support::installed_module();

        let fixture: Value =
            serde_json::from_str(include_str!("../../fixtures/letter-sealing-v2.json"))?;
        let mut api = Api::new(&module)?;
        let key = api.rt.static_call(Call::Curve25519KeyGenerate, &[1])?;
        let h = api
            .rt
            .bytes(&decode(required(&fixture, "peer_public_key")?)?);
        let channel = api.rt.method(Call::Curve25519KeyCreateChannel, key, &[h])?;
        api.rt.release(h)?;
        api.rt.destroy("Curve25519Key", key)?;
        let from = required(&fixture, "from")?;
        let to = required(&fixture, "to")?;
        api.cache_channel(
            Channel::Direct {
                mid: from.into(),
                own_key_id: 99,
                peer_key_id: 42,
            },
            channel,
        )?;
        let h = api.rt.bytes(required(&fixture, "plaintext")?.as_bytes());
        let ciphertext = bytes_method(&mut api.rt, Call::E2EEChannelEncryptV1, channel, &[h])?;
        api.rt.release(h)?;
        let chunks = vec![
            STANDARD.encode(&ciphertext[..8]),
            STANDARD.encode(&ciphertext[8..ciphertext.len() - 16]),
            STANDARD.encode(&ciphertext[ciphertext.len() - 16..]),
            STANDARD.encode(42u32.to_be_bytes()),
            STANDARD.encode(99u32.to_be_bytes()),
        ];
        let message =
            json!({"from":from,"to":to,"chunks":chunks,"contentMetadata":{"e2eeVersion":"1"}});
        // Empty own-key state makes a channel cache miss fail before any network
        // call. Neither account state nor a real token is read by this test.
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
    fn chrome_chunks_reassemble_independent_ciphertexts() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../fixtures/letter-sealing-v2.json")).unwrap();
        for version in [1, 2] {
            let ciphertext = decode(
                fixture[if version == 1 {
                    "ciphertext_v1"
                } else {
                    "ciphertext"
                }]
                .as_str()
                .unwrap(),
            )
            .unwrap();
            let chunks = if version == 1 {
                vec![
                    &ciphertext[..8],
                    &ciphertext[8..ciphertext.len() - 16],
                    &ciphertext[ciphertext.len() - 16..],
                ]
            } else {
                vec![&ciphertext[..16], &ciphertext[28..], &ciphertext[16..28]]
            };
            let mut chunks: Vec<_> = chunks.into_iter().map(|c| STANDARD.encode(c)).collect();
            chunks.extend([
                STANDARD.encode(42_u32.to_be_bytes()),
                STANDARD.encode(99_u32.to_be_bytes()),
            ]);
            let message =
                json!({"chunks":chunks,"contentMetadata":{"e2eeVersion":version.to_string()}});
            let envelope = Envelope::parse(&message).unwrap();
            assert_eq!(envelope.ciphertext, ciphertext);
            assert_eq!((envelope.sender, envelope.receiver), (42, 99));
        }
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
        use crate::client::http::test_support::{Reply, server_responses};

        let mut api = Api::without_crypto()?;
        api.state.token_v3_issue_result.access_token = "synthetic-token".into();
        api.state.e2ee_keys = vec![SessionKey {
            id: 5000,
            version: 1,
            public_key: String::new(),
            exported_key: String::new(),
            rest: Default::default(),
        }];
        let steps: Vec<(&'static str, Reply)> = vec![(
            "/api/talk/thrift/Talk/TalkService/getE2EEPublicKeysEx",
            Box::new(|args| {
                assert_eq!(args, json!([false, 0]));
                (
                    200,
                    json!({
                        "code": 0,
                        "message": "OK",
                        "data": [
                            {"version": 1, "keyId": 5000},
                            {"version": 1, "keyId": 6000}
                        ]
                    }),
                )
            }),
        )];
        let (http, server) = server_responses(steps);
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
