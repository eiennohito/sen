use super::*;
use crate::client::thrift::{WireType, struct_fields, t_str, t_struct};

type Reply = Box<dyn FnOnce(&TStruct) -> Result<TValue>>;

fn chats(ids: Vec<String>) -> (&'static str, Reply) {
    (
        "getChats",
        Box::new(move |args| {
            let req = args.struct_field(1).unwrap();
            assert_eq!(req.bool_field(2), Some(true));
            assert_eq!(req.bool_field(3), Some(true));
            assert_eq!(args.i32_field(2), Some(1));
            let mut member_entries = Vec::new();
            for id in ids {
                member_entries.push((t_str(id), TValue::I64(1)));
            }
            let chat = t_struct([
                (2, t_str("c00000000000000000000000000000001")),
                (
                    8,
                    t_struct([(
                        1,
                        t_struct([(
                            4,
                            TValue::Map(WireType::Binary, WireType::I64, member_entries),
                        )]),
                    )]),
                ),
            ]);
            Ok(t_struct([(1, TValue::List(WireType::Struct, vec![chat]))]))
        }),
    )
}

fn contacts(count: usize, absent: &'static str) -> (&'static str, Reply) {
    (
        "getContactsV2",
        Box::new(move |args| {
            let req = args.struct_field(1).unwrap();
            let ids = req.list_field(1).unwrap();
            assert_eq!(ids.len(), count);
            let entries = ids
                .iter()
                .filter_map(|id| {
                    let id = id.as_str().unwrap();
                    (id != absent).then(|| {
                        (
                            t_str(id),
                            t_struct([(
                                3,
                                t_struct([
                                    (1, t_str(id)),
                                    (22, t_str(id)),
                                    (37, t_str("/member-avatar")),
                                ]),
                            )]),
                        )
                    })
                })
                .collect();
            Ok(t_struct([(
                1,
                TValue::Map(WireType::Binary, WireType::Struct, entries),
            )]))
        }),
    )
}

#[test]
fn batches_members_at_100() {
    let mut ids: Vec<String> = (0..201).map(|i| format!("u{:032x}", i + 1000)).collect();
    ids.push("u00000000000000000000000000000001".into());
    let mut rpc = rpc(vec![
        chats(ids),
        contacts(100, ""),
        contacts(100, ""),
        contacts(2, ""),
    ]);
    let members = load_members(
        "c00000000000000000000000000000001",
        "u00000000000000000000000000000001",
        &mut rpc,
    )
    .unwrap();
    assert_eq!(members.len(), 202);
    assert_eq!(members.iter().filter(|m| m.is_self).count(), 1);
    assert!(
        members
            .iter()
            .filter(|m| !m.is_self)
            .all(|m| m.contact.avatar.is_some())
    );
}

#[test]
fn failed_member_lookup_reports_network_failure_and_can_be_retried() {
    let ids = vec![
        "u00000000000000000000000000000001".into(),
        "u00000000000000000000000000000004".into(),
        "u00000000000000000000000000000005".into(),
        "u00000000000000000000000000000006".into(),
    ];
    let mut rpc = rpc(vec![
        chats(ids.clone()),
        (
            "getContactsV2",
            Box::new(|_| Err(crate::client::error::Failure::Unanswered.into())),
        ),
        chats(ids),
        contacts(4, "u00000000000000000000000000000005"),
    ]);
    let error = load_members(
        "c00000000000000000000000000000001",
        "u00000000000000000000000000000001",
        &mut rpc,
    )
    .unwrap_err();
    assert_eq!(
        crate::client::error::classify(&error),
        crate::client::error::Failure::Unanswered
    );
    let members = load_members(
        "c00000000000000000000000000000001",
        "u00000000000000000000000000000001",
        &mut rpc,
    )
    .unwrap();
    assert_eq!(
        members.iter().filter(|m| m.contact.name.is_none()).count(),
        1
    );
}

fn rpc(steps: Vec<(&'static str, Reply)>) -> impl FnMut(&str, &TStruct) -> Result<TValue> {
    let mut steps = steps.into_iter();
    move |method, args| {
        let (expected, reply) = steps.next().expect("unexpected RPC");
        assert_eq!(method, expected);
        reply(args)
    }
}

#[test]
fn malformed_member_profile_is_reported() {
    let mut rpc = rpc(vec![
        chats(vec![
            "u00000000000000000000000000000001".into(),
            "u00000000000000000000000000000003".into(),
        ]),
        (
            "getContactsV2",
            Box::new(|_| {
                Ok(TValue::Struct(struct_fields([(
                    1,
                    TValue::Map(
                        WireType::Binary,
                        WireType::Struct,
                        vec![(
                            t_str("u00000000000000000000000000000001"),
                            t_struct([(3, t_struct([(22, t_str("Self"))]))]),
                        )],
                    ),
                )])))
            }),
        ),
    ]);
    let members = load_members(
        "c00000000000000000000000000000001",
        "u00000000000000000000000000000001",
        &mut rpc,
    )
    .unwrap();
    assert_eq!(members.len(), 2);
    assert_eq!(members.iter().filter(|m| m.is_self).count(), 1);
    assert_eq!(
        members
            .iter()
            .find(|m| m.is_self)
            .unwrap()
            .contact
            .name
            .as_deref(),
        Some("Self")
    );
}
