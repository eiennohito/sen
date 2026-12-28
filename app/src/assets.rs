//! Visible asset requests.
use sen::{client::desktop::assets::Asset, engine::Intent};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

#[derive(Clone, Default)]
pub(crate) struct Assets {
    requested: Rc<RefCell<HashSet<u64>>>,
    reloads: Rc<RefCell<HashMap<String, Asset>>>,
}
impl Assets {
    pub(crate) fn is_tracked(&self, key: &str) -> bool {
        self.reloads.borrow().contains_key(key)
    }
    pub(crate) fn evicted(&mut self, key: &str) {
        if let Some(asset) = self.reloads.borrow_mut().remove(key) {
            self.requested.borrow_mut().remove(&identity(&asset));
        }
    }
    pub(crate) fn request(&mut self, asset: &Asset) -> bool {
        if !self.requested.borrow_mut().insert(identity(asset)) {
            return false;
        }
        self.reloads
            .borrow_mut()
            .insert(asset.key(), asset.request());
        true
    }
    pub(crate) fn reload(&self, key: &str, sender: &sen::engine::Sender) {
        if let Some(asset) = self.reloads.borrow().get(key) {
            sender.send(Intent::Asset(asset.clone()));
        }
    }
    pub(crate) fn stickers(
        &mut self,
        state: &sen::controller::AppState,
        selected: usize,
        sender: &sen::engine::Sender,
    ) {
        for asset in sticker_assets(state, selected) {
            if self.request(asset) {
                sender.send(Intent::Asset(asset.clone()));
            }
        }
    }
    pub(crate) fn visible(
        &mut self,
        state: &sen::controller::AppState,
        selected: usize,
        sender: &sen::engine::Sender,
    ) {
        for asset in self.collect_visible(state, selected) {
            sender.send(Intent::Asset(asset));
        }
    }
    fn collect_visible(
        &mut self,
        state: &sen::controller::AppState,
        selected: usize,
    ) -> Vec<Asset> {
        let chat_avatar = |id: &sen::store::ChatId| {
            let chat = state.chats.get(id).map(|c| &c.chat);
            if chat.is_some_and(|c| c.is_group) {
                chat.and_then(|c| c.avatar.as_ref())
            } else {
                state
                    .contact(&id.0)
                    .and_then(|c| c.avatar.as_ref())
                    .or_else(|| chat.and_then(|c| c.avatar.as_ref()))
            }
        };

        // Collect high-to-low priority so LIFO Fetchers pops the most visible
        // items first and evicts only bulk friends if the queue hits its bound.
        let mut pending = Vec::new();
        let mut enqueue = |asset: &Asset| {
            if self.request(asset) {
                pending.push(asset.clone());
            }
        };

        if let Some(asset) = state.self_contact.avatar.as_ref() {
            enqueue(asset);
        }
        if let Some(id) = state.selected.as_ref()
            && let Some(asset) = chat_avatar(id)
        {
            enqueue(asset);
        }
        for id in &state.chat_order {
            if let Some(asset) = chat_avatar(id) {
                enqueue(asset);
            }
        }
        for asset in state.chats.values().filter_map(|c| c.chat.avatar.as_ref()) {
            enqueue(asset);
        }
        for asset in state
            .members
            .iter()
            .filter_map(|m| m.contact.avatar.as_ref())
        {
            enqueue(asset);
        }
        for m in state
            .messages
            .values()
            .chain(state.chats.values().filter_map(|c| c.preview.as_ref()))
            .chain(state.reply_targets.values())
        {
            if let Some(asset) = m.body.image() {
                enqueue(asset);
            }
            for asset in m.body.spans().iter().filter_map(Asset::inline_emoji) {
                enqueue(&asset);
            }
            for reaction in &m.reactions {
                if let sen::store::ReactionKind::Paid(Some(asset)) = &reaction.kind {
                    enqueue(asset);
                }
            }
            if let Some(asset) = state.contact(&m.sender_id).and_then(|c| c.avatar.as_ref()) {
                enqueue(asset);
            }
        }
        for asset in sticker_assets(state, selected) {
            enqueue(asset);
        }
        for asset in state
            .friends
            .iter()
            .filter_map(|f| f.avatar.as_ref())
            .chain(state.contacts.values().filter_map(|f| f.avatar.as_ref()))
        {
            enqueue(asset);
        }

        pending.reverse();
        pending
    }
}

fn sticker_assets(
    state: &sen::controller::AppState,
    selected: usize,
) -> impl Iterator<Item = &Asset> {
    state
        .sticker_packages
        .iter()
        .enumerate()
        .flat_map(move |(index, package)| {
            package
                .stickers
                .iter()
                .take(if index == selected {
                    package.stickers.len()
                } else {
                    1
                })
                .filter_map(|sticker| sticker.image())
        })
}

