//! Native PC LEGY Thrift client protocol (`DESKTOPMAC`).
//! Pure-Rust X25519 / Letter Sealing V1 & V2, Apache Thrift Compact, LEGY encryption, and QR encoding.
pub mod crypto;
pub mod desktop;
mod e2ee;
pub mod emoji_font;
pub mod error;
#[cfg(feature = "harness")]
pub mod harness;
pub mod http;
pub mod legy;
pub mod operation;
pub mod pairing;
mod qr;
pub mod thrift;
pub mod wire;

use crate::client::thrift::{Reply, TStruct, TStructExt, TValue};
#[cfg(feature = "harness")]
use crate::runtime::{Call, Runtime};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use error::RpcError;
use serde_json::{Value, json};
#[cfg(feature = "harness")]
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const BASE: &str = legy::LEGY_HOST;
pub const DEFAULT_CLIENT_VERSION: &str = "26.2.0";

pub(crate) fn application_header(version: &str) -> String {
    format!("DESKTOPMAC\t{version}\tMAC\t13.0.0")
}

pub(crate) fn private_write(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    private_directory(parent)?;
    let name = path
        .file_name()
        .context("output filename")?
        .to_string_lossy();
    let temp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
thread_local! { static REQUEST_CANCEL: std::cell::RefCell<Option<std::sync::Arc<crate::client::http::CancelToken>>> = const { std::cell::RefCell::new(None) }; }
pub(crate) fn set_request_cancel(cancel: std::sync::Arc<crate::client::http::CancelToken>) {
    REQUEST_CANCEL.with(|slot| *slot.borrow_mut() = Some(cancel));
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Session {
    #[serde(default)]
    format: u32,
    token_v3_issue_result: Tokens,
    #[serde(default)]
    certificate: Value,
    #[serde(default)]
    login_metadata: Value,
    e2ee_keys: Vec<SessionKey>,
    profile: Profile,
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Profile {
    mid: String,
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Tokens {
    #[serde(rename = "accessToken")]
    access_token: String,
    #[serde(
        rename = "refreshToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    refresh_token: Option<String>,
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SessionKey {
    id: u64,
    #[serde(default)]
    version: u32,
    public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    private_key: Option<String>,
    #[serde(default)]
    exported_key: String,
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}

pub(crate) fn private_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => {}
        Err(error) => return Err(error.into()),
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub(crate) struct Api {
    pub(in crate::client) http: http::Transport,
    pub(in crate::client) legy: legy::LegyCipher,
    key_cache: std::collections::HashMap<String, Value>,
    channels: std::collections::HashMap<e2ee::Channel, ([u8; 32], u64)>,
    channel_tick: u64,
    state: Session,
    session_path: Option<PathBuf>,
    stream_access: std::sync::Arc<std::sync::RwLock<String>>,
}
impl Api {
    pub(crate) fn new(client_version: &str) -> Result<Self> {
        Ok(Self {
            http: http::Transport::new(client_version)?,
            legy: legy::LegyCipher::new()?,
            key_cache: Default::default(),
            channels: Default::default(),
            channel_tick: 0,
            state: Session::default(),
            session_path: None,
            stream_access: Default::default(),
        })
    }
    #[cfg(test)]
    fn without_crypto() -> Result<Self> {
        Self::new(DEFAULT_CLIENT_VERSION)
    }
    fn cached_channel(&mut self, key: &e2ee::Channel) -> Option<[u8; 32]> {
        self.channel_tick += 1;
        let entry = self.channels.get_mut(key)?;
        entry.1 = self.channel_tick;
        Some(entry.0)
    }
    fn cache_channel(&mut self, key: e2ee::Channel, secret: [u8; 32]) {
        const MAX_CHANNELS: usize = 64;
        if self.channels.len() >= MAX_CHANNELS
            && let Some(oldest) = self
                .channels
                .iter()
                .min_by_key(|(_, (_, tick))| tick)
                .map(|(key, _)| key.clone())
        {
            self.channels.remove(&oldest);
        }
        self.channel_tick += 1;
        self.channels.insert(key, (secret, self.channel_tick));
    }

    pub(crate) fn call_thrift(
        &mut self,
        path: &str,
        method: &str,
        args: &TStruct,
        access_token: &str,
        extra_headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<TValue> {
        let payload = thrift::write_call(method, args);
        let (http_status, resp_headers, body) =
            if legy::uses_encrypted_transport(path, access_token) {
                let wrapped = self.legy.encrypt_request(path, access_token, &payload);
                let outer_headers = [
                    ("x-line-application", self.http.application.as_str()),
                    ("x-le", "7"),
                    ("x-lap", legy::LEGY_LAP),
                    ("x-lpv", "1"),
                    ("x-lcs", self.legy.x_lcs()),
                    ("user-agent", self.http.user_agent.as_str()),
                    ("content-type", "application/x-thrift"),
                    ("x-lal", "en_US"),
                    ("x-lhm", "POST"),
                    ("accept", "*/*"),
                ];
                let (status, outer_resp_headers, resp_bytes) = self.http.request_bytes(
                    &self.http.enc_url,
                    bytes::Bytes::from(wrapped),
                    &outer_headers,
                    timeout,
                )?;
                let (inner_headers, inner_body) = self.legy.decrypt_response(&resp_bytes)?;
                let mut merged = outer_resp_headers;
                for (k, v) in inner_headers {
                    if let (Ok(name), Ok(val)) = (
                        hyper::header::HeaderName::from_bytes(k.as_bytes()),
                        hyper::header::HeaderValue::from_str(&v),
                    ) {
                        merged.insert(name, val);
                    }
                }
                let inner_status = merged
                    .get("x-lc")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u16>().ok())
                    .filter(|&c| c != 200)
                    .unwrap_or(status);
                (inner_status, merged, inner_body)
            } else {
                let mut headers = vec![
                    ("content-type", "application/x-thrift"),
                    ("accept", "application/x-thrift"),
                    ("x-line-application", self.http.application.as_str()),
                    ("user-agent", self.http.user_agent.as_str()),
                    ("x-lal", "en_US"),
                    ("x-lpv", "1"),
                    ("x-lhm", "POST"),
                ];
                if !access_token.is_empty() {
                    headers.push(("x-line-access", legy::resolve_access_token(access_token)));
                }
                headers.extend_from_slice(extra_headers);
                self.http
                    .request_bytes(path, bytes::Bytes::from(payload), &headers, timeout)?
            };

        if let Some(next_token) = resp_headers
            .get("x-line-next-access")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            && next_token != self.state.token_v3_issue_result.access_token
        {
            self.state.token_v3_issue_result.access_token = next_token.to_owned();
            if let Some(path) = &self.session_path {
                let _ = save_state(path, &self.state);
            }
            *self.stream_access.write().unwrap() = next_token.to_owned();
        }

        decode_thrift_reply(path, method, http_status, &body)
    }

    pub(crate) fn call_auth(&mut self, path: &str, method: &str, args: &TStruct) -> Result<TValue> {
        let token = access(&self.state)
            .map_err(|_| error::Failure::SignedOut(error::SignOutReason::NoSession))?
            .to_owned();
        let result = self.call_thrift(path, method, args, &token, &[], Duration::from_secs(30));
        if !error::needs_refresh(&result) {
            return result;
        }
        self.refresh_session()?;
        let token = access(&self.state)?.to_owned();
        let result = self.call_thrift(path, method, args, &token, &[], Duration::from_secs(30));
        if error::needs_refresh(&result) {
            Err(error::Failure::SignedOut(error::SignOutReason::TokenRefresh).into())
        } else {
            result
        }
    }

    pub(crate) fn call_talk(&mut self, method: &str, args: &TStruct) -> Result<TValue> {
        self.call_auth(wire::PATH_TALK, method, args)
    }

    pub(crate) fn profile(&mut self) -> Result<Value> {
        let val = self.call_talk("getProfile", &wire::args_get_profile())?;
        Ok(val
            .as_struct()
            .map(wire::decode_profile)
            .unwrap_or_else(|| json!({})))
    }

    pub(crate) fn refresh_session(&mut self) -> Result<()> {
        let token = self
            .state
            .token_v3_issue_result
            .refresh_token
            .as_deref()
            .filter(|token| !token.is_empty())
            .ok_or(error::Failure::SignedOut(
                error::SignOutReason::TokenRefresh,
            ))?
            .to_owned();
        let access = access(&self.state)?.to_owned();
        let args = wire::args_refresh(&token);
        let result = self.call_thrift(
            wire::PATH_TOKEN_REFRESH,
            "refresh",
            &args,
            &access,
            &[],
            Duration::from_secs(30),
        );
        let result = if result
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<RpcError>())
            .is_some_and(RpcError::retry_refresh)
        {
            self.call_thrift(
                wire::PATH_TOKEN_REFRESH,
                "refresh",
                &args,
                &access,
                &[],
                Duration::from_secs(30),
            )
        } else {
            result
        };
        let value = result.map_err(|error| {
            if error
                .downcast_ref::<RpcError>()
                .is_some_and(RpcError::refresh_rejected)
            {
                anyhow::Error::new(error::Failure::SignedOut(
                    error::SignOutReason::TokenRefresh,
                ))
            } else {
                error
            }
        })?;
        let s = value
            .as_struct()
            .ok_or(error::Failure::Bug("refresh token response".into()))?;
        let new_access = s
            .str_field(1)
            .filter(|t| !t.is_empty())
            .ok_or(error::Failure::Bug("refresh missing access token".into()))?
            .to_owned();
        self.state.token_v3_issue_result.access_token = new_access.clone();
        if let Some(refresh) = s.str_field(5).filter(|t| !t.is_empty()) {
            self.state.token_v3_issue_result.refresh_token = Some(refresh.into());
        }
        if let Some(dur) = s.i64_field(2) {
            self.state
                .token_v3_issue_result
                .rest
                .insert("durationUntilRefreshInSec".into(), json!(dur));
        }
        if let Some(iat) = s.i64_field(4) {
            self.state
                .token_v3_issue_result
                .rest
                .insert("tokenIssueTimeEpochSec".into(), json!(iat));
        }
        if let Some(path) = &self.session_path {
            save_state(path, &self.state)?;
        }
        *self.stream_access.write().unwrap() = new_access;
        Ok(())
    }
}

pub(crate) fn decode_thrift_reply(
    path: &str,
    method: &str,
    http: u16,
    bytes: &[u8],
) -> Result<TValue> {
    if bytes.is_empty() {
        if http == 200 {
            return Ok(TValue::Struct(TStruct::new()));
        }
        return Err(RpcError {
            gateway: 0,
            method: method.into(),
            http,
            code: 0,
            status: 0,
        }
        .into());
    }
    let reply = match thrift::read_reply(bytes) {
        Ok(r) => r,
        Err(_) if http != 200 => {
            return Err(RpcError {
                gateway: 0,
                method: method.into(),
                http,
                code: 0,
                status: 0,
            }
            .into());
        }
        Err(_) => {
            return Err(error::Failure::Bug(format!(
                "response decode failed: status={http} body-length={}",
                bytes.len()
            ))
            .into());
        }
    };
    match reply {
        Reply::ApplicationException { .. } => Err(RpcError {
            gateway: error::UNKNOWN_GATEWAY,
            method: method.into(),
            http,
            code: 0,
            status: 0,
        }
        .into()),
        Reply::Ok(mut s) => {
            if let Some(ok) = s.remove(&0) {
                return Ok(ok);
            }
            if s.is_empty() {
                return Ok(TValue::Struct(TStruct::new()));
            }
            let exc = s.get(&1).or_else(|| s.get(&2)).and_then(TValue::as_struct);
            let exc_code = exc.and_then(|e| e.i32_field(1)).unwrap_or(0) as i64;
            let (gateway, code) = if path == wire::PATH_TOKEN_REFRESH {
                let gw = match exc_code {
                    1000 => 10201,
                    1001 => 10202,
                    _ => error::UNKNOWN_GATEWAY,
                };
                (gw, 0)
            } else if path == wire::PATH_QR || path == wire::PATH_QR_LP {
                (10052, exc_code)
            } else {
                (error::TALK_EXCEPTION, exc_code)
            };
            Err(RpcError {
                gateway,
                method: method.into(),
                http,
                code,
                status: i64::from(http),
            }
            .into())
        }
    }
}

fn decode(value: &str) -> Result<Vec<u8>> {
    use base64::{
        alphabet,
        engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    };
    const WIRE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let value: Vec<_> = value
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c))
        .collect();
    WIRE.decode(value).context("invalid base64 key material")
}
pub(crate) fn wire_number<T>(value: &Value) -> Option<T>
where
    T: TryFrom<i64> + TryFrom<u64> + std::str::FromStr,
{
    match value {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n
            .as_i64()
            .and_then(|n| T::try_from(n).ok())
            .or_else(|| n.as_u64().and_then(|n| T::try_from(n).ok())),
        _ => None,
    }
}
fn required<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(error::Failure::Bug("decode".into()))
        .with_context(|| format!("missing {field}"))
}
fn callback(base: &str, public: &[u8]) -> Result<String> {
    ensure!(
        (base.starts_with("line://") || base.starts_with("https://"))
            && !base.contains(['\r', '\n', '#']),
        "invalid QR callback URL"
    );
    Ok(format!(
        "{base}{}secret={}&e2eeVersion=1",
        if base.contains('?') { "&" } else { "?" },
        percent_encoding::utf8_percent_encode(
            &STANDARD.encode(public),
            percent_encoding::NON_ALPHANUMERIC
        )
    ))
}
fn save_state(path: &Path, state: &Session) -> Result<()> {
    crate::credentials::save(path, &serde_json::to_value(state)?)
}
fn access(state: &Session) -> Result<&str> {
    ensure!(
        !state.token_v3_issue_result.access_token.is_empty(),
        error::SignInFailure::SavedSession
    );
    Ok(&state.token_v3_issue_result.access_token)
}
fn key_private_bytes(key: &SessionKey) -> Result<[u8; 32]> {
    let encoded = key
        .private_key
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or(error::SignInFailure::SavedSession)?;
    decode(encoded)?
        .try_into()
        .map_err(|_| error::SignInFailure::SavedSession.into())
}
fn validate_keys(api: &mut Api) -> Result<()> {
    ensure!(
        api.state.format >= 2,
        error::SignInFailure::LegacyChromeSession
    );
    ensure!(!api.state.e2ee_keys.is_empty(), "no saved E2EE keys");
    for key in &api.state.e2ee_keys {
        let priv_bytes = key_private_bytes(key)?;
        let pub_bytes = decode(&key.public_key)?;
        ensure!(
            pub_bytes.len() == 32 && crypto::x25519_base(&priv_bytes).as_slice() == pub_bytes,
            "restored key mismatch"
        );
    }
    Ok(())
}

/// Explicit, request-scoped transport activity shared with detached upload work.
#[derive(Clone, Default)]
pub struct NetworkActivity(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl NetworkActivity {
    pub(crate) fn record(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn touched(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(feature = "harness")]
pub const TOKEN: &str = "wODdrvWqmdP4Zliay-iF3cz3KZcK0ekrial868apg06TXeCo7A1hIQO0ESElHg6D";

#[cfg(feature = "harness")]
pub struct SigningKey {
    hmac: u32,
    derived: u32,
}
#[cfg(feature = "harness")]
impl SigningKey {
    pub fn destroy(self, rt: &mut Runtime) -> Result<()> {
        rt.destroy("Hmac", self.hmac)?;
        rt.destroy("SecureKey", self.derived)
    }
}
#[cfg(feature = "harness")]
pub fn signing_key(rt: &mut Runtime, access: &str, client_version: &str) -> Result<SigningKey> {
    let token = rt.string(TOKEN)?;
    let sk = rt.static_call(Call::SecureKeyLoadToken, &[token])?;
    rt.free_string(token)?;
    let cv = rt.bytes(&Sha256::digest(client_version.as_bytes()));
    let at = rt.bytes(&Sha256::digest(access.as_bytes()));
    let dk = rt.method(Call::SecureKeyDeriveKey, sk, &[cv, at])?;
    rt.release(cv)?;
    rt.release(at)?;
    let hmac = rt.construct(Call::HmacNew, &[dk as u64])?;
    rt.destroy("SecureKey", sk)?;
    Ok(SigningKey { hmac, derived: dk })
}
#[cfg(feature = "harness")]
pub fn sign(rt: &mut Runtime, key: &SigningKey, path: &str, body: &str) -> Result<String> {
    let msg = rt.bytes(format!("{path}{body}").as_bytes());
    let out = rt.method(Call::HmacDigest, key.hmac, &[msg])?;
    rt.release(msg)?;
    Ok(STANDARD.encode(rt.output(out)?))
}

#[cfg(test)]
pub(crate) fn decode_response(
    path: &str,
    http: u16,
    bytes: &[u8],
) -> anyhow::Result<serde_json::Value> {
    let response: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(response) => response,
        Err(_) if http != 200 => {
            return Err(RpcError {
                gateway: 0,
                method: path.rsplit('/').next().unwrap_or("RPC").into(),
                http,
                code: 0,
                status: 0,
            }
            .into());
        }
        Err(_) => {
            return Err(error::Failure::Bug(format!(
                "response decode failed: status={http} body-length={}",
                bytes.len()
            ))
            .into());
        }
    };
    if http == 200 && response["message"] == "OK" {
        return Ok(response
            .get("data")
            .cloned()
            .unwrap_or(serde_json::Value::Null));
    }
    let gateway = response["code"].as_i64().unwrap_or(if http == 200 {
        error::UNKNOWN_GATEWAY
    } else {
        0
    });
    let code = if gateway == error::TALK_EXCEPTION {
        response["data"]["code"]
            .as_i64()
            .ok_or(error::Failure::Bug("missing TalkException code".into()))?
    } else {
        0
    };
    Err(RpcError {
        gateway,
        method: path.rsplit('/').next().unwrap_or("RPC").into(),
        http,
        code,
        status: response["data"]["statusCode"].as_i64().unwrap_or(0),
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_directory_forces_only_the_final_directory() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("line-private-dir-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        let parent = root.join("ancestor");
        let final_dir = parent.join("private");
        private_directory(&final_dir)?;
        assert_eq!(
            fs::metadata(&final_dir)?.permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&parent)?.permissions().mode() & 0o777,
            fs::metadata(&root)?.permissions().mode() & 0o777
        );
        fs::set_permissions(&final_dir, fs::Permissions::from_mode(0o755))?;
        private_directory(&final_dir)?;
        assert_eq!(
            fs::metadata(&final_dir)?.permissions().mode() & 0o777,
            0o700
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }
    #[test]
    fn qr_callback_encodes_public_key_as_query_parameter() {
        let url = callback("line://au/q/test?session=abc", &[0xfb; 32]).unwrap();
        assert!(url.starts_with("line://au/q/test?session=abc&secret="));
        assert!(url.contains("%2B"));
        assert!(url.ends_with("&e2eeVersion=1"));
        assert!(callback("file:///tmp/test", &[0; 32]).is_err());
    }
    #[test]
    fn old_chrome_session_fixtures_deserialize_and_prompt_relogin() -> Result<()> {
        for raw in [
            include_str!("../fixtures/session-current.json"),
            include_str!("../fixtures/session-pre-format.json"),
        ] {
            let value: Value = serde_json::from_str(raw)?;
            let session: Session = serde_json::from_value(value.clone())?;
            let roundtrip = serde_json::to_value(&session)?;
            assert_eq!(
                roundtrip["token_v3_issue_result"]["accessToken"],
                value["token_v3_issue_result"]["accessToken"]
            );
            let mut api = Api::without_crypto()?;
            api.state = session;
            let err = validate_keys(&mut api).unwrap_err();
            assert_eq!(
                err.downcast_ref::<error::SignInFailure>(),
                Some(&error::SignInFailure::LegacyChromeSession)
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod wire_base64_tests {
    use super::*;
    #[test]
    fn wire_base64_accepts_atob_padding_and_whitespace() {
        for encoded in ["AQI=", "AQI", " A\tQ\nI\r=\u{000c}"] {
            assert_eq!(decode(encoded).unwrap(), [1, 2]);
        }
        assert_eq!(decode("AR==").unwrap(), [1]);
        assert!(decode("A").is_err());
        assert!(decode("AQI-_").is_err());
    }
}
