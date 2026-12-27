//! Native PC Secondary QR Code Login (`ForSecure` flow over Thrift Compact).
//! QR/PIN data stays in memory; a new session replaces the old one.
use super::*;
use crate::client::http::CancelToken;

/// Protocol progress, independent of desktop wording.
#[derive(Clone, Copy, Debug)]
pub enum Stage {
    Preparing,
    WaitingForPhone,
    SigningIn,
    Authenticated,
}

pub enum Event {
    Stage(Stage),
    Qr {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    Scanned,
    Pin(String),
}
struct NativeLogin<'a, F> {
    emit: F,
    cancel: &'a CancelToken,
}
impl<F: Fn(Event)> NativeLogin<'_, F> {
    fn check(&self) -> Result<()> {
        ensure!(!self.cancel.is_cancelled(), "sign-in cancelled");
        Ok(())
    }
    fn set(&self, stage: Stage) -> Result<()> {
        self.check()?;
        (self.emit)(Event::Stage(stage));
        Ok(())
    }
    fn qr(&self, image: image::RgbaImage) -> Result<()> {
        self.check()?;
        (self.emit)(Event::Qr {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        });
        Ok(())
    }
    fn scanned(&self) -> Result<()> {
        self.check()?;
        (self.emit)(Event::Scanned);
        Ok(())
    }
    fn pin(&self, pin: &str) -> Result<()> {
        self.check()?;
        (self.emit)(Event::Pin(pin.into()));
        Ok(())
    }
}

fn qr_call(
    api: &mut Api,
    method: &str,
    args: &TStruct,
    session: &str,
    poll_seconds: u64,
) -> Result<TValue> {
    let path = if poll_seconds > 0 {
        wire::PATH_QR_LP
    } else {
        wire::PATH_QR
    };
    let millis = (poll_seconds * 1000).to_string();
    let mut headers = Vec::new();
    if poll_seconds > 0 {
        headers.push(("x-lst", millis.as_str()));
    }
    let timeout = Duration::from_secs(if poll_seconds > 0 {
        poll_seconds + 10
    } else {
        30
    });
    api.call_thrift(path, method, args, session, &headers, timeout)
}

fn is_poll_retryable(error: &anyhow::Error) -> bool {
    if let Some(rpc) = error.downcast_ref::<RpcError>() {
        return matches!(rpc.http, 408 | 410) || rpc.qr_expired();
    }
    error::find_source::<error::TransportFailure>(error)
        .is_some_and(|t| matches!(t.source, http::TransportError::Timeout))
}

fn extract_e2ee_meta(resp: &TStruct) -> Option<serde_json::Map<String, Value>> {
    if let Some(fid10) = resp.map_field(10) {
        let mut map = serde_json::Map::new();
        for (k, v) in fid10 {
            if let (Some(k), Some(v)) = (k.as_str(), v.as_str()) {
                map.insert(k.to_owned(), Value::String(v.to_owned()));
            }
        }
        if map.contains_key("encryptedKeyChain") {
            return Some(map);
        }
    }
    let meta = resp.string_map_field(6);
    if meta.contains_key("encryptedKeyChain") {
        return Some(
            meta.into_iter()
                .map(|(k, v)| (k, Value::String(v)))
                .collect(),
        );
    }
    if let Some(info_str) = meta.get("e2eeInfo")
        && let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(info_str)
    {
        return Some(obj);
    }
    None
}

