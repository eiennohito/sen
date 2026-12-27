//! Thrift Compact argument builders and response decoders for LINE's native PC endpoints.
use super::thrift::{
    TStruct, TStructExt, TValue, WireType, struct_fields, t_bytes, t_str, t_struct,
};
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};

pub const PATH_TALK: &str = "/S4";
pub const PATH_SYNC: &str = "/SYNC4";
pub const PATH_RELATION: &str = "/RE4";
pub const PATH_SHOP: &str = "/TSHOP4";
pub const PATH_AUTH_LOGOUT: &str = "/RS4";
pub const PATH_TOKEN_REFRESH: &str = "/EXT/auth/tokenrefresh/v1";
pub const PATH_QR: &str = "/acct/lgn/sq/v1";
pub const PATH_QR_LP: &str = "/acct/lp/lgn/sq/v1";

fn str_list(items: &[String]) -> TValue {
    TValue::List(
        WireType::Binary,
        items.iter().map(|s| t_str(s.clone())).collect(),
    )
}

fn str_set(items: &[String]) -> TValue {
    TValue::Set(
        WireType::Binary,
        items.iter().map(|s| t_str(s.clone())).collect(),
    )
}

fn string_map_val(map: &Map<String, Value>) -> TValue {
    let entries: Vec<_> = map
        .iter()
        .filter_map(|(k, v)| {
            let val = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Null => return None,
                other => other.to_string(),
            };
            Some((t_str(k.clone()), t_str(val)))
        })
        .collect();
    TValue::Map(WireType::Binary, WireType::Binary, entries)
}

fn string_map_json(s: &TStruct, fid: i16) -> Value {
    let mut obj = Map::new();
    for (k, v) in s.string_map_field(fid) {
        obj.insert(k, Value::String(v));
    }
    Value::Object(obj)
}

// ---------------------------------------------------------------------------
// Decoders: Thrift struct -> JSON matching desktop.rs / rich.rs / flex.rs
// ---------------------------------------------------------------------------

pub fn decode_profile(s: &TStruct) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.str_field(1) {
        m.insert("mid".into(), json!(v));
    }
    if let Some(v) = s.str_field(3) {
        m.insert("userid".into(), json!(v));
    }
    if let Some(v) = s.str_field(10) {
        m.insert("phone".into(), json!(v));
    }
    if let Some(v) = s.str_field(11) {
        m.insert("email".into(), json!(v));
    }
    if let Some(v) = s.str_field(12) {
        m.insert("regionCode".into(), json!(v));
    }
    if let Some(v) = s.str_field(20) {
        m.insert("displayName".into(), json!(v));
    }
    if let Some(v) = s.str_field(21) {
        m.insert("phoneticName".into(), json!(v));
    }
    if let Some(v) = s.str_field(22) {
        m.insert("pictureStatus".into(), json!(v));
    }
    if let Some(v) = s.str_field(24) {
        m.insert("statusMessage".into(), json!(v));
    }
    if let Some(v) = s.str_field(33) {
        m.insert("picturePath".into(), json!(v));
    }
    if s.map_field(36).is_some() {
        m.insert(
            "statusMessageContentMetadata".into(),
            string_map_json(s, 36),
        );
    }
    Value::Object(m)
}

