//! Account API shared by the desktop worker and read-only diagnostics.
pub mod assets;
pub mod flex;
pub mod imagemap;
#[cfg(test)]
mod members_tests;
pub mod read;
pub mod rich;
#[cfg(test)]
mod send_tests;
#[cfg(test)]
mod sticker_tests;
pub mod sync;
#[cfg(test)]
pub(crate) mod test_client;
mod upload;

use super::error::SignInFailure;
use super::*;
use crate::store::{
    ChatId, ChatInput, Content, Friend, Member, MessageInput, MidKind, Reaction, ReactionKind,
    ServerId, mid_kind,
};
use assets::{Asset, ImageCache};
use std::{collections::HashMap, sync::Arc};

/// Official LINE service notification account whose phone-only alerts are withheld from secondary clients.
const LINE_SERVICE_MID: &str = "Utwq4_6SXyTZ0wbGHBJArsn0vQ3P2AyJ42u_1XuJEuEI";

pub struct ChatPage {
    pub chats: Vec<ChatInput>,
    pub previews: Vec<MessageInput>,
    pub more: bool,
    pub cursor: Option<String>,
}

fn member_identity(id: &str, contact: &Value, my_mid: &str) -> Option<Member> {
    let profile = if contact.is_null() {
        Default::default()
    } else {
        match serde_json::from_value(contact.clone()) {
            Ok(profile) => profile,
            Err(error) => {
                crate::reporting::log("contact", "decode", &error);
                return None;
            }
        }
    };
    Some(Member {
        is_self: id == my_mid,
        contact: Friend {
            profile,
            id: id.into(),
            name: contact_name(contact).map(str::to_owned),
            status: contact["statusMessage"].as_str().unwrap_or_default().into(),
            group: false,
            avatar: contact["picturePath"].as_str().and_then(Asset::avatar),
            member_count: None,
        },
    })
}

pub struct Client {
    api: Api,
    my_mid: String,
    obs_access: Option<String>,
    sequence: u64,
    cache: Arc<std::sync::Mutex<ImageCache>>,
}

fn sticker_language(locale: Option<&str>) -> String {
    // Match extension aw(navigator.language), then settings.locale.slice(0, 2).
    const SUPPORTED: &[&str] = &[
        "en-US", "ja-JP", "ko-KR", "zh-CN", "zh-TW", "th-TH", "tr-TR", "ru-RU", "id-ID", "es-419",
        "es-ES",
    ];
    let normalized = locale
        .unwrap_or("")
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('_', "-")
        .to_ascii_lowercase();
    let mapped = SUPPORTED
        .iter()
        .find(|s| s.eq_ignore_ascii_case(&normalized))
        .or_else(|| {
            SUPPORTED
                .iter()
                .find(|s| s[..2] == *normalized.split('-').next().unwrap_or(""))
        })
        .copied()
        .unwrap_or("en-US");
    mapped[..2].to_owned()
}

fn load_sticker_packages(
    language: &str,
    country: &str,
    mut request: impl FnMut(Value) -> Result<Value>,
) -> Result<Vec<crate::store::StickerPackage>> {
    let mut packages = Vec::new();
    let mut offset = 0u64;
    loop {
        let value =
            request(json!(["stickershop", offset, 1000, {"language":language,"country":country}]))?;
        let products = value["productList"]
            .as_array()
            .context("missing sticker packages")?;
        for p in products {
            let valid_until: Option<i64> = wire_number(&p["validUntil"]);
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
            if valid_until.is_some_and(|expiry| expiry != -1 && expiry < now) {
                continue;
            }
            let id = required(p, "id")?.to_owned();
            let version = p["latestVersion"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| p["latestVersion"].to_string());
            let mut stickers = Vec::new();
            if let Some(ranges) =
                p["productTypeSummary"]["stickerSummary"]["stickerIdRanges"].as_array()
            {
                for range in ranges {
                    let number = |key: &str| wire_number(&range[key]).unwrap_or(0_u64);
                    let start = number("start");
                    for n in start..start.saturating_add(number("size").min(1000)) {
                        let sticker_id = n.to_string();
                        stickers.push(Content::Sticker {
                            pkg: id.clone(),
                            id: sticker_id.clone(),
                            ver: Some(version.clone()),
                            asset: Asset::sticker(&json!({"STKID":sticker_id})),
                            text: None,
                        });
                    }
                }
                packages.push(crate::store::StickerPackage {
                    id,
                    name: p["name"].as_str().unwrap_or("Stickers").into(),
                    version,
                    stickers,
                });
            }
        }
        let page_offset = value["offset"].as_u64().context("missing sticker offset")?;
        let total = value["totalSize"]
            .as_u64()
            .context("missing sticker total")?;
        if page_offset + products.len() as u64 >= total {
            break;
        }
        ensure!(!products.is_empty(), "empty sticker page before total");
        offset += 1000;
    }
    Ok(packages)
}

impl Client {
    pub fn logout(&mut self) -> Result<()> {
        let token = access(&self.api.state)?.to_owned();
        self.api.call_thrift(
            wire::PATH_AUTH_LOGOUT,
            "logoutZ",
            &TStruct::new(),
            &token,
            &[],
            Duration::from_secs(3),
        )?;
        Ok(())
    }