fn identity(asset: &Asset) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    asset.hash(&mut hash);
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requests_distinguish_failures_for_the_same_url() {
        use sen::client::desktop::assets::Failure;
        let mut value = serde_json::to_value(sen::backend::FakeBackend::asset(true)).unwrap();
        let mut assets = Assets::default();
        for failure in [Failure::Timeout, Failure::Http(404)] {
            value["failure"] = serde_json::to_value(failure).unwrap();
            let asset: Asset = serde_json::from_value(value.clone()).unwrap();
            assert!(assets.request(&asset));
            assert!(!assets.request(&asset));
        }
    }
    #[test]
    fn local_requests_deduplicate_by_identity_without_retaining_preview_bytes() {
        let asset = Asset::local(sen::attachments::Attachment {
            path: "synthetic.png".into(),
            name: "synthetic.png".into(),
            size: 4,
            photo: None,
            preview: vec![42; 1024],
            clipboard: false,
        });
        let mut assets = Assets::default();
        assert!(assets.request(&asset));
        assert!(!assets.request(&asset.request()));
        let reloads = assets.reloads.borrow();
        let reload = &reloads[&asset.key()];
        assert!(reload.local_attachment().is_none());
        assert_eq!(reload.key(), asset.key());
        drop(reloads);
        assets.evicted(&asset.key());
        assert!(assets.request(&asset));
    }
    #[test]
    fn visible_sends_self_and_chat_avatars_after_bulk_friends_for_lifo_queue() {
        use sen::{
            controller::AppState,
            store::{ChatId, ChatInput, ChatListItem, Friend},
        };
        let own_avatar = Asset::avatar("/self").unwrap();
        let dm_contact_avatar = Asset::avatar("/dm-contact").unwrap();
        let dm_chat_fallback = Asset::avatar("/dm-fallback").unwrap();
        let group_avatar = Asset::avatar("/group").unwrap();
        let dm_id = ChatId("dm".into());
        let group_id = ChatId("group".into());
        let mut state = AppState::default();
        state.self_contact.avatar = Some(own_avatar.clone());
        state.chat_order = vec![dm_id.clone(), group_id.clone()];
        state.chats.insert(
            dm_id.clone(),
            ChatListItem {
                unread_count: 0,
                chat: ChatInput {
                    id: dm_id.clone(),
                    is_group: false,
                    avatar: Some(dm_chat_fallback.clone()),
                    ..Default::default()
                },
                preview: None,
                activity_ms: 2,
                failed_count: 0,
                draft: None,
            },
        );
        state.chats.insert(
            group_id.clone(),
            ChatListItem {
                unread_count: 0,
                chat: ChatInput {
                    id: group_id.clone(),
                    is_group: true,
                    avatar: Some(group_avatar.clone()),
                    ..Default::default()
                },
                preview: None,
                activity_ms: 1,
                failed_count: 0,
                draft: None,
            },
        );
        state.contacts.insert(
            dm_id.0.clone(),
            Friend {
                id: dm_id.0.clone(),
                avatar: Some(dm_contact_avatar.clone()),
                ..Default::default()
            },
        );
        // Share the 1:1 chat's contact avatar with a friend entry.
        state.friends.push(Friend {
            id: dm_id.0,
            avatar: Some(dm_contact_avatar.clone()),
            ..Default::default()
        });
        let bulk_keys: Vec<_> = (0..30)
            .map(|i| {
                let avatar = Asset::avatar(&format!("/bulk-{i}")).unwrap();
                state.friends.push(Friend {
                    id: format!("bulk-{i}"),
                    avatar: Some(avatar.clone()),
                    ..Default::default()
                });
                avatar.key()
            })
            .collect();

        let mut assets = Assets::default();
        let keys: Vec<_> = assets
            .collect_visible(&state, 0)
            .into_iter()
            .map(|a| a.key())
            .collect();
        let pos = |key: &str| keys.iter().position(|k| k == key).unwrap();
        let last_bulk = bulk_keys.iter().map(|k| pos(k)).max().unwrap();

        assert_eq!(
            keys.iter()
                .filter(|k| **k == dm_contact_avatar.key())
                .count(),
            1,
            "shared 1:1 chat/friend avatar must be sent once"
        );
        assert!(pos(&own_avatar.key()) > last_bulk);
        assert!(pos(&dm_contact_avatar.key()) > last_bulk);
        assert!(pos(&group_avatar.key()) > last_bulk);
        assert!(pos(&dm_chat_fallback.key()) > last_bulk);
        assert!(pos(&own_avatar.key()) > pos(&dm_contact_avatar.key()));
        assert!(pos(&dm_contact_avatar.key()) > pos(&group_avatar.key()));
    }
}