pub fn decode_contact(s: &TStruct) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.str_field(1) {
        m.insert("mid".into(), json!(v));
    }
    if let Some(v) = s.i64_field(2) {
        m.insert("createdTime".into(), json!(v));
    }
    if let Some(v) = s.i32_field(10) {
        m.insert("type".into(), json!(v));
    }
    if let Some(v) = s.i32_field(11) {
        m.insert("status".into(), json!(v));
    }
    if let Some(v) = s.i32_field(21) {
        m.insert("relation".into(), json!(v));
    }
    if let Some(v) = s.str_field(22) {
        m.insert("displayName".into(), json!(v));
    }
    if let Some(v) = s.str_field(23) {
        m.insert("phoneticName".into(), json!(v));
    }
    if let Some(v) = s.str_field(24) {
        m.insert("pictureStatus".into(), json!(v));
    }
    if let Some(v) = s.str_field(26) {
        m.insert("statusMessage".into(), json!(v));
    }
    if let Some(v) = s.str_field(27) {
        m.insert("displayNameOverridden".into(), json!(v));
    }
    if let Some(v) = s.i64_field(28) {
        m.insert("favoriteTime".into(), json!(v.to_string()));
    }
    if let Some(v) = s.bool_field(34) {
        m.insert("capableBuddy".into(), json!(v));
    }
    if let Some(v) = s.i64_field(36) {
        m.insert("settings".into(), json!(v.to_string()));
    }
    if let Some(v) = s.str_field(37) {
        m.insert("picturePath".into(), json!(v));
    }
    if s.map_field(43).is_some() {
        m.insert(
            "statusMessageContentMetadata".into(),
            string_map_json(s, 43),
        );
    }
    if let Some(v) = s.str_field(49) {
        m.insert("profileId".into(), json!(v));
    }
    Value::Object(m)
}

pub fn decode_contacts_v2(val: &TValue) -> Value {
    let mut contacts = Map::new();
    if let Some(s) = val.as_struct()
        && let Some(entries) = s.map_field(1)
    {
        for (k, v) in entries {
            if let (Some(mid), Some(entry)) = (k.as_str(), v.as_struct()) {
                let contact = entry
                    .struct_field(3)
                    .map(decode_contact)
                    .unwrap_or(Value::Null);
                contacts.insert(mid.to_owned(), json!({ "contact": contact }));
            }
        }
    }
    json!({ "contacts": contacts })
}

pub fn decode_chat(s: &TStruct) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.i32_field(1) {
        m.insert("type".into(), json!(v));
    }
    if let Some(v) = s.str_field(2) {
        m.insert("chatMid".into(), json!(v));
    }
    if let Some(v) = s.i64_field(3) {
        m.insert("createdTime".into(), json!(v.to_string()));
    }
    if let Some(v) = s.bool_field(4) {
        m.insert("notificationDisabled".into(), json!(v));
    }
    if let Some(v) = s.i64_field(5) {
        m.insert("favoriteTimestamp".into(), json!(v.to_string()));
    }
    if let Some(v) = s.str_field(6) {
        m.insert("chatName".into(), json!(v));
    }
    if let Some(v) = s.str_field(7) {
        m.insert("picturePath".into(), json!(v));
    }
    if let Some(extra) = s.struct_field(8) {
        let mut extra_obj = Map::new();
        if let Some(ge) = extra.struct_field(1) {
            let mut ge_obj = Map::new();
            if let Some(v) = ge.str_field(1) {
                ge_obj.insert("creator".into(), json!(v));
            }
            if let Some(v) = ge.bool_field(2) {
                ge_obj.insert("preventedJoinByTicket".into(), json!(v));
            }
            if let Some(v) = ge.str_field(3) {
                ge_obj.insert("invitationTicket".into(), json!(v));
            }
            if let Some(entries) = ge.map_field(4) {
                let mut map = Map::new();
                for (k, v) in entries {
                    if let (Some(mid), Some(ts)) = (k.as_str(), v.as_i64()) {
                        map.insert(mid.to_owned(), json!(ts.to_string()));
                    }
                }
                ge_obj.insert("memberMids".into(), Value::Object(map));
            }
            if let Some(entries) = ge.map_field(5) {
                let mut map = Map::new();
                for (k, v) in entries {
                    if let (Some(mid), Some(ts)) = (k.as_str(), v.as_i64()) {
                        map.insert(mid.to_owned(), json!(ts.to_string()));
                    }
                }
                ge_obj.insert("inviteeMids".into(), Value::Object(map));
            }
            if let Some(v) = ge.bool_field(6) {
                ge_obj.insert("addFriendDisabled".into(), json!(v));
            }
            if let Some(v) = ge.bool_field(7) {
                ge_obj.insert("ticketDisabled".into(), json!(v));
            }
            if let Some(v) = ge.bool_field(8) {
                ge_obj.insert("autoName".into(), json!(v));
            }
            if let Some(v) = ge.bool_field(9) {
                ge_obj.insert("penalized".into(), json!(v));
            }
            extra_obj.insert("groupExtra".into(), Value::Object(ge_obj));
        }
        m.insert("extra".into(), Value::Object(extra_obj));
    }
    Value::Object(m)
}