fn login_with(
    state_path: &Path,
    api: &mut Api,
    progress: &NativeLogin<'_, impl Fn(Event)>,
) -> Result<()> {
    progress.check()?;
    ensure!(!state_path.exists(), "pairing session file already exists");
    progress.set(Stage::Preparing)?;

    let created = qr_call(api, "createSession", &TStruct::new(), "", 0)?;
    let session = created
        .as_struct()
        .and_then(|s| s.str_field(1))
        .filter(|s| !s.is_empty())
        .context("missing authSessionId")?
        .to_owned();

    let qr = qr_call(
        api,
        "createQrCodeForSecure",
        &wire::args_qr_session(&session),
        "",
        0,
    )?;
    let qr_struct = qr
        .as_struct()
        .context("invalid createQrCodeForSecure response")?;
    let callback_url = qr_struct
        .str_field(1)
        .filter(|s| !s.is_empty())
        .context("missing callbackUrl")?;
    let count = qr_struct.i32_field(2).unwrap_or(12).clamp(1, 120) as u64;
    let interval = qr_struct.i32_field(3).unwrap_or(30).clamp(1, 110) as u64;
    let nonce = qr_struct.str_field(4).unwrap_or_default().to_owned();

    let (ephemeral_priv, ephemeral_pub) = crypto::generate_x25519_keypair()?;
    let link = callback(callback_url, &ephemeral_pub)?;
    progress.qr(qr::rgba(&link)?)?;
    progress.set(Stage::WaitingForPhone)?;

    let started = Instant::now();
    let mut verified = false;
    for i in 0..count {
        progress.check()?;
        match qr_call(
            api,
            "checkQrCodeVerified",
            &wire::args_qr_session(&session),
            &session,
            interval,
        ) {
            Ok(_) => {
                verified = true;
                break;
            }
            Err(error) => {
                if !is_poll_retryable(&error)
                    || i + 1 >= count
                    || started.elapsed() > Duration::from_secs(360)
                {
                    return Err(error::phone_error(error));
                }
            }
        }
    }
    ensure!(verified, error::SignInFailure::Phone);
    progress.scanned()?;
    progress.check()?;

    match qr_call(
        api,
        "verifyCertificate",
        &wire::args_verify_certificate(&session, ""),
        "",
        0,
    ) {
        Ok(_) => {}
        Err(error) => {
            let missing = error
                .downcast_ref::<RpcError>()
                .is_some_and(|e| e.certificate_missing() || e.gateway == 10052);
            ensure!(missing, "certificate check failed: {error}");
            let pin_resp = qr_call(
                api,
                "createPinCode",
                &wire::args_qr_session(&session),
                "",
                0,
            )?;
            let pin = pin_resp
                .as_struct()
                .and_then(|s| s.str_field(1))
                .filter(|s| !s.is_empty())
                .context("missing pinCode")?;
            ensure!(
                (4..=8).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit()),
                "invalid verification PIN format"
            );
            progress.pin(pin)?;
            progress.check()?;
            let pin_started = Instant::now();
            let mut pin_verified = false;
            for i in 0..count {
                progress.check()?;
                match qr_call(
                    api,
                    "checkPinCodeVerified",
                    &wire::args_qr_session(&session),
                    &session,
                    interval,
                ) {
                    Ok(_) => {
                        pin_verified = true;
                        break;
                    }
                    Err(error) => {
                        if !is_poll_retryable(&error)
                            || i + 1 >= count
                            || pin_started.elapsed() > Duration::from_secs(360)
                        {
                            return Err(error::phone_error(error));
                        }
                    }
                }
            }
            ensure!(pin_verified, error::SignInFailure::Phone);
        }
    }

    progress.set(Stage::SigningIn)?;
    let result = qr_call(
        api,
        "qrCodeLoginV2ForSecure",
        &wire::args_qr_code_login_v2_for_secure(&session, "sen", "Linux", true, &nonce),
        "",
        0,
    )?;
    let resp = result
        .as_struct()
        .context("invalid qrCodeLoginV2ForSecure response")?;
    let certificate = resp.str_field(1).map(|s| json!(s)).unwrap_or(Value::Null);
    let mut token = resp
        .struct_field(3)
        .map(wire::decode_token_v3)
        .unwrap_or_else(|| json!({}));
    if token["accessToken"].as_str().is_none_or(|s| s.is_empty()) {
        let fallback = resp
            .str_field(2)
            .filter(|s| !s.is_empty())
            .context("missing accessToken")?;
        token = json!({"accessToken": fallback});
    }
    progress.check()?;

    let meta_map = extract_e2ee_meta(resp).context("missing E2EE keychain metadata")?;
    let meta = Value::Object(meta_map);
    ensure!(
        meta["errorCode"].is_null() || meta["errorCode"].as_str() == Some("SUCCESS"),
        "phone returned an E2EE key-transfer error"
    );
    let peer_pub: [u8; 32] = decode(required(&meta, "publicKey")?)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("phone public-key size"))?;
    let encrypted_keychain = decode(required(&meta, "encryptedKeyChain")?)?;
    let unwrapped = crypto::unwrap_keychain(&ephemeral_priv, &peer_pub, &encrypted_keychain)?;
    let keys: Vec<SessionKey> = unwrapped
        .into_iter()
        .map(|k| SessionKey {
            id: k.key_id,
            version: k.version,
            public_key: STANDARD.encode(k.public_key),
            private_key: Some(STANDARD.encode(k.private_key)),
            exported_key: String::new(),
            rest: Default::default(),
        })
        .collect();

    let mut state = Session {
        format: 2,
        token_v3_issue_result: serde_json::from_value(token)?,
        certificate,
        login_metadata: meta,
        e2ee_keys: keys,
        ..Default::default()
    };
    save_state(state_path, &state)?;
    progress.check()?;
    api.state = state.clone();
    let profile = api.profile()?;
    ensure!(
        profile["mid"].as_str().is_some_and(|s| !s.is_empty()),
        "authenticated profile missing"
    );
    state.profile = serde_json::from_value(profile)?;
    api.state = state.clone();
    save_state(state_path, &state)?;
    progress.check()?;
    validate_keys(api)?;
    progress.set(Stage::Authenticated)
}

