use super::*;
use crate::client::http::test_support::{ThriftReply, server_thrift_responses};
use crate::client::thrift::{TValue, WireType, struct_fields, t_struct, write_reply};

fn op_response(ops: Vec<TValue>, has_more: bool, global_rev: i64, ind_rev: i64) -> Vec<u8> {
    let resp = t_struct([(
        1,
        t_struct([
            (1, TValue::List(WireType::Struct, ops)),
            (2, TValue::Bool(has_more)),
            (3, t_struct([(2, TValue::I64(global_rev))])),
            (4, t_struct([(2, TValue::I64(ind_rev))])),
        ]),
    )]);
    write_reply("sync", &struct_fields([(0, resp)]))
}

fn full_sync_response(next_rev: i64) -> Vec<u8> {
    let resp = t_struct([(2, t_struct([(2, TValue::I64(next_rev))]))]);
    write_reply("sync", &struct_fields([(0, resp)]))
}

fn talk_err(code: i32) -> Vec<u8> {
    write_reply(
        "sync",
        &struct_fields([(1, t_struct([(1, TValue::I32(code))]))]),
    )
}

#[test]
fn delivers_operations_in_order_and_advances_revisions() -> Result<()> {
    let op1 = t_struct([(1, TValue::I64(13)), (3, TValue::I32(26))]);
    let op2 = t_struct([(1, TValue::I64(14)), (3, TValue::I32(26))]);
    let dup = t_struct([(1, TValue::I64(13)), (3, TValue::I32(26))]);
    let steps: Vec<(&'static str, ThriftReply)> = vec![(
        wire::PATH_SYNC,
        Box::new(move |_| (200, op_response(vec![op1, dup, op2], false, 5, 9))),
    )];
    let (transport, server) = server_thrift_responses(steps);
    let legy = LegyCipher::new()?;
    let stop = Arc::new(CancelToken::new());
    let mut revs = Vec::new();
    receive_on(
        &transport,
        &legy,
        12,
        &stop,
        |_| Ok("synthetic-token".into()),
        |event| {
            if let Event::Operation(op) = event {
                let r = wire_number::<u64>(&op.data["revision"]).unwrap();
                revs.push(r);
                if r == 14 {
                    stop.cancel();
                }
            }
            true
        },
        |_, _| {},
    )?;
    assert_eq!(revs, [13, 14]);
    server.join().unwrap();
    Ok(())
}

#[test]
fn full_sync_waits_for_completion_and_advances_revision() -> Result<()> {
    let op = t_struct([(1, TValue::I64(101)), (3, TValue::I32(26))]);
    let steps: Vec<(&'static str, ThriftReply)> = vec![
        (
            wire::PATH_SYNC,
            Box::new(|_| (200, full_sync_response(100))),
        ),
        (
            wire::PATH_SYNC,
            Box::new(move |_| (200, op_response(vec![op], false, 1, 1))),
        ),
    ];
    let (transport, server) = server_thrift_responses(steps);
    let legy = LegyCipher::new()?;
    let stop = Arc::new(CancelToken::new());
    let mut resync_revs = Vec::new();
    let mut ops = Vec::new();
    receive_on(
        &transport,
        &legy,
        12,
        &stop,
        |_| Ok("synthetic-token".into()),
        |event| {
            match event {
                Event::Resync {
                    next_revision,
                    complete,
                } => {
                    resync_revs.push(next_revision);
                    complete.send_blocking(Ok(())).unwrap();
                }
                Event::Operation(op) => {
                    ops.push(wire_number::<u64>(&op.data["revision"]).unwrap());
                    stop.cancel();
                }
                _ => {}
            }
            true
        },
        |_, _| {},
    )?;
    assert_eq!(resync_revs, [Some("100".into())]);
    assert_eq!(ops, [101]);
    server.join().unwrap();
    Ok(())
}

#[test]
fn repeated_sync_expiry_signs_out_after_one_refresh() -> Result<()> {
    let steps: Vec<(&'static str, ThriftReply)> = vec![
        (wire::PATH_SYNC, Box::new(|_| (200, talk_err(119)))),
        (wire::PATH_SYNC, Box::new(|_| (200, talk_err(119)))),
    ];
    let (transport, server) = server_thrift_responses(steps);
    let legy = LegyCipher::new()?;
    let mut authorizations = Vec::new();
    let mut failures = Vec::new();
    receive_on(
        &transport,
        &legy,
        12,
        &Arc::new(CancelToken::new()),
        |refresh| {
            authorizations.push(refresh);
            Ok("synthetic-token".into())
        },
        |event| {
            if let Event::Failure { error } = event {
                failures.push(error);
            }
            true
        },
        |_, _| panic!("terminal authentication failure retried"),
    )?;
    server.join().unwrap();
    assert_eq!(authorizations, [false, true, false]);
    assert_eq!(
        failures,
        [crate::client::error::Failure::SignedOut(
            crate::client::error::SignOutReason::TokenRefresh
        )]
    );
    Ok(())
}

#[test]
fn transient_error_backs_off_and_emits_reconnecting() -> Result<()> {
    let op = t_struct([(1, TValue::I64(13)), (3, TValue::I32(26))]);
    let steps: Vec<(&'static str, ThriftReply)> = vec![
        (wire::PATH_SYNC, Box::new(|_| (503, Vec::new()))),
        (
            wire::PATH_SYNC,
            Box::new(move |_| (200, op_response(vec![op], false, 0, 0))),
        ),
    ];
    let (transport, server) = server_thrift_responses(steps);
    let legy = LegyCipher::new()?;
    let stop = Arc::new(CancelToken::new());
    let mut waits = Vec::new();
    let mut saw_reconnect = false;
    receive_on(
        &transport,
        &legy,
        12,
        &stop,
        |_| Ok("synthetic-token".into()),
        |event| {
            match event {
                Event::State(SyncState::Reconnecting) => saw_reconnect = true,
                Event::Operation(_) => stop.cancel(),
                _ => {}
            }
            true
        },
        |_, delay| waits.push(delay),
    )?;
    assert!(saw_reconnect);
    assert_eq!(waits, [Duration::from_secs(2)]);
    server.join().unwrap();
    Ok(())
}