pub fn encode_chat(chat: &Value) -> TStruct {
    let mut s = TStruct::new();
    if let Some(v) = crate::client::wire_number::<i32>(&chat["type"]) {
        s.insert(1, TValue::I32(v));
    }
    if let Some(v) = chat["chatMid"].as_str() {
        s.insert(2, t_str(v));
    }
    if let Some(v) = crate::client::wire_number::<i64>(&chat["createdTime"]) {
        s.insert(3, TValue::I64(v));
    }
    if let Some(v) = chat["notificationDisabled"].as_bool() {
        s.insert(4, TValue::Bool(v));
    }
    if let Some(v) = crate::client::wire_number::<i64>(&chat["favoriteTimestamp"]) {
        s.insert(5, TValue::I64(v));
    }
    if let Some(v) = chat["chatName"].as_str() {
        s.insert(6, t_str(v));
    }
    if let Some(v) = chat["picturePath"].as_str() {
        s.insert(7, t_str(v));
    }
    if let Some(ge) = chat.pointer("/extra/groupExtra").and_then(Value::as_object) {
        let mut g = TStruct::new();
        if let Some(v) = ge.get("creator").and_then(Value::as_str) {
            g.insert(1, t_str(v));
        }
        if let Some(v) = ge.get("preventedJoinByTicket").and_then(Value::as_bool) {
            g.insert(2, TValue::Bool(v));
        }
        if let Some(v) = ge.get("invitationTicket").and_then(Value::as_str) {
            g.insert(3, t_str(v));
        }
        let encode_ts_map = |key: &str| -> Option<TValue> {
            let map = ge.get(key)?.as_object()?;
            let entries = map
                .iter()
                .map(|(k, v)| {
                    (
                        t_str(k.clone()),
                        TValue::I64(crate::client::wire_number(v).unwrap_or(0)),
                    )
                })
                .collect();
            Some(TValue::Map(WireType::Binary, WireType::I64, entries))
        };
        if let Some(m) = encode_ts_map("memberMids") {
            g.insert(4, m);
        }
        if let Some(m) = encode_ts_map("inviteeMids") {
            g.insert(5, m);
        }
        if let Some(v) = ge.get("addFriendDisabled").and_then(Value::as_bool) {
            g.insert(6, TValue::Bool(v));
        }
        if let Some(v) = ge.get("ticketDisabled").and_then(Value::as_bool) {
            g.insert(7, TValue::Bool(v));
        }
        if let Some(v) = ge.get("autoName").and_then(Value::as_bool) {
            g.insert(8, TValue::Bool(v));
        }
        if let Some(v) = ge.get("penalized").and_then(Value::as_bool) {
            g.insert(9, TValue::Bool(v));
        }
        s.insert(8, t_struct([(1, TValue::Struct(g))]));
    }
    s
}

