//! Cancellable `SyncService.sync` long-polling over `/SYNC4`.
//! Credentials never enter arguments or diagnostics.
use super::*;
use crate::client::http::CancelToken;
use crate::client::legy::LegyCipher;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncState {
    Connected,
    Reconnecting,
}
#[derive(Debug)]
pub enum Event {
    State(SyncState),
    Failure {
        error: crate::client::error::Failure,
    },
    Operation(crate::client::operation::RawOperation),
    Resync {
        next_revision: Option<String>,
        complete: async_channel::Sender<std::result::Result<(), crate::client::error::Failure>>,
    },
}

/// Revision is advanced only after the bounded consumer has accepted the event.
pub struct Revisions {
    pub local: u64,
}
impl Revisions {
    pub fn accepts(&self, operation: &Value) -> bool {
        wire_number(&operation["revision"]).is_some_and(|r: u64| r > self.local)
    }
    pub fn commit(&mut self, operation: &Value) {
        if let Some(r) = wire_number(&operation["revision"]) {
            self.local = self.local.max(r);
        }
    }
}

use crate::client::wire_number;

const POLL_TIMEOUT: Duration = Duration::from_secs(60);
const IDLE_DELAY: Duration = Duration::from_millis(200);

pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(2u64.saturating_pow(attempt.clamp(1, 6)).min(60))
}
fn pause(stop: &CancelToken, duration: Duration) {
    async_io::block_on(futures_lite::future::or(stop.cancelled(), async {
        async_io::Timer::after(duration).await;
    }));
}

enum PollOutcome {
    Idle,
    More,
    Resync,
}

/// The stream has its own HTTP connection and borrows authorization from the RPC owner.
pub fn receive_with_auth(
    client_version: &str,
    revision: u64,
    stop: &Arc<CancelToken>,
    authorize: impl FnMut(bool) -> Result<String>,
    deliver: impl FnMut(Event) -> bool,
) -> Result<()> {
    let transport = http::Transport::new(client_version)?;
    let legy = LegyCipher::new()?;
    receive_on(&transport, &legy, revision, stop, authorize, deliver, pause)
}