pub(crate) fn sign_in_validated<T>(
    state: &Path,
    client_version: &str,
    activity: NetworkActivity,
    cancel: &CancelToken,
    emit: impl Fn(Event),
    validate: impl FnOnce(&Path, Api) -> Result<T>,
) -> Result<T> {
    let ui = NativeLogin { emit, cancel };
    ui.check()?;
    let mut api = Api::new(client_version)?;
    api.http.activity = activity;
    ui.set(Stage::Preparing)?;
    let parent = state
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let probe_parent = parent.to_owned();
    let probe_state = state.to_owned();
    let (send, receive) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let result = (|| -> Result<_> {
            let state = probe_state;
            let parent = probe_parent.as_path();
            let probe_directory = || -> Result<u128> {
                private_directory(parent)?;
                let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
                let probe = state.with_extension(format!("sign-in-{stamp}.check"));
                private_write(&probe, b"sign-in storage check")?;
                fs::remove_file(probe)?;
                Ok(stamp)
            };
            let stamp = probe_directory()
                .context(super::error::SignInFailure::StateDirectory(parent.into()))?;
            crate::credentials::check_writable().context(super::error::SignInFailure::Keyring)?;
            Ok(stamp)
        })();
        let _ = send.send_blocking(result);
    });
    let stamp = futures_lite::future::block_on(futures_lite::future::or(
        async {
            receive
                .recv()
                .await
                .context("sign-in prerequisite worker exited")?
        },
        async {
            cancel.cancelled().await;
            Err(error::SignInFailure::Cancelled.into())
        },
    ))?;
    ui.check()?;
    let staged = state.with_extension(format!("sign-in-{stamp}.json"));
    login_with(&staged, &mut api, &ui)?;
    let validated = validate(&staged, api)?;
    ui.check()?;
    install_session(state, &staged, cancel)
        .context(super::error::SignInFailure::StateDirectory(parent.into()))?;
    Ok(validated)
}