pub fn decode_chats_response(val: &TValue) -> Value {
    let chats = val
        .as_struct()
        .and_then(|s| s.list_field(1))
        .map(|list| {
            list.iter()
                .filter_map(TValue::as_struct)
                .map(decode_chat)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!({ "chats": chats })
}

pub fn decode_location(s: &TStruct) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.str_field(1) {
        m.insert("title".into(), json!(v));
    }
    if let Some(v) = s.str_field(2) {
        m.insert("address".into(), json!(v));
    }
    if let Some(v) = s.f64_field(3) {
        m.insert("latitude".into(), json!(v));
    }
    if let Some(v) = s.f64_field(4) {
        m.insert("longitude".into(), json!(v));
    }
    if let Some(v) = s.str_field(5) {
        m.insert("phone".into(), json!(v));
    }
    if let Some(v) = s.str_field(6) {
        m.insert("categoryId".into(), json!(v));
    }
    Value::Object(m)
}

pub fn decode_message(s: &TStruct) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.str_field(1) {
        m.insert("from".into(), json!(v));
    }
    if let Some(v) = s.str_field(2) {
        m.insert("to".into(), json!(v));
    }
    if let Some(v) = s.i32_field(3) {
        m.insert("toType".into(), json!(v));
    }
    if let Some(v) = s.str_field(4) {
        m.insert("id".into(), json!(v));
    }
    if let Some(v) = s.i64_field(5) {
        m.insert("createdTime".into(), json!(v.to_string()));
    }
    if let Some(v) = s.i64_field(6) {
        m.insert("deliveredTime".into(), json!(v.to_string()));
    }
    if let Some(v) = s.str_field(10) {
        m.insert("text".into(), json!(v));
    }
    if let Some(loc) = s.struct_field(11) {
        m.insert("location".into(), decode_location(loc));
    }
    if let Some(v) = s.bool_field(14) {
        m.insert("hasContent".into(), json!(v));
    }
    if let Some(v) = s.i32_field(15) {
        m.insert("contentType".into(), json!(v));
    }
    if s.map_field(18).is_some() {
        m.insert("contentMetadata".into(), string_map_json(s, 18));
    }
    if let Some(chunks) = s.list_field(20) {
        let arr: Vec<_> = chunks
            .iter()
            .filter_map(TValue::as_bytes)
            .map(|b| Value::String(STANDARD.encode(b)))
            .collect();
        m.insert("chunks".into(), Value::Array(arr));
    }
    if let Some(v) = s.str_field(21) {
        m.insert("relatedMessageId".into(), json!(v));
    }
    if let Some(v) = s.i32_field(22) {
        m.insert("messageRelationType".into(), json!(v));
    }
    if let Some(v) = s.i32_field(23) {
        m.insert("readCount".into(), json!(v));
    }
    if let Some(v) = s.i32_field(24) {
        m.insert("relatedMessageServiceCode".into(), json!(v));
    }
    if let Some(reactions) = s.list_field(27) {
        let arr: Vec<_> = reactions
            .iter()
            .filter_map(TValue::as_struct)
            .map(|r| {
                let mut rm = Map::new();
                if let Some(u) = r.str_field(1) {
                    rm.insert("fromUserMid".into(), json!(u));
                }
                if let Some(at) = r.i64_field(2) {
                    rm.insert("atMillis".into(), json!(at.to_string()));
                }
                if let Some(rt) = r.struct_field(3) {
                    let mut rtm = Map::new();
                    if let Some(p) = rt.i32_field(1) {
                        rtm.insert("predefinedReactionType".into(), json!(p));
                    }
                    rm.insert("reactionType".into(), Value::Object(rtm));
                }
                Value::Object(rm)
            })
            .collect();
        m.insert("reactions".into(), Value::Array(arr));
    }
    Value::Object(m)
}

pub fn encode_message(msg: &Value, chunks: Option<&[Vec<u8>]>) -> TStruct {
    let mut s = TStruct::new();
    if let Some(v) = msg["from"].as_str() {
        s.insert(1, t_str(v));
    }
    if let Some(v) = msg["to"].as_str() {
        s.insert(2, t_str(v));
    }
    if let Some(v) = crate::client::wire_number::<i32>(&msg["toType"]) {
        s.insert(3, TValue::I32(v));
    }
    if let Some(v) = msg["id"].as_str() {
        s.insert(4, t_str(v));
    }
    if let Some(v) = crate::client::wire_number::<i64>(&msg["createdTime"]) {
        s.insert(5, TValue::I64(v));
    }
    if let Some(v) = msg["text"].as_str() {
        s.insert(10, t_str(v));
    }
    if let Some(v) = msg["hasContent"].as_bool() {
        s.insert(14, TValue::Bool(v));
    }
    let content_type = crate::client::wire_number::<i32>(&msg["contentType"]).unwrap_or(0);
    s.insert(15, TValue::I32(content_type));
    if let Some(meta) = msg["contentMetadata"].as_object() {
        s.insert(18, string_map_val(meta));
    }
    let session_id = crate::client::wire_number::<i32>(&msg["sessionId"]).unwrap_or(0) as i8;
    s.insert(19, TValue::Byte(session_id));
    if let Some(raw_chunks) = chunks {
        s.insert(
            20,
            TValue::List(
                WireType::Binary,
                raw_chunks.iter().map(|b| t_bytes(b.clone())).collect(),
            ),
        );
    }
    if let Some(v) = msg["relatedMessageId"].as_str() {
        s.insert(21, t_str(v));
    }
    if let Some(v) = crate::client::wire_number::<i32>(&msg["messageRelationType"]) {
        s.insert(22, TValue::I32(v));
    }
    if let Some(v) = crate::client::wire_number::<i32>(&msg["relatedMessageServiceCode"]) {
        s.insert(24, TValue::I32(v));
    }
    s
}