    pub(crate) fn network_activity(&self) -> super::NetworkActivity {
        self.api.http.activity.clone()
    }
    pub(crate) fn set_network_activity(&mut self, activity: super::NetworkActivity) {
        self.api.http.activity = activity;
    }
    pub fn open_local(
        state_path: &Path,
        client_version: &str,
        images: impl FnOnce(&str) -> Result<Arc<std::sync::Mutex<ImageCache>>>,
    ) -> Result<Self> {
        let mut api = Api::new(client_version)?;
        let state: Session = serde_json::from_value(crate::credentials::load(state_path)?)
            .context(SignInFailure::SavedSession)?;
        if state.format < 2 {
            return Err(SignInFailure::LegacyChromeSession.into());
        }
        api.state = state.clone();
        validate_keys(&mut api).context(SignInFailure::SavedSession)?;
        Self::from_api(state_path, images, state, api)
    }
    pub(crate) fn from_api(
        state_path: &Path,
        images: impl FnOnce(&str) -> Result<Arc<std::sync::Mutex<ImageCache>>>,
        state: Session,
        mut api: Api,
    ) -> Result<Self> {
        access(&state).context(SignInFailure::SavedSession)?;
        ensure!(!state.profile.mid.is_empty(), SignInFailure::SavedSession);
        let my_mid = state.profile.mid.clone();
        let cache = images(&my_mid)?;
        api.stream_access = Arc::new(std::sync::RwLock::new(access(&state)?.into()));
        api.state = state;
        api.session_path = Some(state_path.into());
        let sequence = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
        Ok(Self {
            api,
            my_mid,
            obs_access: None,
            sequence,
            cache,
        })
    }

    pub(crate) fn installed_at(&mut self, path: &Path) {
        self.api.session_path = Some(path.into());
    }

    fn talk(&mut self, method: &str, args: &TStruct) -> Result<TValue> {
        self.api.call_talk(method, args)
    }

    pub fn local_mid(&self) -> &str {
        &self.my_mid
    }
    pub fn online_profile(&mut self) -> Result<Value> {
        let profile = self.api.profile()?;
        let mid = required(&profile, "mid")?;
        if mid != self.my_mid {
            return Err(crate::client::error::Failure::SignedOut(
                crate::client::error::SignOutReason::IdentityChanged,
            )
            .into());
        }
        e2ee::check_latest_own_key(&mut self.api)?;
        *self.api.stream_access.write().unwrap() = access(&self.api.state)?.to_owned();
        self.api.state.profile = serde_json::from_value(profile.clone())?;
        save_state(
            self.api.session_path.as_ref().context("session path")?,
            &self.api.state,
        )?;
        Ok(profile)
    }
    pub fn latest_revision(&mut self) -> Result<i64> {
        let v = self.talk("getLastOpRevision", &TStruct::new())?;
        v.as_i64().context("missing operation revision")
    }
    pub fn mark_read(&mut self, chat: &str, message: &str, seq: u32) -> Result<()> {
        self.talk(
            "sendChatChecked",
            &wire::args_send_chat_checked(seq, chat, message),
        )?;
        Ok(())
    }
    pub fn read_ranges(&mut self, chat: &str) -> Result<Vec<ReadRange>> {
        let val = self.talk(
            "getMessageReadRange",
            &wire::args_get_message_read_range(&[chat.to_owned()]),
        )?;
        let data = wire::decode_read_range_response(&val);
        Ok(parse_read_ranges(&data)
            .into_iter()
            .filter(|range| range.reader != self.my_mid)
            .collect())
    }
    pub fn operation(
        &mut self,
        operation: &super::operation::RawOperation,
    ) -> Result<Option<MessageInput>> {
        use super::operation::OperationType;
        if !matches!(
            operation.kind,
            OperationType::SendMessage | OperationType::ReceiveMessage | OperationType::SendContent
        ) {
            return Ok(None);
        }
        let raw = &operation.data["message"];
        let from = required(raw, "from")?;
        let to = required(raw, "to")?;
        let chat = if mid_kind(to) == Some(MidKind::User) && from != self.my_mid {
            from
        } else {
            to
        }
        .to_owned();
        self.message(&chat, raw)
    }
    pub fn client_version(&self) -> &str {
        &self.api.http.client_version
    }
    pub fn stream_access(&self) -> Arc<std::sync::RwLock<String>> {
        self.api.stream_access.clone()
    }
    pub fn refresh_token(&mut self) -> Result<()> {
        self.api.refresh_session()?;
        *self.api.stream_access.write().unwrap() = access(&self.api.state)?.to_owned();
        self.obs_access = None;
        Ok(())
    }