#[cfg(feature = "harness")]
pub fn probe_sign_in(
    state: &Path,
    client_version: &str,
    activity: NetworkActivity,
    cancel: &CancelToken,
    on_qr: impl Fn(&str),
    on_pin: impl Fn(&str),
    on_stage: impl Fn(Stage),
) -> Result<desktop::Client> {
    let mut api = Api::new(client_version)?;
    api.http.activity = activity;
    on_stage(Stage::Preparing);
    let created = qr_call(&mut api, "createSession", &TStruct::new(), "", 0)?;
    let session = created
        .as_struct()
        .and_then(|s| s.str_field(1))
        .filter(|s| !s.is_empty())
        .context("missing authSessionId")?
        .to_owned();
    let qr = qr_call(
        &mut api,
        "createQrCodeForSecure",
        &wire::args_qr_session(&session),
        "",
        0,
    )?;
    let qs = qr.as_struct().context("invalid QR response")?;
    let callback_url = qs.str_field(1).context("missing callbackUrl")?;
    let count = qs.i32_field(2).unwrap_or(12).clamp(1, 120) as u64;
    let interval = qs.i32_field(3).unwrap_or(30).clamp(1, 110) as u64;
    let nonce = qs.str_field(4).unwrap_or_default().to_owned();
    let (ephemeral_priv, ephemeral_pub) = crypto::generate_x25519_keypair()?;
    let link = callback(callback_url, &ephemeral_pub)?;
    on_qr(&link);
    on_stage(Stage::WaitingForPhone);
    let started = Instant::now();
    let mut verified = false;
    for i in 0..count {
        ensure!(!cancel.is_cancelled(), "sign-in cancelled");
        match qr_call(
            &mut api,
            "checkQrCodeVerified",
            &wire::args_qr_session(&session),
            &session,
            interval,
        ) {
            Ok(_) => {
                verified = true;
                break;
            }
            Err(error)
                if is_poll_retryable(&error)
                    && i + 1 < count
                    && started.elapsed() <= Duration::from_secs(360) => {}
            Err(error) => return Err(error::phone_error(error)),
        }
    }
    ensure!(verified, error::SignInFailure::Phone);
    if qr_call(
        &mut api,
        "verifyCertificate",
        &wire::args_verify_certificate(&session, ""),
        "",
        0,
    )
    .is_err()
    {
        let pin_resp = qr_call(
            &mut api,
            "createPinCode",
            &wire::args_qr_session(&session),
            "",
            0,
        )?;
        let pin = pin_resp
            .as_struct()
            .and_then(|s| s.str_field(1))
            .context("missing pinCode")?;
        on_pin(pin);
        let pin_started = Instant::now();
        let mut ok = false;
        for i in 0..count {
            ensure!(!cancel.is_cancelled(), "sign-in cancelled");
            match qr_call(
                &mut api,
                "checkPinCodeVerified",
                &wire::args_qr_session(&session),
                &session,
                interval,
            ) {
                Ok(_) => {
                    ok = true;
                    break;
                }
                Err(error)
                    if is_poll_retryable(&error)
                        && i + 1 < count
                        && pin_started.elapsed() <= Duration::from_secs(360) => {}
                Err(error) => return Err(error::phone_error(error)),
            }
        }
        ensure!(ok, error::SignInFailure::Phone);
    }
    on_stage(Stage::SigningIn);
    let result = qr_call(
        &mut api,
        "qrCodeLoginV2ForSecure",
        &wire::args_qr_code_login_v2_for_secure(&session, "sen", "Linux", true, &nonce),
        "",
        0,
    )?;
    let resp = result.as_struct().context("invalid login response")?;
    let mut token = resp
        .struct_field(3)
        .map(wire::decode_token_v3)
        .unwrap_or_else(|| json!({}));
    if token["accessToken"].as_str().is_none_or(|s| s.is_empty()) {
        token = json!({"accessToken": resp.str_field(2).context("missing accessToken")?});
    }
    let meta = Value::Object(extract_e2ee_meta(resp).context("missing E2EE keychain metadata")?);
    let peer_pub: [u8; 32] = decode(required(&meta, "publicKey")?)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("phone public-key size"))?;
    let enc_kc = decode(required(&meta, "encryptedKeyChain")?)?;
    let keys: Vec<SessionKey> = crypto::unwrap_keychain(&ephemeral_priv, &peer_pub, &enc_kc)?
        .into_iter()
        .map(|k| SessionKey {
            id: k.key_id,
            version: k.version,
            public_key: STANDARD.encode(k.public_key),
            private_key: Some(STANDARD.encode(k.private_key)),
            exported_key: String::new(),
            rest: Default::default(),
        })
        .collect();
    let mut sess = Session {
        format: 2,
        token_v3_issue_result: serde_json::from_value(token)?,
        certificate: resp.str_field(1).map(|s| json!(s)).unwrap_or(Value::Null),
        login_metadata: meta,
        e2ee_keys: keys,
        ..Default::default()
    };
    api.state = sess.clone();
    let profile = api.profile()?;
    sess.profile = serde_json::from_value(profile)?;
    api.state = sess.clone();
    save_state(state, &sess)?;
    let cache_dir = state.parent().unwrap_or(Path::new(".")).join("cache");
    on_stage(Stage::Authenticated);
    desktop::Client::from_api(
        state,
        |mid| {
            Ok(std::sync::Arc::new(std::sync::Mutex::new(
                desktop::assets::ImageCache::new(&cache_dir, mid)?,
            )))
        },
        sess,
        api,
    )
}