pub fn decode_message_boxes(val: &TValue) -> Value {
    let Some(s) = val.as_struct() else {
        return json!({ "messageBoxes": [], "hasNext": false });
    };
    let boxes: Vec<_> = s
        .list_field(1)
        .unwrap_or_default()
        .iter()
        .filter_map(TValue::as_struct)
        .map(|b| {
            let mut bm = Map::new();
            if let Some(v) = b.str_field(1) {
                bm.insert("id".into(), json!(v));
            }
            if let Some(v) = b.i32_field(2) {
                bm.insert("midType".into(), json!(v));
            }
            if let Some(v) = b.i64_field(5) {
                bm.insert("lastSeenMessageId".into(), json!(v.to_string()));
            }
            if let Some(v) = b.i64_field(6) {
                bm.insert("unreadCount".into(), json!(v.to_string()));
            }
            if let Some(msgs) = b.list_field(7) {
                let arr: Vec<_> = msgs
                    .iter()
                    .filter_map(TValue::as_struct)
                    .map(decode_message)
                    .collect();
                bm.insert("lastMessages".into(), Value::Array(arr));
            }
            Value::Object(bm)
        })
        .collect();
    let has_next = s.bool_field(2).unwrap_or(false);
    json!({ "messageBoxes": boxes, "hasNext": has_next })
}

pub fn decode_read_range_response(val: &TValue) -> Value {
    let items: Vec<_> = val
        .as_list()
        .unwrap_or_default()
        .iter()
        .filter_map(TValue::as_struct)
        .map(|chat| {
            let mut ranges_obj = Map::new();
            if let Some(entries) = chat.map_field(2) {
                for (k, v) in entries {
                    let Some(reader) = k.as_str() else { continue };
                    let list: Vec<_> = v
                        .as_list()
                        .unwrap_or_default()
                        .iter()
                        .filter_map(TValue::as_struct)
                        .map(|r| {
                            json!({
                                "startMessageId": r.i64_field(1).unwrap_or(0).to_string(),
                                "endMessageId": r.i64_field(2).unwrap_or(0).to_string(),
                                "startTime": r.i64_field(3).unwrap_or(0).to_string(),
                                "endTime": r.i64_field(4).unwrap_or(0).to_string(),
                            })
                        })
                        .collect();
                    ranges_obj.insert(reader.to_owned(), Value::Array(list));
                }
            }
            json!({
                "chatId": chat.str_field(1).unwrap_or_default(),
                "ranges": ranges_obj,
            })
        })
        .collect();
    Value::Array(items)
}

pub fn decode_operation(s: &TStruct) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.i64_field(1) {
        m.insert("revision".into(), json!(v));
    }
    if let Some(v) = s.i64_field(2) {
        m.insert("createdTime".into(), json!(v));
    }
    if let Some(v) = s.i32_field(3) {
        m.insert("type".into(), json!(v));
    }
    if let Some(v) = s.i32_field(4) {
        m.insert("reqSeq".into(), json!(v));
    }
    if let Some(v) = s.str_field(10) {
        m.insert("param1".into(), json!(v));
    }
    if let Some(v) = s.str_field(11) {
        m.insert("param2".into(), json!(v));
    }
    if let Some(v) = s.str_field(12) {
        m.insert("param3".into(), json!(v));
    }
    if let Some(msg) = s.struct_field(20) {
        m.insert("message".into(), decode_message(msg));
    }
    Value::Object(m)
}