    pub fn chats(&mut self, cursor: Option<&str>) -> Result<ChatPage> {
        let val = self.talk("getMessageBoxes", &wire::args_get_message_boxes(cursor, 50))?;
        let response = wire::decode_message_boxes(&val);
        let boxes = response["messageBoxes"]
            .as_array()
            .context("missing message boxes")?;
        let more_chats = response["hasNext"].as_bool().unwrap_or(false);
        let chat_cursor = boxes
            .last()
            .and_then(|c| c["id"].as_str())
            .map(str::to_owned);
        let (chats, previews) = self.build_chats(boxes)?;
        Ok(ChatPage {
            chats,
            previews,
            more: more_chats,
            cursor: chat_cursor,
        })
    }
    pub fn chat_detail(&mut self, id: &str) -> Result<Vec<ChatInput>> {
        let info = if mid_kind(id) == Some(MidKind::User) {
            let val = self.talk(
                "getContactsV2",
                &wire::args_get_contacts_v2(&[id.to_owned()]),
            )?;
            let response = wire::decode_contacts_v2(&val);
            response["contacts"][id]["contact"].clone()
        } else {
            let val = self.talk(
                "getChats",
                &wire::args_get_chats(&[id.to_owned()], true, false, 0),
            )?;
            let response = wire::decode_chats_response(&val);
            response["chats"]
                .as_array()
                .context("missing chats")?
                .last()
                .cloned()
                .unwrap_or(Value::Null)
        };
        Ok(vec![self.chat_input(id, Some(&info))])
    }
    fn build_chats(&mut self, boxes: &[Value]) -> Result<(Vec<ChatInput>, Vec<MessageInput>)> {
        let mut chats = Vec::new();
        let mut previews = Vec::new();
        for entry in boxes.iter().take(50) {
            let id = required(entry, "id")?.to_owned();
            let last = entry["lastMessages"].as_array().and_then(|messages| {
                messages.iter().max_by(|a, b| {
                    message_timestamp(a)
                        .cmp(&message_timestamp(b))
                        .then_with(|| {
                            message_id_cmp(
                                a["id"].as_str().unwrap_or_default(),
                                b["id"].as_str().unwrap_or_default(),
                            )
                        })
                })
            });
            if id == LINE_SERVICE_MID && last.is_none() {
                continue;
            }
            let server_unread = if last.is_none() {
                0
            } else {
                wire_number(&entry["unreadCount"])
                    .map(|n: u64| n as u32)
                    .unwrap_or(0)
            };
            let timestamp_ms = last.map(message_timestamp).unwrap_or(0);
            let preview = last.map(|m| self.message(&id, m)).transpose()?.flatten();
            let last_message_id = preview.as_ref().map(|m| m.server_id.clone());
            if let Some(message) = preview {
                previews.push(message);
            }
            chats.push(ChatInput {
                server_unread,
                last_read_server_id: entry["lastSeenMessageId"]
                    .as_str()
                    .and_then(|id| ServerId::new(id).ok()),
                last_message_id,
                last_message_ms: Some(timestamp_ms),
                ..self.chat_input(&id, None)
            });
        }
        Ok((chats, previews))
    }
    fn chat_input(&self, id: &str, info: Option<&Value>) -> ChatInput {
        let title = info
            .and_then(|v| {
                v["displayNameOverridden"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| v["displayName"].as_str())
                    .or_else(|| v["chatName"].as_str())
            })
            .unwrap_or_default()
            .to_owned();
        let avatar = info
            .and_then(|v| v["picturePath"].as_str())
            .and_then(Asset::avatar);
        ChatInput {
            id: ChatId(id.into()),
            last_message_ms: Some(0),
            title,
            avatar,
            is_group: mid_kind(id) != Some(MidKind::User),
            member_count: info
                .and_then(|chat| rich::group_member_count(chat, &self.my_mid))
                .map(|n| n as u32),
            ..Default::default()
        }
    }

    pub fn contact(&mut self, mid: &str) -> Result<Option<Friend>> {
        let val = self.talk(
            "getContactsV2",
            &wire::args_get_contacts_v2(&[mid.to_owned()]),
        )?;
        let response = wire::decode_contacts_v2(&val);
        let contact = &response["contacts"][mid]["contact"];
        Ok(member_identity(mid, contact, &self.my_mid)
            .filter(|m| m.contact.name.is_some())
            .map(|m| m.contact))
    }
    pub fn profile_notice(&mut self, _mid: &str) -> Result<Value> {
        // Chrome gateway's getTargetProfileNotice is not present on native PC Talk/Relation.
        Ok(json!({}))
    }
    pub fn update_profile_attribute(
        &mut self,
        attribute: u32,
        value: &str,
        seq: u32,
    ) -> Result<()> {
        self.talk(
            "updateProfileAttributes",
            &wire::args_update_profile_attributes(seq, attribute as i32, value),
        )?;
        Ok(())
    }

    pub fn rename_contact(&mut self, mid: &str, name: &str, seq: u32) -> Result<()> {
        self.talk(
            "updateContactSetting",
            &wire::args_update_contact_setting(seq, mid, 2, name),
        )?;
        Ok(())
    }
    pub fn add_friend(&mut self, mid: &str, chat_mid: &str, seq: u32) -> Result<()> {
        self.api.call_auth(
            wire::PATH_RELATION,
            "addFriendByMid",
            &wire::args_add_friend_by_mid(seq, mid, chat_mid),
        )?;
        Ok(())
    }
    pub fn full_chat(&mut self, mid: &str) -> Result<Value> {
        load_chat(mid, |method, args| self.talk(method, args))
    }
    pub fn mute_chat(&mut self, mid: &str, disabled: bool, seq: u32) -> Result<()> {
        let mut chat = self.full_chat(mid)?;
        ensure!(chat.is_object(), "missing full chat");
        chat["notificationDisabled"] = disabled.into();
        self.talk("updateChat", &wire::args_update_chat(seq, &chat, 8))?;
        Ok(())
    }
    pub fn leave_chat(&mut self, mid: &str, seq: u32) -> Result<()> {
        self.talk(
            "deleteSelfFromChat",
            &wire::args_delete_self_from_chat(seq, mid),
        )?;
        Ok(())
    }