fn receive_on(
    transport: &http::Transport,
    legy: &LegyCipher,
    revision: u64,
    stop: &Arc<CancelToken>,
    mut authorize: impl FnMut(bool) -> Result<String>,
    mut deliver: impl FnMut(Event) -> bool,
    mut wait: impl FnMut(&CancelToken, Duration),
) -> Result<()> {
    set_request_cancel(stop.clone());
    let mut revisions = Revisions { local: revision };
    let mut global_rev: i64 = 0;
    let mut individual_rev: i64 = 0;
    let mut refreshed_once = false;
    let mut attempt = 0u32;

    while !stop.is_cancelled() {
        let token = authorize(false)?;
        let result = poll_once(
            transport,
            legy,
            &token,
            &mut revisions,
            &mut global_rev,
            &mut individual_rev,
            stop,
            &mut deliver,
        );
        if stop.is_cancelled() {
            break;
        }
        if crate::client::error::needs_refresh(&result) {
            if refreshed_once {
                deliver(Event::Failure {
                    error: crate::client::error::Failure::SignedOut(
                        crate::client::error::SignOutReason::TokenRefresh,
                    ),
                });
                return Ok(());
            }
            match authorize(true) {
                Ok(_) => {
                    refreshed_once = true;
                    continue;
                }
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let error = crate::client::error::classify(&error);
                    let terminal = matches!(error, crate::client::error::Failure::SignedOut(_));
                    if !deliver(Event::Failure { error }) || terminal {
                        break;
                    }
                    wait(stop, backoff(attempt));
                    continue;
                }
            }
        }
        match result {
            Ok(PollOutcome::More) => {
                refreshed_once = false;
                attempt = 0;
            }
            Ok(PollOutcome::Idle) => {
                refreshed_once = false;
                attempt = 0;
                wait(stop, IDLE_DELAY);
            }
            Ok(PollOutcome::Resync) => {
                refreshed_once = false;
                attempt = 0;
            }
            Err(error) => {
                if error::find_source::<error::Cancelled>(&error).is_some() {
                    break;
                }
                attempt = attempt.saturating_add(1);
                let error = crate::client::error::classify(&error);
                let terminal = matches!(error, crate::client::error::Failure::SignedOut(_));
                if !deliver(Event::Failure { error }) || terminal {
                    break;
                }
                wait(stop, backoff(attempt));
                if !stop.is_cancelled() && !deliver(Event::State(SyncState::Reconnecting)) {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn poll_once(
    transport: &http::Transport,
    legy: &LegyCipher,
    access: &str,
    revisions: &mut Revisions,
    global_rev: &mut i64,
    individual_rev: &mut i64,
    stop: &Arc<CancelToken>,
    deliver: &mut impl FnMut(Event) -> bool,
) -> Result<PollOutcome> {
    let args = wire::args_sync(revisions.local as i64, 100, *global_rev, *individual_rev);
    let payload = thrift::write_call("sync", &args);
    let result = if legy::uses_encrypted_transport(wire::PATH_SYNC, access) {
        let wrapped = legy.encrypt_request(wire::PATH_SYNC, access, &payload);
        let headers = [
            ("x-line-application", transport.application.as_str()),
            ("x-le", "7"),
            ("x-lap", legy::LEGY_LAP),
            ("x-lpv", "1"),
            ("x-lcs", legy.x_lcs()),
            ("user-agent", transport.user_agent.as_str()),
            ("content-type", "application/x-thrift"),
            ("x-lal", "en_US"),
            ("x-lhm", "POST"),
            ("accept", "*/*"),
        ];
        transport
            .request_bytes_cancellable(
                &transport.enc_url,
                bytes::Bytes::from(wrapped),
                &headers,
                Some(stop.clone()),
                POLL_TIMEOUT,
            )
            .and_then(|(status, resp_headers, body)| {
                let (inner, inner_body) = legy.decrypt_response(&body)?;
                let mut merged = resp_headers;
                for (k, v) in inner {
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
                Ok((inner_status, inner_body))
            })
    } else {
        let headers = [
            ("content-type", "application/x-thrift"),
            ("accept", "application/x-thrift"),
            ("x-line-application", transport.application.as_str()),
            ("user-agent", transport.user_agent.as_str()),
            ("x-lal", "en_US"),
            ("x-lpv", "1"),
            ("x-lhm", "POST"),
            ("x-line-access", legy::resolve_access_token(access)),
        ];
        transport
            .request_bytes_cancellable(
                wire::PATH_SYNC,
                bytes::Bytes::from(payload),
                &headers,
                Some(stop.clone()),
                POLL_TIMEOUT,
            )
            .map(|(status, _headers, body)| (status, body))
    };

    let (status, body) = match result {
        Ok(pair) => pair,
        Err(err)
            if error::find_source::<error::TransportFailure>(&err)
                .is_some_and(|t| matches!(t.source, http::TransportError::Timeout)) =>
        {
            if !deliver(Event::State(SyncState::Connected)) {
                stop.cancel();
            }
            return Ok(PollOutcome::Idle);
        }
        Err(err) => return Err(err),
    };

    let response = decode_thrift_reply(wire::PATH_SYNC, "sync", status, &body)?;
    if !deliver(Event::State(SyncState::Connected)) {
        stop.cancel();
        return Ok(PollOutcome::Idle);
    }
    let Some(s) = response.as_struct() else {
        return Ok(PollOutcome::Idle);
    };

    // Full sync response (field 2).
    if let Some(full) = s.struct_field(2) {
        let next = full.i64_field(2).map(|r| r.to_string());
        let (tx, rx) = async_channel::bounded(1);
        if !deliver(Event::Resync {
            next_revision: next.clone(),
            complete: tx,
        }) {
            stop.cancel();
            return Ok(PollOutcome::Resync);
        }
        match stop.recv(&rx) {
            Some(Ok(())) => {}
            Some(Err(error)) => return Err(error.into()),
            None if stop.is_cancelled() => return Ok(PollOutcome::Resync),
            None => {
                return Err(error::Failure::Bug("resync worker disconnected".into()).into());
            }
        }
        if let Some(next) = next.and_then(|v| v.parse().ok()) {
            revisions.local = next;
        }
        return Ok(PollOutcome::Resync);
    }

    // Partial full sync response (field 3).
    if s.struct_field(3).is_some() {
        let (tx, rx) = async_channel::bounded(1);
        if !deliver(Event::Resync {
            next_revision: None,
            complete: tx,
        }) {
            stop.cancel();
            return Ok(PollOutcome::Resync);
        }
        match stop.recv(&rx) {
            Some(Ok(())) => {}
            Some(Err(error)) => return Err(error.into()),
            None if stop.is_cancelled() => return Ok(PollOutcome::Resync),
            None => {
                return Err(error::Failure::Bug("resync worker disconnected".into()).into());
            }
        }
        return Ok(PollOutcome::Resync);
    }

    // Operation response (field 1).
    let Some(op_resp) = s.struct_field(1) else {
        return Ok(PollOutcome::Idle);
    };
    if let Some(g) = op_resp.struct_field(3).and_then(|g| g.i64_field(2)) {
        *global_rev = (*global_rev).max(g);
    }
    if let Some(ind) = op_resp.struct_field(4).and_then(|i| i.i64_field(2)) {
        *individual_rev = (*individual_rev).max(ind);
    }
    let has_more = op_resp.bool_field(2).unwrap_or(false);
    if let Some(ops) = op_resp.list_field(1) {
        for op_val in ops {
            if stop.is_cancelled() {
                break;
            }
            let Some(op_struct) = op_val.as_struct() else {
                continue;
            };
            let data = wire::decode_operation(op_struct);
            if revisions.accepts(&data) {
                if !deliver(Event::Operation(data.clone().into())) {
                    stop.cancel();
                    return Ok(PollOutcome::Idle);
                }
                revisions.commit(&data);
            }
        }
    }
    Ok(if has_more {
        PollOutcome::More
    } else {
        PollOutcome::Idle
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_and_older_operations_do_not_advance_or_redeliver() {
        let mut r = Revisions { local: 10 };
        assert!(!r.accepts(&json!({"revision": 10})));
        assert!(!r.accepts(&json!({"revision": 9})));
        assert!(r.accepts(&json!({"revision": "11"})));
        r.commit(&json!({"revision": "11"}));
        assert_eq!(r.local, 11);
        r.commit(&json!({"revision": 9}));
        assert_eq!(r.local, 11);
    }
    #[test]
    fn reconnect_delay_is_exponential_and_capped() {
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(99), Duration::from_secs(60));
    }
}

#[cfg(test)]
mod stream_tests;