pub fn decode_e2ee_public_key(s: &TStruct) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.i32_field(1) {
        m.insert("version".into(), json!(v));
    }
    if let Some(v) = s.i32_field(2) {
        m.insert("keyId".into(), json!(v));
    }
    if let Some(v) = s.bytes_field(4) {
        m.insert("keyData".into(), json!(STANDARD.encode(v)));
    }
    if let Some(v) = s.i64_field(5) {
        m.insert("createdTime".into(), json!(v));
    }
    Value::Object(m)
}

pub fn decode_product_summaries(val: &TValue) -> Value {
    let Some(s) = val.as_struct() else {
        return json!({ "productList": [], "offset": 0, "totalSize": 0 });
    };
    let products: Vec<_> = s
        .list_field(1)
        .unwrap_or_default()
        .iter()
        .filter_map(TValue::as_struct)
        .map(|p| {
            let mut pm = Map::new();
            if let Some(v) = p.str_field(1) {
                pm.insert("id".into(), json!(v));
            }
            if let Some(v) = p.str_field(11) {
                pm.insert("name".into(), json!(v));
            }
            if let Some(v) = p.i64_field(21) {
                pm.insert("latestVersion".into(), json!(v));
            }
            if let Some(v) = p.i64_field(94) {
                pm.insert("validUntil".into(), json!(v));
            }
            if let Some(pts) = p.struct_field(93) {
                let mut pts_obj = Map::new();
                if let Some(ss) = pts.struct_field(1) {
                    let ranges: Vec<_> = ss
                        .list_field(1)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(TValue::as_struct)
                        .map(|r| {
                            json!({
                                "start": r.i64_field(1).unwrap_or(0),
                                "size": r.i32_field(2).unwrap_or(0),
                            })
                        })
                        .collect();
                    pts_obj.insert(
                        "stickerSummary".into(),
                        json!({ "stickerIdRanges": ranges }),
                    );
                }
                pm.insert("productTypeSummary".into(), Value::Object(pts_obj));
            }
            Value::Object(pm)
        })
        .collect();
    json!({
        "productList": products,
        "offset": s.i32_field(2).unwrap_or(0),
        "totalSize": s.i32_field(3).unwrap_or(0),
    })
}

pub fn decode_token_v3(s: &TStruct) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.str_field(1) {
        m.insert("accessToken".into(), json!(v));
    }
    if let Some(v) = s.str_field(2) {
        m.insert("refreshToken".into(), json!(v));
    }
    if let Some(v) = s.i64_field(3) {
        m.insert("durationUntilRefreshInSec".into(), json!(v));
    }
    if let Some(v) = s.str_field(5) {
        m.insert("loginSessionId".into(), json!(v));
    }
    if let Some(v) = s.i64_field(6) {
        m.insert("tokenIssueTimeEpochSec".into(), json!(v));
    }
    Value::Object(m)
}

// ---------------------------------------------------------------------------
// Argument builders
// ---------------------------------------------------------------------------

pub fn args_get_profile() -> TStruct {
    struct_fields([(1, TValue::I32(0))])
}

pub fn args_send_chat_checked(seq: u32, chat: &str, message_id: &str) -> TStruct {
    struct_fields([
        (1, TValue::I32(seq as i32)),
        (2, t_str(chat)),
        (3, t_str(message_id)),
        (4, TValue::Byte(0)),
    ])
}

pub fn args_get_message_read_range(chat_ids: &[String]) -> TStruct {
    struct_fields([(2, str_list(chat_ids)), (3, TValue::I32(0))])
}

pub fn args_get_message_boxes(min_chat_id: Option<&str>, limit: i32) -> TStruct {
    let mut req = struct_fields([
        (3, TValue::Bool(true)),
        (4, TValue::I32(limit)),
        (5, TValue::Bool(true)),
        (6, TValue::I32(1)),
        (7, TValue::Bool(false)),
    ]);
    if let Some(cursor) = min_chat_id {
        req.insert(1, t_str(cursor));
    }
    struct_fields([(2, TValue::Struct(req)), (3, TValue::I32(0))])
}

pub fn args_get_contacts_v2(mids: &[String]) -> TStruct {
    struct_fields([(1, t_struct([(1, str_list(mids))]))])
}