pub(crate) fn install_session(state: &Path, staged: &Path, cancel: &CancelToken) -> Result<()> {
    ensure!(
        !cancel.is_cancelled(),
        super::error::SignInFailure::Cancelled
    );
    private_write(state, &fs::read(staged)?)?;
    let _ = fs::remove_file(staged);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::thrift::{struct_fields, t_str, t_struct, write_reply};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn qr_gateway_poll_timeout_keeps_waiting_until_the_scan_event() -> Result<()> {
        use crate::client::http::test_support::{ThriftReply, server_thrift_responses};
        let steps: Vec<(&'static str, ThriftReply)> = vec![
            (
                wire::PATH_QR,
                Box::new(|_| {
                    (
                        200,
                        write_reply(
                            "createSession",
                            &struct_fields([(0, t_struct([(1, t_str("synthetic"))]))]),
                        ),
                    )
                }),
            ),
            (
                wire::PATH_QR,
                Box::new(|_| {
                    (
                        200,
                        write_reply(
                            "createQrCodeForSecure",
                            &struct_fields([(
                                0,
                                t_struct([
                                    (1, t_str("line://au/q/test")),
                                    (2, TValue::I32(2)),
                                    (3, TValue::I32(1)),
                                    (4, t_str("nonce-1")),
                                ]),
                            )]),
                        ),
                    )
                }),
            ),
            (wire::PATH_QR_LP, Box::new(|_| (410, Vec::new()))),
            (
                wire::PATH_QR_LP,
                Box::new(|_| (200, write_reply("checkQrCodeVerified", &TStruct::new()))),
            ),
        ];
        let (http, server) = server_thrift_responses(steps);
        let mut api = Api::without_crypto()?;
        api.http = http;
        let cancel = CancelToken::new();
        let events = std::cell::RefCell::new(Vec::new());
        let ui = NativeLogin {
            emit: |event| {
                if matches!(event, Event::Scanned) {
                    cancel.cancel();
                }
                events.borrow_mut().push(event);
            },
            cancel: &cancel,
        };
        let root = std::env::temp_dir().join(format!("line-qr-poll-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        let error = login_with(&root.join("session.json"), &mut api, &ui).unwrap_err();
        assert_eq!(error.to_string(), "sign-in cancelled");
        assert!(
            events
                .borrow()
                .iter()
                .any(|e| matches!(e, Event::Qr { .. }))
        );
        assert!(events.borrow().iter().any(|e| matches!(e, Event::Scanned)));
        server.join().unwrap();
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn replacement_leaves_only_the_new_session_and_cancellation_never_pairs() -> Result<()> {
        let root = std::env::temp_dir().join(format!("line-pairing-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        let state = root.join("session.json");
        let staged = root.join("new.json");
        private_write(&state, b"old session")?;
        private_write(&staged, b"new session")?;
        install_session(&state, &staged, &CancelToken::new())?;
        assert_eq!(fs::read(&state)?, b"new session");
        assert_eq!(fs::metadata(&state)?.permissions().mode() & 0o777, 0o600);
        private_write(&staged, b"latest session")?;
        install_session(&state, &staged, &CancelToken::new())?;
        assert_eq!(
            fs::read_dir(&root)?.count(),
            1,
            "replaced sessions were kept"
        );
        let cancel = CancelToken::new();
        cancel.cancel();
        private_write(&staged, b"cancelled session")?;
        assert!(install_session(&state, &staged, &cancel).is_err());
        assert_eq!(fs::read(&state)?, b"latest session");
        assert!(
            sign_in_validated(
                &state,
                DEFAULT_CLIENT_VERSION,
                NetworkActivity::default(),
                &{
                    let token = CancelToken::new();
                    token.cancel();
                    token
                },
                |_| panic!("cancelled flow emitted an event"),
                |_, _| Ok(())
            )
            .is_err()
        );
        assert_eq!(fs::read(&state)?, b"latest session");
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
