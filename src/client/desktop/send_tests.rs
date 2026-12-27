use super::test_client::client;
use super::*;
use crate::client::error::wire_fixture::{GROUP_KEY_ROTATED, KEY_ROTATED, SENDER_KEY_STALE};
use crate::client::http::test_support::{ThriftReply, server_thrift_responses};
use crate::client::thrift::{WireType, struct_fields, t_bytes, t_str, t_struct, write_reply};

fn talk_err(method: &str, code: i32) -> Vec<u8> {
    write_reply(
        method,
        &struct_fields([(1, t_struct([(1, TValue::I32(code))]))]),
    )
}

#[test]
fn rotated_peer_key_refetches_and_resends_once() -> Result<()> {
    let (own_priv, own_pub) = crypto::generate_x25519_keypair()?;
    let (peer1_priv, peer1_pub) = crypto::generate_x25519_keypair()?;
    let (peer2_priv, peer2_pub) = crypto::generate_x25519_keypair()?;
    let peers = [
        (42u64, peer1_pub, crypto::ecdh_direct(&peer1_priv, &own_pub)),
        (43u64, peer2_pub, crypto::ecdh_direct(&peer2_priv, &own_pub)),
    ];
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    client.api.state.e2ee_keys = vec![SessionKey {
        id: 99,
        version: 1,
        public_key: STANDARD.encode(own_pub),
        private_key: Some(STANDARD.encode(own_priv)),
        exported_key: String::new(),
        rest: Default::default(),
    }];
    for code in [KEY_ROTATED, SENDER_KEY_STALE, GROUP_KEY_ROTATED] {
        client.api.key_cache.clear();
        client.api.channels.clear();
        let sent_chunks = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut steps: Vec<(&'static str, ThriftReply)> = Vec::new();
        for &(id, pub_key, _) in peers
            .iter()
            .take(if code == SENDER_KEY_STALE { 1 } else { 2 })
        {
            steps.push((
                wire::PATH_TALK,
                Box::new(move |_| {
                    let neg = t_struct([
                        (1, TValue::Set(WireType::I32, vec![TValue::I32(0)])),
                        (2, t_struct([(2, TValue::I32(id as i32))])),
                        (3, TValue::I32(1)),
                    ]);
                    (
                        200,
                        write_reply("negotiateE2EEPublicKey", &struct_fields([(0, neg)])),
                    )
                }),
            ));
            steps.push((
                wire::PATH_TALK,
                Box::new(move |_| {
                    let pk = t_struct([
                        (1, TValue::I32(1)),
                        (2, TValue::I32(id as i32)),
                        (4, t_bytes(pub_key)),
                    ]);
                    (
                        200,
                        write_reply("getE2EEPublicKey", &struct_fields([(0, pk)])),
                    )
                }),
            ));
            let sent_chunks = sent_chunks.clone();
            steps.push((
                wire::PATH_TALK,
                Box::new(move |body| {
                    let _ = body;
                    sent_chunks.lock().unwrap().push(id);
                    if id == 42 {
                        (200, talk_err("sendMessage", code as i32))
                    } else {
                        let msg = t_struct([
                            (1, t_str("u00000000000000000000000000000001")),
                            (2, t_str("u00000000000000000000000000000002")),
                            (4, t_str("104")),
                            (10, t_str("hello")),
                            (15, TValue::I32(0)),
                        ]);
                        (200, write_reply("sendMessage", &struct_fields([(0, msg)])))
                    }
                }),
            ));
        }
        let (transport, worker) = server_thrift_responses(steps);
        client.api.http = transport;
        let result = client.send_text_with_request(
            "u00000000000000000000000000000002",
            "hello",
            7,
            Some(&crate::store::ReplyReference {
                message_id: crate::store::ServerId::new("123").unwrap(),
                service_code: Some(2),
            }),
        );
        if code == SENDER_KEY_STALE {
            let error = result.expect_err("stale sender key accepted");
            assert!(matches!(
                super::super::error::classify(&error),
                super::super::error::Failure::Refused(super::super::error::Refusal::Server(
                    crate::client::error::ServerRefusal::Talk(SENDER_KEY_STALE)
                ))
            ));
            assert_eq!(*sent_chunks.lock().unwrap(), [42]);
        } else {
            assert_eq!(result?.server_id.as_str(), "104");
            assert_eq!(*sent_chunks.lock().unwrap(), [42, 43]);
        }
        worker.join().unwrap();
    }
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn rpc_success_allows_empty_reply_and_reports_http_errors() -> Result<()> {
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    let (transport, server) = server_thrift_responses(vec![
        (
            wire::PATH_TALK,
            Box::new(|_| (200, write_reply("getProfile", &TStruct::new()))),
        ),
        (
            wire::PATH_TALK,
            Box::new(|_| {
                let profile = t_struct([(20, t_str("Name"))]);
                (
                    200,
                    write_reply("getProfile", &struct_fields([(0, profile)])),
                )
            }),
        ),
        (wire::PATH_TALK, Box::new(|_| (503, Vec::new()))),
    ]);
    client.api.http = transport;
    assert_eq!(client.api.profile()?, json!({}));
    assert_eq!(client.api.profile()?["displayName"], "Name");
    let error = client.api.profile().unwrap_err();
    let error = error.downcast_ref::<RpcError>().unwrap();
    assert_eq!(error.http, 503);
    server.join().unwrap();
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn refused_key_fetch_renders_undecryptable_and_loads_following_messages() -> Result<()> {
    let (own_priv, own_pub) = crypto::generate_x25519_keypair()?;
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    client.api.state.e2ee_keys = vec![SessionKey {
        id: 99,
        version: 1,
        public_key: STANDARD.encode(own_pub),
        private_key: Some(STANDARD.encode(own_priv)),
        exported_key: String::new(),
        rest: Default::default(),
    }];
    let encrypted_msg = t_struct([
        (1, t_str("u00000000000000000000000000000002")),
        (2, t_str("u00000000000000000000000000000001")),
        (4, t_str("101")),
        (15, TValue::I32(0)),
        (
            20,
            TValue::List(
                WireType::Binary,
                vec![
                    t_bytes(vec![]),
                    t_bytes(vec![]),
                    t_bytes(vec![]),
                    t_bytes(42u32.to_be_bytes()),
                    t_bytes(99u32.to_be_bytes()),
                ],
            ),
        ),
    ]);
    let valid_msg = t_struct([
        (1, t_str("u00000000000000000000000000000002")),
        (2, t_str("u00000000000000000000000000000001")),
        (4, t_str("102")),
        (10, t_str("still here")),
        (15, TValue::I32(0)),
    ]);
    let encrypted_json = wire::decode_message(encrypted_msg.as_struct().unwrap());
    let (http, server) = server_thrift_responses(vec![
        (
            wire::PATH_TALK,
            Box::new(move |_| {
                (
                    200,
                    write_reply(
                        "getRecentMessagesV2",
                        &struct_fields([(
                            0,
                            TValue::List(WireType::Struct, vec![encrypted_msg, valid_msg]),
                        )]),
                    ),
                )
            }),
        ),
        (
            wire::PATH_TALK,
            Box::new(|_| (200, talk_err("getE2EEPublicKey", 13))),
        ),
        (
            wire::PATH_TALK,
            Box::new(|_| (200, talk_err("getE2EEPublicKey", 1))),
        ),
    ]);
    client.api.http = http;
    let messages = client.refresh_messages("u00000000000000000000000000000002")?;
    assert_eq!(messages[0].body, Content::Undecryptable);
    assert_eq!(messages[1].body.as_text(), "still here");
    for kind in [25, 43] {
        let live = client
            .operation(
                &json!({"type":kind,"message":{"id":"103", "from":"u00000000000000000000000000000001", "to":"u00000000000000000000000000000002", "text":"outgoing", "contentType":0}})
                    .into(),
            )?
            .expect("outgoing operation was dropped");
        assert_eq!(live.chat_id.0, "u00000000000000000000000000000002");
        assert_eq!(live.body.as_text(), "outgoing");
        assert!(live.outgoing);
    }
    let live = client
        .operation(&json!({"type":26,"message":encrypted_json}).into())?
        .unwrap();
    assert_eq!(live.body, Content::Undecryptable);
    server.join().unwrap();
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn retryable_key_fetch_errors_propagate_instead_of_marking_undecryptable() -> Result<()> {
    let (own_priv, own_pub) = crypto::generate_x25519_keypair()?;
    for (status, reply_bytes) in [(200, talk_err("getE2EEPublicKey", 115)), (503, Vec::new())] {
        let api = Api::without_crypto()?;
        let (mut client, root) = client(api);
        client.api.state.e2ee_keys = vec![SessionKey {
            id: 99,
            version: 1,
            public_key: STANDARD.encode(own_pub),
            private_key: Some(STANDARD.encode(own_priv)),
            exported_key: String::new(),
            rest: Default::default(),
        }];
        let encrypted_msg = t_struct([
            (1, t_str("u00000000000000000000000000000002")),
            (2, t_str("u00000000000000000000000000000001")),
            (4, t_str("101")),
            (15, TValue::I32(0)),
            (
                20,
                TValue::List(
                    WireType::Binary,
                    vec![
                        t_bytes(vec![]),
                        t_bytes(vec![]),
                        t_bytes(vec![]),
                        t_bytes(42u32.to_be_bytes()),
                        t_bytes(99u32.to_be_bytes()),
                    ],
                ),
            ),
        ]);
        let encrypted_json = wire::decode_message(encrypted_msg.as_struct().unwrap());
        let b1 = reply_bytes.clone();
        let b2 = reply_bytes;
        let (http, server) = server_thrift_responses(vec![
            (
                wire::PATH_TALK,
                Box::new(move |_| {
                    (
                        200,
                        write_reply(
                            "getRecentMessagesV2",
                            &struct_fields([(
                                0,
                                TValue::List(WireType::Struct, vec![encrypted_msg]),
                            )]),
                        ),
                    )
                }),
            ),
            (wire::PATH_TALK, Box::new(move |_| (status, b1))),
            (wire::PATH_TALK, Box::new(move |_| (status, b2))),
        ]);
        client.api.http = http;
        let page_err = client
            .refresh_messages("u00000000000000000000000000000002")
            .unwrap_err();
        assert!(crate::client::error::classify(&page_err).retry_read());
        let op_err = client
            .operation(&json!({"type":26,"message":encrypted_json}).into())
            .unwrap_err();
        assert!(crate::client::error::classify(&op_err).retry_read());
        server.join().unwrap();
        fs::remove_dir_all(root)?;
    }
    Ok(())
}

#[test]
fn malformed_message_rows_do_not_hide_valid_history_or_invent_reactions() -> Result<()> {
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    let rows = vec![
        t_struct([(4, t_str("bad")), (10, t_str("invalid"))]),
        t_struct([(4, t_str("01")), (10, t_str("noncanonical"))]),
        t_struct([(4, t_str("123456789012345678901")), (10, t_str("too long"))]),
        t_struct([(10, t_str("missing ID"))]),
        t_struct([
            (1, t_str("u00000000000000000000000000000002")),
            (4, t_str("100")),
            (5, TValue::I64(123)),
            (10, t_str("valid history")),
            (
                27,
                TValue::List(
                    WireType::Struct,
                    vec![
                        t_struct([(1, t_str("other"))]),
                        t_struct([(1, t_str("other")), (3, t_struct([]))]),
                        t_struct([(1, t_str("other")), (3, t_struct([(1, TValue::I32(2))]))]),
                    ],
                ),
            ),
        ]),
    ];
    let (http, server) = server_thrift_responses(vec![(
        wire::PATH_TALK,
        Box::new(move |_| {
            (
                200,
                write_reply(
                    "getRecentMessagesV2",
                    &struct_fields([(0, TValue::List(WireType::Struct, rows))]),
                ),
            )
        }),
    )]);
    client.api.http = http;
    let messages = client.refresh_messages("u00000000000000000000000000000002")?;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].body.as_text(), "valid history");
    assert_eq!(messages[0].created_ms, 123);
    assert_eq!(
        messages[0].reactions,
        vec![Reaction {
            actor: "other".into(),
            kind: ReactionKind::Predefined(2)
        }]
    );
    let invalid =
        json!({"type":26, "revision":"5", "message":{"from":"u00000000000000000000000000000002", "to":"u00000000000000000000000000000001", "id":"bad"}})
            .into();
    assert!(client.operation(&invalid)?.is_none());
    server.join().unwrap();
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn wire_request_sequences_and_contact_numbers_survive_decoding() -> Result<()> {
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    for field in ["reqSeq", "requestSeq"] {
        for seq in [json!(7), json!("7")] {
            let mut raw = json!({"id":"100", "text":"body"});
            raw[field] = seq;
            assert_eq!(
                client
                    .message("u00000000000000000000000000000002", &raw)?
                    .unwrap()
                    .request_seq,
                Some(7)
            );
        }
    }
    assert_eq!(
        client
            .message("chat", &json!({"id":"100", "reqSeq":0}))?
            .unwrap()
            .request_seq,
        None
    );
    for favorite in [json!(7), json!("7"), Value::Null, json!("bad"), json!({})] {
        let profile: crate::store::ContactProfile =
            serde_json::from_value(json!({"favoriteTime":favorite}))?;
        assert_eq!(
            profile.favorite_time,
            if favorite == json!(7) || favorite == json!("7") {
                Some(7)
            } else {
                None
            }
        );
    }
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn obs_token_renewal_replaces_the_shared_cached_token() -> Result<()> {
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    let (http, server) = server_thrift_responses(vec![
        (
            wire::PATH_TALK,
            Box::new(|_| {
                (
                    200,
                    write_reply(
                        "acquireEncryptedAccessToken",
                        &struct_fields([(0, t_str("x\u{001e}stale\u{001f}rest"))]),
                    ),
                )
            }),
        ),
        (
            wire::PATH_TALK,
            Box::new(|_| {
                (
                    200,
                    write_reply(
                        "acquireEncryptedAccessToken",
                        &struct_fields([(0, t_str("x\u{001e}fresh\u{001f}rest"))]),
                    ),
                )
            }),
        ),
    ]);
    client.api.http = http;
    assert_eq!(client.media_token(false)?, "stale");
    assert_eq!(client.media_token(false)?, "stale");
    assert_eq!(client.media_token(true)?, "fresh");
    assert_eq!(client.media_token(false)?, "fresh");
    server.join().unwrap();
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn sticker_to_type_accepts_both_cases_and_unknown_defaults_to_user() -> Result<()> {
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    let mut steps: Vec<(&'static str, ThriftReply)> = Vec::new();
    for (prefix, _expected) in [
        ('U', 0),
        ('C', 2),
        ('R', 1),
        ('u', 0),
        ('c', 2),
        ('r', 1),
        ('X', 0),
    ] {
        steps.push((
            wire::PATH_TALK,
            Box::new(move |_| {
                let msg = t_struct([
                    (1, t_str("u00000000000000000000000000000001")),
                    (2, t_str(format!("{prefix}{:032x}", 2))),
                    (4, t_str("100")),
                    (15, TValue::I32(7)),
                ]);
                (200, write_reply("sendMessage", &struct_fields([(0, msg)])))
            }),
        ));
    }
    let (http, server) = server_thrift_responses(steps);
    client.api.http = http;
    let sticker = Content::Sticker {
        pkg: "1".into(),
        id: "2".into(),
        ver: None,
        asset: None,
        text: None,
    };
    for prefix in ['U', 'C', 'R', 'u', 'c', 'r', 'X'] {
        client.send_sticker(&format!("{prefix}{:032x}", 2), &sticker, 1, None)?;
    }
    server.join().unwrap();
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn cached_group_v2_text_decrypts_and_tampering_renders_undecryptable() -> Result<()> {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../fixtures/letter-sealing-v2.json"))?;
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    let from = "u11111111111111111111111111111111";
    let to = "c22222222222222222222222222222222";
    let shared: [u8; 32] = decode(required(&fixture, "shared_secret")?)?
        .try_into()
        .unwrap();
    client.api.cache_channel(
        e2ee::Channel::Group {
            mid: to.into(),
            group_key_id: 99,
            sender: from.into(),
            sender_key_id: 42,
        },
        shared,
    );
    let salt = [0x11u8; 16];
    let nonce = [0x22u8; 12];
    let aad = crypto::aad_v2(to, from, 42, 99, 2, 0);
    let mut ct = crypto::encrypt_v2(
        &shared,
        &salt,
        &nonce,
        &aad,
        required(&fixture, "plaintext")?.as_bytes(),
    )?;
    let mut raw = json!({
        "id":"101", "from":from, "to":to, "contentType":0,
        "contentMetadata":{"e2eeVersion":"2"},
        "chunks":[
            STANDARD.encode(salt),
            STANDARD.encode(&ct),
            STANDARD.encode(nonce),
            STANDARD.encode(42u32.to_be_bytes()),
            STANDARD.encode(99u32.to_be_bytes()),
        ]
    });
    let message = client.message(to, &raw)?.unwrap();
    assert_eq!(
        message.body.as_text(),
        serde_json::from_str::<Value>(required(&fixture, "plaintext")?)?["text"]
            .as_str()
            .unwrap()
    );
    *ct.last_mut().unwrap() ^= 1;
    raw["chunks"][1] = json!(STANDARD.encode(&ct));
    assert_eq!(
        client.message(to, &raw)?.unwrap().body,
        Content::Undecryptable
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn logout_request_and_three_second_timeout_without_retry() -> Result<()> {
    use crate::client::http::test_support::{Clock, WAIT, accept, local_server, request};
    use std::{io::Write, sync::mpsc};
    for timeout in [false, true] {
        let (release, finished) = mpsc::channel();
        let (received, started) = mpsc::channel();
        let (mut http, server) = local_server(move |listener| {
            let mut socket = std::io::BufReader::new(accept(&listener));
            let (path, body) = request(&mut socket).unwrap();
            assert_eq!(path, "POST /RS4 HTTP/1.1");
            assert_eq!(
                body,
                [
                    0x82, 0x21, 0x00, 0x07, b'l', b'o', b'g', b'o', b'u', b't', b'Z', 0x00
                ]
            );
            received.send(()).unwrap();
            if timeout {
                finished.recv_timeout(WAIT).unwrap();
            } else {
                let resp = write_reply("logoutZ", &TStruct::new());
                write!(
                    socket.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                    resp.len()
                )
                .unwrap();
                socket.get_mut().write_all(&resp).unwrap();
            }
        });
        let (clock, waits) = Clock::new();
        http.clock = http::Clock::Manual(clock.clone());
        let advance = std::thread::spawn(move || {
            started.recv_timeout(WAIT).unwrap();
            if timeout {
                assert_eq!(waits.recv_timeout(WAIT).unwrap(), Duration::from_secs(3));
                clock.advance(Duration::from_secs(3));
            }
        });
        let mut api = Api::without_crypto()?;
        api.http = http;
        let (mut client, root) = client(api);
        assert_eq!(client.logout().is_err(), timeout);
        advance.join().unwrap();
        let _ = release.send(());
        server.join().unwrap();
        std::fs::remove_dir_all(root)?;
    }
    Ok(())
}

#[test]
fn reaction_requests_match_set_and_cancel() -> Result<()> {
    let root = crate::test_support::TempDir::new("reaction-requests");
    let (transport, worker) = server_thrift_responses(vec![
        (
            wire::PATH_TALK,
            Box::new(|_| (200, write_reply("react", &TStruct::new()))),
        ),
        (
            wire::PATH_TALK,
            Box::new(|_| (200, write_reply("cancelReaction", &TStruct::new()))),
        ),
    ]);
    let mut client =
        super::test_client::local_client(&root.0, "u00000000000000000000000000000001", transport)?;
    client.react("123", Some(3), 41)?;
    client.react("123", None, 42)?;
    worker.join().unwrap();
    Ok(())
}

#[test]
fn online_profile_signs_out_when_server_has_newer_own_key() -> Result<()> {
    use crate::client::error::{Failure, SignOutReason, classify};

    for (local_id, outdated) in [(10u64, true), (11u64, false)] {
        let api = Api::without_crypto()?;
        let (mut client, root) = client(api);
        client.api.state.e2ee_keys = vec![SessionKey {
            id: local_id,
            version: 1,
            public_key: String::new(),
            private_key: None,
            exported_key: String::new(),
            rest: Default::default(),
        }];
        let (transport, server) = server_thrift_responses(vec![
            (
                wire::PATH_TALK,
                Box::new(|_| {
                    let profile = t_struct([
                        (1, t_str("u00000000000000000000000000000001")),
                        (20, t_str("Fixture")),
                    ]);
                    (
                        200,
                        write_reply("getProfile", &struct_fields([(0, profile)])),
                    )
                }),
            ),
            (
                wire::PATH_TALK,
                Box::new(|_| {
                    let k1 = t_struct([(1, TValue::I32(1)), (2, TValue::I32(10))]);
                    let k2 = t_struct([(1, TValue::I32(1)), (2, TValue::I32(11))]);
                    (
                        200,
                        write_reply(
                            "getE2EEPublicKeys",
                            &struct_fields([(0, TValue::List(WireType::Struct, vec![k1, k2]))]),
                        ),
                    )
                }),
            ),
        ]);
        client.api.http = transport;
        client.api.session_path = None;
        let err = client.online_profile().unwrap_err();
        if outdated {
            assert_eq!(
                classify(&err),
                Failure::SignedOut(SignOutReason::E2eeKeysOutdated)
            );
        } else {
            assert_eq!(err.to_string(), "session path");
        }
        server.join().unwrap();
        std::fs::remove_dir_all(root)?;
    }
    Ok(())
}

#[test]
fn chats_zero_unread_without_last_messages_and_omit_empty_line_service_box() -> Result<()> {
    let api = Api::without_crypto()?;
    let (mut client, root) = client(api);
    let page1 = t_struct([
        (
            1,
            TValue::List(
                WireType::Struct,
                vec![
                    t_struct([
                        (1, t_str("u00000000000000000000000000000002")),
                        (6, TValue::I64(2)),
                        (
                            7,
                            TValue::List(
                                WireType::Struct,
                                vec![t_struct([
                                    (1, t_str("u00000000000000000000000000000002")),
                                    (2, t_str("u00000000000000000000000000000001")),
                                    (4, t_str("101")),
                                    (5, TValue::I64(1_700_000_000_000)),
                                    (10, t_str("hello")),
                                    (15, TValue::I32(0)),
                                ])],
                            ),
                        ),
                    ]),
                    t_struct([
                        (1, t_str("u00000000000000000000000000000003")),
                        (6, TValue::I64(3)),
                        (7, TValue::List(WireType::Struct, vec![])),
                    ]),
                    t_struct([
                        (1, t_str(LINE_SERVICE_MID)),
                        (6, TValue::I64(2)),
                        (7, TValue::List(WireType::Struct, vec![])),
                    ]),
                ],
            ),
        ),
        (2, TValue::Bool(true)),
    ]);
    let page2 = t_struct([
        (
            1,
            TValue::List(
                WireType::Struct,
                vec![t_struct([
                    (1, t_str(LINE_SERVICE_MID)),
                    (6, TValue::I64(1)),
                    (
                        7,
                        TValue::List(
                            WireType::Struct,
                            vec![t_struct([
                                (1, t_str(LINE_SERVICE_MID)),
                                (2, t_str("u00000000000000000000000000000001")),
                                (4, t_str("201")),
                                (5, TValue::I64(1_700_000_001_000)),
                                (10, t_str("notice")),
                                (15, TValue::I32(0)),
                            ])],
                        ),
                    ),
                ])],
            ),
        ),
        (2, TValue::Bool(false)),
    ]);
    let (http, server) = server_thrift_responses(vec![
        (
            wire::PATH_TALK,
            Box::new(move |_| {
                (
                    200,
                    write_reply("getMessageBoxes", &struct_fields([(0, page1)])),
                )
            }),
        ),
        (
            wire::PATH_TALK,
            Box::new(move |_| {
                (
                    200,
                    write_reply("getMessageBoxes", &struct_fields([(0, page2)])),
                )
            }),
        ),
    ]);
    client.api.http = http;

    let first = client.chats(None)?;
    assert_eq!(first.chats.len(), 2);
    assert_eq!(first.chats[0].id.0, "u00000000000000000000000000000002");
    assert_eq!(first.chats[0].server_unread, 2);
    assert_eq!(first.previews.len(), 1);
    assert_eq!(first.chats[1].id.0, "u00000000000000000000000000000003");
    assert_eq!(first.chats[1].server_unread, 0);
    assert_eq!(first.cursor.as_deref(), Some(LINE_SERVICE_MID));

    let second = client.chats(first.cursor.as_deref())?;
    assert_eq!(second.chats.len(), 1);
    assert_eq!(second.chats[0].id.0, LINE_SERVICE_MID);
    assert_eq!(second.chats[0].server_unread, 1);
    assert_eq!(second.previews.len(), 1);
    assert_eq!(second.previews[0].body.as_text(), "notice");

    server.join().unwrap();
    std::fs::remove_dir_all(root)?;
    Ok(())
}