pub fn args_get_chats(
    mids: &[String],
    with_members: bool,
    with_invitees: bool,
    sync_reason: i32,
) -> TStruct {
    struct_fields([
        (
            1,
            t_struct([
                (1, str_list(mids)),
                (2, TValue::Bool(with_members)),
                (3, TValue::Bool(with_invitees)),
            ]),
        ),
        (2, TValue::I32(sync_reason)),
    ])
}

pub fn args_get_all_contact_ids() -> TStruct {
    struct_fields([(1, TValue::I32(0))])
}

pub fn args_get_all_chat_mids() -> TStruct {
    struct_fields([
        (
            1,
            t_struct([(1, TValue::Bool(true)), (2, TValue::Bool(false))]),
        ),
        (2, TValue::I32(0)),
    ])
}

pub fn args_get_messages_by_ids(ids: &[String]) -> TStruct {
    struct_fields([(1, str_list(ids))])
}

pub fn args_get_previous_messages_v2(
    chat: &str,
    delivered_time: i64,
    message_id: i64,
    count: i32,
) -> TStruct {
    struct_fields([
        (
            2,
            t_struct([
                (1, t_str(chat)),
                (
                    2,
                    t_struct([
                        (1, TValue::I64(delivered_time)),
                        (2, TValue::I64(message_id)),
                    ]),
                ),
                (3, TValue::I32(count)),
            ]),
        ),
        (3, TValue::I32(0)),
    ])
}

pub fn args_get_recent_messages_v2(chat: &str, count: i32) -> TStruct {
    struct_fields([(2, t_str(chat)), (3, TValue::I32(count))])
}

pub fn args_acquire_encrypted_access_token(feature_type: i32) -> TStruct {
    struct_fields([(2, TValue::I32(feature_type))])
}

pub fn args_react(seq: u32, message_id: &str, reaction_kind: u32) -> Result<TStruct> {
    let id: i64 = message_id.parse().context("invalid reaction messageId")?;
    Ok(struct_fields([(
        1,
        t_struct([
            (1, TValue::I32(seq as i32)),
            (2, TValue::I64(id)),
            (3, t_struct([(1, TValue::I32(reaction_kind as i32))])),
        ]),
    )]))
}

pub fn args_cancel_reaction(seq: u32, message_id: &str) -> Result<TStruct> {
    let id: i64 = message_id.parse().context("invalid reaction messageId")?;
    Ok(struct_fields([(
        1,
        t_struct([(1, TValue::I32(seq as i32)), (2, TValue::I64(id))]),
    )]))
}

pub fn args_send_message(seq: u32, message: &Value, chunks: Option<&[Vec<u8>]>) -> TStruct {
    struct_fields([
        (1, TValue::I32(seq as i32)),
        (
            2,
            TValue::Struct(encode_message(msg_or_empty(message), chunks)),
        ),
    ])
}

fn msg_or_empty(v: &Value) -> &Value {
    v
}

pub fn args_create_chat(seq: u32, name: &str, targets: &[String]) -> TStruct {
    struct_fields([(
        1,
        t_struct([
            (1, TValue::I32(seq as i32)),
            (2, TValue::I32(0)),
            (3, t_str(name)),
            (4, str_set(targets)),
        ]),
    )])
}

pub fn args_update_chat(seq: u32, chat: &Value, updated_attribute: i32) -> TStruct {
    struct_fields([(
        1,
        t_struct([
            (1, TValue::I32(seq as i32)),
            (2, TValue::Struct(encode_chat(chat))),
            (3, TValue::I32(updated_attribute)),
        ]),
    )])
}

pub fn args_delete_self_from_chat(seq: u32, chat_mid: &str) -> TStruct {
    struct_fields([(
        1,
        t_struct([(1, TValue::I32(seq as i32)), (2, t_str(chat_mid))]),
    )])
}

pub fn args_unsend_message(seq: u32, message_id: &str) -> TStruct {
    struct_fields([(1, TValue::I32(seq as i32)), (2, t_str(message_id))])
}