    pub fn friends(&mut self) -> Result<Vec<Friend>> {
        let ids_val = self.talk("getAllContactIds", &wire::args_get_all_contact_ids())?;
        let ids: Vec<String> = ids_val
            .as_list()
            .context("missing contact IDs")?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let mut friends = Vec::new();
        for chunk in ids.chunks(100) {
            let val = self.talk("getContactsV2", &wire::args_get_contacts_v2(chunk))?;
            let response = wire::decode_contacts_v2(&val);
            let contacts = response["contacts"]
                .as_object()
                .context("missing contacts")?;
            for id in chunk {
                let contact = contacts.get(id).context("missing contact")?;
                let contact = &contact["contact"];
                if let Some(member) = member_identity(id, contact, &self.my_mid) {
                    friends.push(member.contact);
                }
            }
        }
        let mids_val = self.talk("getAllChatMids", &wire::args_get_all_chat_mids())?;
        let groups: Vec<String> = mids_val
            .as_struct()
            .and_then(|s| s.list_field(1))
            .context("missing group IDs")?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        for chunk in groups.chunks(100) {
            let val = self.talk("getChats", &wire::args_get_chats(chunk, true, false, 0))?;
            let response = wire::decode_chats_response(&val);
            let chats = response["chats"].as_array().context("missing groups")?;
            for chat in chats {
                friends.push(Friend {
                    profile: Default::default(),
                    id: required(chat, "chatMid")?.into(),
                    name: chat["chatName"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                    status: String::new(),
                    group: true,
                    member_count: rich::group_member_count(chat, &self.my_mid),
                    avatar: chat["picturePath"].as_str().and_then(Asset::avatar),
                });
            }
        }
        Ok(friends)
    }

    pub fn members(&mut self, chat: &str) -> Result<Vec<Member>> {
        let my_mid = self.my_mid.clone();
        load_members(chat, &my_mid, |method, args| self.talk(method, args))
    }

    pub fn around(&mut self, chat: &str, id: &str) -> Result<(Vec<MessageInput>, bool)> {
        let data = self.talk(
            "getMessagesByIds",
            &wire::args_get_messages_by_ids(&[id.to_owned()]),
        )?;
        let raw = data
            .as_list()
            .and_then(|rows| {
                rows.iter()
                    .filter_map(TValue::as_struct)
                    .map(wire::decode_message)
                    .find(|m| m["id"] == id)
            })
            .context("original message unavailable")?;
        let original = self
            .message(chat, &raw)?
            .context("original message unavailable")?;
        let (mut rows, start) = self.older(
            chat,
            id,
            original.delivered_ms.unwrap_or(original.created_ms),
        )?;
        rows.push(original);
        sort_messages(&mut rows);
        Ok((rows, start))
    }

    pub fn older(
        &mut self,
        chat: &str,
        before: &str,
        delivered_time: i64,
    ) -> Result<(Vec<MessageInput>, bool)> {
        ensure!(
            !before.is_empty() && delivered_time > 0,
            "invalid history cursor"
        );
        let before_id: i64 = before.parse().context("invalid history cursor messageId")?;
        let data = self.talk(
            "getPreviousMessagesV2WithRequest",
            &wire::args_get_previous_messages_v2(chat, delivered_time, before_id, 50),
        )?;
        let raw = data.as_list().context("missing older messages")?;
        let reached_beginning = raw.len() < 50;
        let messages: Vec<_> = raw
            .iter()
            .take(50)
            .filter_map(TValue::as_struct)
            .map(wire::decode_message)
            .map(|m| self.message(chat, &m))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect();
        let messages = normalize_older(before, messages);
        Ok((messages, reached_beginning))
    }
    pub fn refresh_messages(&mut self, chat_mid: &str) -> Result<Vec<MessageInput>> {
        let data = self.talk(
            "getRecentMessagesV2",
            &wire::args_get_recent_messages_v2(chat_mid, 50),
        )?;
        let messages = data.as_list().context("missing recent messages")?;
        let mut messages: Vec<_> = messages
            .iter()
            .take(50)
            .filter_map(TValue::as_struct)
            .map(wire::decode_message)
            .map(|m| self.message(chat_mid, &m))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect();
        sort_messages(&mut messages);
        Ok(messages)
    }

    fn confirmation(&mut self, chat: &str, raw: &Value) -> Result<MessageInput> {
        required(raw, "id")?;
        let mut confirmation = raw.clone();
        confirmation["chunks"] = Value::Null;
        self.message(chat, &confirmation)?
            .context("invalid send confirmation ID")
    }
    fn message(&mut self, chat: &str, raw: &Value) -> Result<Option<MessageInput>> {
        let Some(server_id) = raw["id"].as_str().and_then(|id| ServerId::new(id).ok()) else {
            crate::reporting::log(
                "message",
                "invalid server id; skipped",
                &crate::client::error::Failure::Bug("invalid server id".into()),
            );
            return Ok(None);
        };
        let mut data = raw.clone();
        let encrypted = raw["chunks"].as_array().is_some_and(|c| !c.is_empty());
        let mut undecryptable = false;
        if encrypted {
            match e2ee::decrypt_body(&mut self.api, &self.my_mid, chat, raw) {
                Ok(body) => merge_decrypted(&mut data, &body),
                Err(err) if crate::client::error::classify(&err.error).retry_read() => {
                    return Err(err.error);
                }
                Err(err) => {
                    crate::reporting::log("decrypt", err.stage, err.error.as_ref());
                    undecryptable = true;
                }
            }
        }
        let meta = &data["contentMetadata"];
        let details = rich::parse(&data);
        let content = if details.withdrawn {
            Content::Withdrawn
        } else if undecryptable {
            Content::Undecryptable
        } else {
            match data["contentType"].as_i64().unwrap_or(0) {
                0 => Content::Text {
                    text: data["text"].as_str().unwrap_or_default().into(),
                    spans: details.emoji,
                },
                1 => Content::Photo {
                    asset: Asset::photo(&data),
                    size: None,
                    album_count: details.album_count,
                    caption: details.caption,
                },
                2 => Content::Video {
                    duration: details.duration_ms,
                    asset: Asset::photo(&data).as_ref().and_then(Asset::video),
                    preview: Asset::photo(&data),
                    album_count: details.album_count,
                    caption: details.caption,
                },
                3 => Content::Voice {
                    duration: details.duration_ms,
                    asset: Asset::attachment(&data),
                },
                7 => Content::Sticker {
                    pkg: meta["STKPKGID"].as_str().unwrap_or_default().into(),
                    id: meta["STKID"].as_str().unwrap_or_default().into(),
                    ver: meta["STKVER"].as_str().map(str::to_owned),
                    asset: Asset::sticker(meta),
                    text: meta["STKTXT"].as_str().map(str::to_owned),
                },
                13 => Content::Contact {
                    mid: meta["mid"].as_str().unwrap_or_default().into(),
                    name: details.contact_name,
                },
                14 => Content::File {
                    name: details.file_name,
                    size: details.file_size,
                    asset: Asset::attachment(&data),
                },
                15 => Content::Location {
                    title: data["location"]["title"].as_str().map(str::to_owned),
                    lat: data["location"]["latitude"].as_f64().unwrap_or_default(),
                    lon: data["location"]["longitude"].as_f64().unwrap_or_default(),
                },
                17 => imagemap::parse(&data),
                22 => flex::parse(&data),
                18 => Content::System {
                    kind: details.system_key,
                    params: details.system_args,
                    text: details.system_text,
                },
                content_type => Content::Unknown {
                    content_type: content_type as i32,
                },
            }
        };
        Ok(Some(MessageInput {
            server_id,
            chat_id: ChatId(chat.into()),
            rev: 0,
            sender_id: data["from"].as_str().unwrap_or_default().into(),
            created_ms: message_timestamp(&data),
            delivered_ms: Some(
                wire_number(&data["deliveredTime"]).unwrap_or_else(|| message_timestamp(&data)),
            ),
            outgoing: data["from"].as_str() == Some(&self.my_mid),
            body: content,
            reactions: if details.withdrawn {
                vec![]
            } else {
                reactions(&data["reactions"])
            },
            request_seq: wire_number(&data["reqSeq"])
                .or_else(|| wire_number(&data["requestSeq"]))
                .filter(|seq| *seq > 0),
            mentioned: mentioned(meta, &self.my_mid),
            reply: details.reply.map(Box::new),
            skip_badge: meta["SKIP_BADGE_COUNT"].as_str() == Some("true"),
        }))
    }

    fn media_access(&mut self) -> Result<&str> {
        if self.obs_access.is_none() {
            let result = self.talk(
                "acquireEncryptedAccessToken",
                &wire::args_acquire_encrypted_access_token(2),
            )?;
            let token = result
                .as_str()
                .context("invalid media access response")?
                .split('\x1e')
                .nth(1)
                .and_then(|s| s.split('\x1f').next())
                .filter(|s| !s.is_empty())
                .context("missing media access token")?;
            self.obs_access = Some(token.into());
        }
        Ok(self.obs_access.as_deref().unwrap())
    }
    pub fn media_token(&mut self, renew: bool) -> Result<String> {
        if renew {
            self.obs_access = None;
        }
        self.media_access().map(str::to_owned)
    }

    pub fn asset_fetchers(
        &self,
        stop: Arc<crate::client::http::CancelToken>,
        failures: assets::Failures,
        authorize: impl Fn(
            bool,
            &crate::client::http::CancelToken,
        ) -> std::result::Result<Option<String>, assets::Failure>
        + Send
        + Sync
        + 'static,
        publish: impl Fn(assets::Completion, &crate::client::http::CancelToken) + Send + Sync + 'static,
    ) -> assets::Fetchers {
        assets::Fetchers::start(
            self.api.http.assets(),
            self.cache.clone(),
            stop,
            failures,
            authorize,
            publish,
        )
    }

    /// Setting confirmed live; cancellation follows the extension source.
    pub fn react(&mut self, id: &str, kind: Option<u32>, seq: u32) -> Result<()> {
        if let Some(kind) = kind {
            self.talk("react", &wire::args_react(seq, id, kind)?)?;
        } else {
            self.talk("cancelReaction", &wire::args_cancel_reaction(seq, id)?)?;
        }
        Ok(())
    }
    pub fn send_sticker(
        &mut self,
        to: &str,
        sticker: &Content,
        seq: u32,
        reply: Option<&crate::store::ReplyReference>,
    ) -> Result<MessageInput> {
        let Content::Sticker { pkg, id, ver, .. } = sticker else {
            return Err(crate::client::error::Failure::Bug("invalid send payload".into()).into());
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as i64;
        let mut message = json!({"from":self.my_mid,"to":to,"toType":match mid_kind(to) {Some(MidKind::Group)=>2,Some(MidKind::Room)=>1,_=>0},"id":format!("{now:015}"),"createdTime":now,"sessionId":0,"contentType":7,"contentMetadata":{"STKPKGID":pkg,"STKID":id,"STKVER":ver.as_deref().unwrap_or("1")},"hasContent":true});
        attach_reply(&mut message, reply);
        let result = self.talk("sendMessage", &wire::args_send_message(seq, &message, None))?;
        let raw = result
            .as_struct()
            .map(wire::decode_message)
            .unwrap_or_else(|| json!({}));
        self.confirmation(to, &raw)
    }
    pub fn create_chat(
        &mut self,
        name: &str,
        targets: &[String],
        seq: u32,
    ) -> Result<crate::store::ChatInput> {
        let targets: Vec<String> = targets
            .iter()
            .filter(|id| *id != &self.my_mid)
            .cloned()
            .collect();
        let result = self.talk(
            "createChat",
            &wire::args_create_chat(seq, name.trim(), &targets),
        )?;
        let chat = result
            .as_struct()
            .and_then(|s| s.struct_field(1))
            .map(wire::decode_chat)
            .unwrap_or_else(|| json!({}));
        Ok(crate::store::ChatInput {
            id: crate::store::ChatId(required(&chat, "chatMid")?.into()),
            title: chat["chatName"].as_str().unwrap_or(name).into(),
            is_group: true,
            member_count: Some(targets.len() as u32 + 1),
            ..Default::default()
        })
    }
    pub fn sticker_packages(&mut self) -> Result<Vec<crate::store::StickerPackage>> {
        let country = self
            .api
            .state
            .profile
            .rest
            .get("regionCode")
            .and_then(Value::as_str)
            .context("missing profile regionCode")?
            .to_owned();
        let language = sticker_language(sys_locale::get_locale().as_deref());
        load_sticker_packages(&language, &country, |args| {
            let offset = args[1].as_u64().unwrap_or(0) as i32;
            let limit = args[2].as_u64().unwrap_or(1000) as i32;
            let lang = args[3]["language"].as_str().unwrap_or("en");
            let ctry = args[3]["country"].as_str().unwrap_or("US");
            let val = self.api.call_auth(
                wire::PATH_SHOP,
                "getOwnedProductSummaries",
                &wire::args_get_owned_product_summaries(offset, limit, lang, ctry),
            )?;
            Ok(wire::decode_product_summaries(&val))
        })
    }
    pub fn unsend(&mut self, id: &str, seq: u32) -> Result<()> {
        self.talk("unsendMessage", &wire::args_unsend_message(seq, id))?;
        Ok(())
    }
    /// The desktop persists this request identity before calling the network.
    pub fn send_text_with_request(
        &mut self,
        to: &str,
        text: &str,
        request_seq: u32,
        reply: Option<&crate::store::ReplyReference>,
    ) -> Result<MessageInput> {
        if text.trim().is_empty() || text.len() > 10_000 {
            return Err(crate::client::error::Failure::Bug("invalid send payload".into()).into());
        }
        self.send_encrypted(to, 0, &json!({"text":text}), &json!({}), request_seq, reply)
    }
    fn send_encrypted(
        &mut self,
        to: &str,
        content_type: u64,
        payload: &Value,
        metadata: &Value,
        seq: u32,
        reply: Option<&crate::store::ReplyReference>,
    ) -> Result<MessageInput> {
        let send = |client: &mut Self| -> Result<Value> {
            let (mut message, raw_chunks) = client.encrypted_payload(to, content_type, payload)?;
            if content_type != 0 {
                ensure!(
                    message["contentMetadata"]["e2eeVersion"] == "2",
                    "media requires E2EE V2"
                );
            }
            for (key, value) in metadata.as_object().context("message metadata")? {
                message["contentMetadata"][key] = value.clone();
            }
            attach_reply(&mut message, reply);
            let res = client.talk(
                "sendMessage",
                &wire::args_send_message(seq, &message, Some(&raw_chunks)),
            )?;
            Ok(res
                .as_struct()
                .map(wire::decode_message)
                .unwrap_or_else(|| json!({})))
        };
        let result = match send(self) {
            Err(error) if super::error::classify(&error).key_rotated() => send(self),
            result => result,
        }?;
        self.confirmation(to, &result)
    }

    fn encrypted_payload(
        &mut self,
        to: &str,
        content_type: u64,
        payload: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>)> {
        let sender_id = self
            .api
            .state
            .e2ee_keys
            .iter()
            .map(|key| key.id)
            .max()
            .context("missing own key")?;
        let is_direct = mid_kind(to) == Some(MidKind::User);
        let (receiver_id, version) = if is_direct {
            let neg_val = self.talk(
                "negotiateE2EEPublicKey",
                &wire::args_negotiate_e2ee_public_key(to),
            )?;
            let neg = neg_val
                .as_struct()
                .context("invalid E2EENegotiationResult")?;
            let allowed = neg
                .list_field(1)
                .is_some_and(|v| v.iter().any(|x| x.as_i32() == Some(content_type as i32)));
            ensure!(allowed, "recipient does not support this encrypted content");
            let id = neg
                .struct_field(2)
                .and_then(|p| p.i32_field(2))
                .map(|k| u64::from(k as u32))
                .context("missing peer key ID")?;
            let ver = neg.i32_field(3).unwrap_or(2) as u64;
            (id, ver)
        } else {
            let shared_val = self.talk(
                "getLastE2EEGroupSharedKey",
                &wire::args_get_last_e2ee_group_shared_key(2, to),
            )?;
            let shared = shared_val
                .as_struct()
                .context("invalid E2EEGroupSharedKey")?;
            let id = shared
                .i32_field(2)
                .map(|k| u64::from(k as u32))
                .context("missing group key ID")?;
            let ver = shared.i32_field(9).unwrap_or(2) as u64;
            (id, ver)
        };
        let shared = e2ee::message_channel(
            &mut self.api,
            &self.my_mid,
            &if is_direct {
                e2ee::Channel::Direct {
                    mid: to.into(),
                    own_key_id: sender_id,
                    peer_key_id: receiver_id,
                }
            } else {
                e2ee::Channel::Group {
                    mid: to.into(),
                    group_key_id: receiver_id,
                    sender: self.my_mid.clone(),
                    sender_key_id: sender_id,
                }
            },
            true,
            version,
        )
        .map_err(|err| err.error)?;
        let plaintext = serde_json::to_vec(payload)?;
        let sender_bytes = u32::try_from(sender_id)?.to_be_bytes().to_vec();
        let receiver_bytes = u32::try_from(receiver_id)?.to_be_bytes().to_vec();
        let raw_chunks = if version == 1 {
            let mut salt = [0u8; 8];
            crate::fill_random(&mut salt)?;
            let (enc, mac) = crypto::encrypt_v1(&shared, &salt, &plaintext);
            vec![
                salt.to_vec(),
                enc,
                mac.to_vec(),
                sender_bytes,
                receiver_bytes,
            ]
        } else {
            ensure!(version == 2, "unsupported encryption version");
            let mut salt = [0u8; 16];
            crate::fill_random(&mut salt)?;
            self.sequence = self.sequence.checked_add(1).context("sequence exhausted")?;
            let mut nonce = [0u8; 12];
            nonce[..8].copy_from_slice(&self.sequence.to_be_bytes());
            crate::fill_random(&mut nonce[8..])?;
            let aad = crypto::aad_v2(
                to,
                &self.my_mid,
                u32::try_from(sender_id)?,
                u32::try_from(receiver_id)?,
                2,
                u32::try_from(content_type)?,
            );
            let ct = crypto::encrypt_v2(&shared, &salt, &nonce, &aad, &plaintext)?;
            vec![
                salt.to_vec(),
                ct,
                nonce.to_vec(),
                sender_bytes,
                receiver_bytes,
            ]
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_millis()
            .to_string();
        let msg = json!({"to":to,"from":self.my_mid,"toType":match mid_kind(to) {Some(MidKind::Group)=>2,Some(MidKind::Room)=>1,_=>0},
            "createdTime":now,"sessionId":0,"contentType":content_type,"hasContent":content_type != 0,
            "contentMetadata":{"e2eeVersion":version.to_string()}});
        Ok((msg, raw_chunks))
    }
}

fn mentioned(metadata: &Value, my_mid: &str) -> bool {
    let value = if metadata["MENTION"].is_object() {
        Some(metadata["MENTION"].clone())
    } else {
        metadata["MENTION"]
            .as_str()
            .and_then(|v| serde_json::from_str::<Value>(v).ok())
    };
    value
        .as_ref()
        .and_then(|v| v["MENTIONEES"].as_array())
        .is_some_and(|mentions| {
            mentions.iter().any(|mention| {
                mention["M"].as_str() == Some(my_mid) || mention["A"].as_str() == Some("1")
            })
        })
}

fn merge_decrypted(data: &mut Value, body: &Value) {
    if !data["contentMetadata"].is_object() {
        data["contentMetadata"] = json!({});
    }
    for field in ["text", "location"] {
        if !body[field].is_null() {
            data[field] = body[field].clone();
        }
    }
    if !body["REPLACE"].is_null() {
        data["contentMetadata"]["REPLACE"] = body["REPLACE"].clone();
    }
    for (source, target) in [("keyMaterial", "ENC_KM"), ("fileName", "FILE_NAME")] {
        if let Some(value) = body[source].as_str() {
            data["contentMetadata"][target] = json!(value);
        }
    }
}

fn normalize_older(before: &str, mut messages: Vec<MessageInput>) -> Vec<MessageInput> {
    let mut ids = std::collections::BTreeSet::new();
    messages.retain(|m| m.server_id.as_str() != before && ids.insert(m.server_id.clone()));
    sort_messages(&mut messages);
    messages
}

fn contact_name(contact: &Value) -> Option<&str> {
    contact["displayNameOverridden"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            contact["displayName"]
                .as_str()
                .filter(|name| !name.trim().is_empty())
        })
}

fn message_timestamp(raw: &Value) -> i64 {
    ["createdTime", "deliveredTime"]
        .iter()
        .find_map(|field| wire_number(&raw[*field]).filter(|value| *value > 0))
        .unwrap_or(0)
}
fn message_id_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}
fn sort_messages(messages: &mut [MessageInput]) {
    messages.sort_by(|a, b| {
        a.created_ms
            .cmp(&b.created_ms)
            .then_with(|| a.server_id.cmp(&b.server_id))
    });
}

pub fn reaction_kind(value: &Value) -> Option<ReactionKind> {
    if let Some(id) = wire_number(&value["predefinedReactionType"]) {
        Some(ReactionKind::Predefined(id))
    } else if value["paidReactionType"].is_object() {
        Some(ReactionKind::Paid(Asset::paid_reaction(
            &value["paidReactionType"],
        )))
    } else {
        None
    }
}
pub fn reactions(value: &Value) -> Vec<Reaction> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            Some(Reaction {
                actor: v["fromUserMid"].as_str().unwrap_or_default().into(),
                kind: reaction_kind(&v["reactionType"])?,
            })
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct ReadRange {
    pub chat: String,
    pub reader: String,
    pub start: String,
    pub end: String,
    pub open_end: bool,
}
fn parse_read_ranges(data: &Value) -> Vec<ReadRange> {
    let mut ranges = Vec::new();
    for chat in data.as_array().into_iter().flatten() {
        let Some(id) = chat["chatId"].as_str() else {
            continue;
        };
        for (reader, values) in chat["ranges"].as_object().into_iter().flatten() {
            for range in values.as_array().into_iter().flatten() {
                if let (Some(start), Some(end)) = (
                    range["startMessageId"].as_str(),
                    range["endMessageId"].as_str(),
                ) && (end == "1" || message_id_cmp(start, end).is_le())
                {
                    ranges.push(ReadRange {
                        chat: id.into(),
                        reader: reader.clone(),
                        start: start.into(),
                        end: end.into(),
                        open_end: end == "1",
                    });
                }
            }
        }
    }
    ranges
}

fn load_chat(chat: &str, mut talk: impl FnMut(&str, &TStruct) -> Result<TValue>) -> Result<Value> {
    let val = talk(
        "getChats",
        &wire::args_get_chats(&[chat.to_owned()], true, true, 1),
    )?;
    let response = wire::decode_chats_response(&val);
    response["chats"]
        .as_array()
        .and_then(|c| c.first())
        .cloned()
        .context("missing chat")
}

fn load_members(
    chat: &str,
    my_mid: &str,
    mut talk: impl FnMut(&str, &TStruct) -> Result<TValue>,
) -> Result<Vec<Member>> {
    ensure!(mid_kind(chat) != Some(MidKind::User), "not a group or room");
    let full = load_chat(chat, &mut talk)?;
    let mut ids = rich::member_mids(&full, my_mid).context("missing members")?;
    let invited: Vec<String> = full
        .pointer("/extra/groupExtra/inviteeMids")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    for id in &invited {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    let mut contacts = HashMap::new();
    for chunk in ids.chunks(100) {
        let val = talk("getContactsV2", &wire::args_get_contacts_v2(chunk))?;
        let response = wire::decode_contacts_v2(&val);
        ensure!(response["contacts"].is_object(), "missing contacts");
        for id in chunk {
            contacts.insert(id.clone(), response["contacts"][id]["contact"].clone());
        }
    }
    Ok(ids
        .iter()
        .filter_map(|id| {
            let mut member = member_identity(id, contacts.get(id).unwrap_or(&Value::Null), my_mid)?;
            member.contact.profile.invited = invited.contains(id);
            Some(member)
        })
        .collect())
}

fn attach_reply(message: &mut Value, reply: Option<&crate::store::ReplyReference>) {
    if let Some(reply) = reply {
        message["relatedMessageId"] = json!(reply.message_id);
        message["messageRelationType"] = json!(3);
        message["relatedMessageServiceCode"] = json!(reply.service_code.unwrap_or(1));
    }
}

#[cfg(test)]
mod protocol_tests {
    use super::*;
    #[test]
    fn member_identity_uses_existing_contact_names_and_unknown_fallback() {
        let known = member_identity(
            "other",
            &json!({"displayNameOverridden":"Alias","displayName":"Name","statusMessage":"Hello","picturePath":"/avatar"}),
            "self",
        ).unwrap();
        assert_eq!(known.contact.name.as_deref(), Some("Alias"));
        assert_eq!(known.contact.status, "Hello");
        assert!(!known.is_self);
        for contact in [Value::Null, json!({"displayName":"  "})] {
            let member = member_identity("self", &contact, "self").unwrap();
            assert_eq!(member.contact.name, None);
            assert!(member.is_self);
            assert!(member.contact.avatar.is_none());
        }
    }
}

#[cfg(test)]
mod read_tests {
    use super::*;
    #[test]
    fn preserves_member_ranges_and_open_sentinel() {
        let ranges = parse_read_ranges(
            &json!([{"chatId":"group","ranges":{"member":[{"startMessageId":"4","endMessageId":"9"},{"startMessageId":"10","endMessageId":"1"}]}}]),
        );
        assert_eq!(ranges.len(), 2);
        assert!(ranges[1].open_end);
        assert!(!ranges[0].open_end);
        assert_eq!(ranges[0].reader, "member");
        assert_eq!(ranges[0].start, "4");
        assert_eq!(ranges[0].end, "9");
    }
}

#[cfg(test)]
mod decrypted_metadata_tests {
    use super::*;
    #[test]
    fn decrypted_replace_and_attachment_details_reach_rich_parser() {
        let mut raw = json!({"contentType":0,"contentMetadata":null});
        let body = json!({"text":"日😀[笑]","REPLACE":{"sticon":{"resources":[{"S":3,"E":6,"productId":"synthetic","sticonId":"1"}]}},"keyMaterial":"synthetic-key","fileName":"example.txt"});
        merge_decrypted(&mut raw, &body);
        let rich = rich::parse(&raw);
        assert_eq!(rich.emoji.len(), 1);
        assert_eq!(rich.emoji[0].fallback, "[笑]");
        assert_eq!(raw["contentMetadata"]["ENC_KM"], "synthetic-key");
        assert_eq!(raw["contentMetadata"]["FILE_NAME"], "example.txt");
    }
}

#[cfg(test)]
mod ordering_tests {
    use super::message_id_cmp;
    #[test]
    fn message_ids_sort_numerically_beyond_u64() {
        assert!(message_id_cmp("2", "10").is_lt());
        assert!(message_id_cmp("9999999999999999999", "18446744073709551616").is_lt());
    }
}