pub fn args_negotiate_e2ee_public_key(mid: &str) -> TStruct {
    struct_fields([(2, t_str(mid))])
}

pub fn args_get_e2ee_public_key(mid: &str, key_version: i32, key_id: i32) -> TStruct {
    struct_fields([
        (2, t_str(mid)),
        (3, TValue::I32(key_version)),
        (4, TValue::I32(key_id)),
    ])
}

pub fn args_get_e2ee_group_shared_key(
    key_version: i32,
    chat_mid: &str,
    group_key_id: i32,
) -> TStruct {
    struct_fields([
        (2, TValue::I32(key_version)),
        (3, t_str(chat_mid)),
        (4, TValue::I32(group_key_id)),
    ])
}

pub fn args_get_last_e2ee_group_shared_key(key_version: i32, chat_mid: &str) -> TStruct {
    struct_fields([(2, TValue::I32(key_version)), (3, t_str(chat_mid))])
}

pub fn args_determine_media_message_flow(chat_mid: &str) -> TStruct {
    struct_fields([(1, t_struct([(1, t_str(chat_mid))]))])
}

pub fn args_update_profile_attributes(seq: u32, attribute: i32, value: &str) -> TStruct {
    let content = t_struct([
        (1, t_str(value)),
        (
            2,
            TValue::Map(WireType::Binary, WireType::Binary, Vec::new()),
        ),
    ]);
    struct_fields([
        (1, TValue::I32(seq as i32)),
        (
            2,
            t_struct([(
                1,
                TValue::Map(
                    WireType::I32,
                    WireType::Struct,
                    vec![(TValue::I32(attribute), content)],
                ),
            )]),
        ),
    ])
}

pub fn args_update_contact_setting(seq: u32, mid: &str, flag: i32, value: &str) -> TStruct {
    struct_fields([
        (1, TValue::I32(seq as i32)),
        (2, t_str(mid)),
        (3, TValue::I32(flag)),
        (4, t_str(value)),
    ])
}

pub fn args_add_friend_by_mid(seq: u32, user_mid: &str, chat_mid: &str) -> TStruct {
    let tracking = t_struct([
        (1, t_str("")),
        (2, t_struct([(5, t_struct([(1, t_str(chat_mid))]))])),
    ]);
    struct_fields([(
        1,
        t_struct([
            (1, TValue::I32(seq as i32)),
            (2, t_str(user_mid)),
            (3, tracking),
        ]),
    )])
}

pub fn args_get_owned_product_summaries(
    offset: i32,
    limit: i32,
    language: &str,
    country: &str,
) -> TStruct {
    struct_fields([
        (2, t_str("stickershop")),
        (3, TValue::I32(offset)),
        (4, TValue::I32(limit)),
        (5, t_struct([(1, t_str(language)), (2, t_str(country))])),
    ])
}

pub fn args_sync(last_revision: i64, count: i32, global_rev: i64, individual_rev: i64) -> TStruct {
    struct_fields([(
        1,
        t_struct([
            (1, TValue::I64(last_revision)),
            (2, TValue::I32(count)),
            (3, TValue::I64(global_rev)),
            (4, TValue::I64(individual_rev)),
        ]),
    )])
}

pub fn args_refresh(refresh_token: &str) -> TStruct {
    struct_fields([(1, t_struct([(1, t_str(refresh_token))]))])
}

pub fn args_qr_session(auth_session_id: &str) -> TStruct {
    struct_fields([(1, t_struct([(1, t_str(auth_session_id))]))])
}

pub fn args_verify_certificate(auth_session_id: &str, cert: &str) -> TStruct {
    struct_fields([(1, t_struct([(1, t_str(auth_session_id)), (2, t_str(cert))]))])
}

pub fn args_qr_code_login_v2_for_secure(
    auth_session_id: &str,
    system_name: &str,
    model_name: &str,
    auto_login: bool,
    nonce: &str,
) -> TStruct {
    struct_fields([(
        1,
        t_struct([
            (1, t_str(auth_session_id)),
            (2, t_str(system_name)),
            (3, t_str(model_name)),
            (4, TValue::Bool(auto_login)),
            (5, t_str(nonce)),
        ]),
    )])
}
