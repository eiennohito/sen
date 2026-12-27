//! Automatic, non-destructive migration from a Chrome-era `sen` SQLite store
//! (44-char opaque MIDs) to a native PC LEGY store (33-char canonical MIDs).
//!
//! Source databases are always opened strictly read-only (`SQLITE_OPEN_READ_ONLY`).
use super::messages::Segment;
use super::{ChatId, Cursor, Result, Store};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

pub const PENDING_MARKER: &str = "chrome-migration-pending";
pub const DONE_MARKER: &str = "chrome-migrated-from";

pub fn is_chrome_user_mid(mid: &str) -> bool {
    mid.len() > 33
        && mid.starts_with('U')
        && mid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

pub fn is_canonical_user_mid(mid: &str) -> bool {
    mid.len() == 33 && mid.starts_with('u') && mid[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn open_readonly(path: &Path) -> std::result::Result<Connection, rusqlite::Error> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn valid_source(root: &Path, old_mid: &str) -> bool {
    if !is_chrome_user_mid(old_mid) {
        return false;
    }
    crate::locations::account_directory(root, old_mid)
        .is_ok_and(|dir| dir.join("store.sqlite3").is_file())
}

fn read_display_name(db: &Path) -> Option<String> {
    let conn = open_readonly(db).ok()?;
    let json_text: String = conn
        .query_row(
            "SELECT profile_json FROM account WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .ok()?;
    let value: Value = serde_json::from_str(&json_text).ok()?;
    value["displayName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Discovers a Chrome-era account directory under `root` to migrate into `new_mid`.
/// Returns `None` if `new_mid` is not canonical, already migrated, or no unambiguous
/// Chrome source store exists.
pub fn discover_source(
    root: &Path,
    new_mid: &str,
    display_name: &str,
    previous_last_account: Option<&str>,
) -> Option<String> {
    if !is_canonical_user_mid(new_mid) {
        return None;
    }
    let new_dir = crate::locations::account_directory(root, new_mid).ok()?;
    if new_dir.join(DONE_MARKER).is_file() {
        return None;
    }
    if let Ok(pending) = std::fs::read_to_string(new_dir.join(PENDING_MARKER)) {
        let mid = pending.trim();
        if valid_source(root, mid) {
            return Some(mid.to_owned());
        }
    }
    if let Some(prev) = previous_last_account.map(str::trim)
        && valid_source(root, prev)
    {
        return Some(prev.to_owned());
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return None;
    };
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str()
            && valid_source(root, name)
        {
            candidates.push(name.to_owned());
        }
    }
    if candidates.len() == 1 {
        return candidates.pop();
    }
    if candidates.len() > 1 && !display_name.is_empty() {
        let mut matches = candidates.into_iter().filter(|mid| {
            crate::locations::account_directory(root, mid)
                .ok()
                .and_then(|dir| read_display_name(&dir.join("store.sqlite3")))
                .as_deref()
                == Some(display_name)
        });
        let first = matches.next()?;
        if matches.next().is_none() {
            return Some(first);
        }
    }
    None
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChromeMigrationReport {
    pub mapped_mids: usize,
    pub imported_messages: usize,
    pub imported_segments: usize,
    pub imported_withdrawals: usize,
    pub imported_drafts: usize,
    pub updated_prefs: bool,
}

impl ChromeMigrationReport {
    pub fn any_changes(&self) -> bool {
        self.imported_messages > 0
            || self.imported_segments > 0
            || self.imported_withdrawals > 0
            || self.imported_drafts > 0
            || self.updated_prefs
    }
}

fn user_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get(0))?)
}

fn unique_string_index(conn: &Connection, sql: &str) -> Result<HashMap<(i64, String), String>> {
    let mut buckets: HashMap<(i64, String), Vec<String>> = HashMap::new();
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    for row in rows {
        let (mid, flag, Some(val)) = row? else {
            continue;
        };
        if val.is_empty() {
            continue;
        }
        buckets.entry((flag, val)).or_default().push(mid);
    }
    Ok(buckets
        .into_iter()
        .filter_map(|(k, mut v)| (v.len() == 1).then(|| (k, v.pop().unwrap())))
        .collect())
}

fn unique_pair_index(conn: &Connection, sql: &str) -> Result<HashMap<(String, String), String>> {
    let mut buckets: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    for row in rows {
        let (id, Some(a), Some(b)) = row? else {
            continue;
        };
        if a.is_empty() || b.is_empty() {
            continue;
        }
        buckets.entry((a, b)).or_default().push(id);
    }
    Ok(buckets
        .into_iter()
        .filter_map(|(k, mut v)| (v.len() == 1).then(|| (k, v.pop().unwrap())))
        .collect())
}

fn build_mid_map(old: &Connection, new: &Connection) -> Result<HashMap<String, String>> {
    let mut mid_map = HashMap::new();
    let mut add = |old_mid: &str, new_mid: &str| {
        if old_mid.is_empty() || new_mid.is_empty() {
            return;
        }
        mid_map
            .entry(old_mid.to_owned())
            .or_insert_with(|| new_mid.to_owned());
    };

    // 1. Own account MID
    let old_own: Option<String> = old
        .query_row("SELECT own_mid FROM account WHERE singleton=1", [], |r| {
            r.get(0)
        })
        .optional()?;
    let new_own: Option<String> = new
        .query_row("SELECT own_mid FROM account WHERE singleton=1", [], |r| {
            r.get(0)
        })
        .optional()?;
    if let (Some(om), Some(nm)) = (old_own, new_own) {
        add(&om, &nm);
    }

    // 2. Exact message.server_id overlap
    let mut old_msgs: HashMap<String, (String, String)> = HashMap::new();
    {
        let mut stmt = old.prepare(
            "SELECT server_id, chat_id, sender_id FROM message WHERE server_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (sid, cid, sender) = row?;
            old_msgs.insert(sid, (cid, sender));
        }
    }
    {
        let mut stmt = new.prepare(
            "SELECT server_id, chat_id, sender_id FROM message WHERE server_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (sid, new_chat, new_sender) = row?;
            if let Some((old_chat, old_sender)) = old_msgs.get(&sid) {
                add(old_chat, &new_chat);
                add(old_sender, &new_sender);
            }
        }
    }

    // 3. Unique (is_group, avatar) match on contact
    let old_avatar = unique_string_index(old, "SELECT mid, is_group, avatar FROM contact")?;
    let new_avatar = unique_string_index(new, "SELECT mid, is_group, avatar FROM contact")?;
    for (k, om) in old_avatar {
        if let Some(nm) = new_avatar.get(&k) {
            add(&om, nm);
        }
    }

    // 4. Unique (is_group, original_name) match on contact
    let old_name = unique_string_index(old, "SELECT mid, is_group, original_name FROM contact")?;
    let new_name = unique_string_index(new, "SELECT mid, is_group, original_name FROM contact")?;
    for (k, om) in old_name {
        if let Some(nm) = new_name.get(&k) {
            add(&om, nm);
        }
    }

    // 5. Unique (title, avatar) match on group chat
    let old_group_ta = unique_pair_index(
        old,
        "SELECT chat_id, title, avatar FROM chat WHERE is_group=1",
    )?;
    let new_group_ta = unique_pair_index(
        new,
        "SELECT chat_id, title, avatar FROM chat WHERE is_group=1",
    )?;
    for (k, oc) in old_group_ta {
        if let Some(nc) = new_group_ta.get(&k) {
            add(&oc, nc);
        }
    }

    // 6. Group chat matching by mapped member overlap (>= 2 mapped members, unique top score)
    let load_members = |conn: &Connection| -> Result<HashMap<String, BTreeSet<String>>> {
        let mut map: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut stmt = conn.prepare("SELECT chat_id, mid FROM member")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (cid, mid) = row?;
            map.entry(cid).or_default().insert(mid);
        }
        Ok(map)
    };
    let old_members = load_members(old)?;
    let new_members = load_members(new)?;
    drop(add);
    let mut old_groups = old.prepare("SELECT chat_id FROM chat WHERE is_group=1")?;
    let group_rows = old_groups.query_map([], |r| r.get::<_, String>(0))?;
    let mut group_matches = Vec::new();
    for row in group_rows {
        let oc = row?;
        if mid_map.contains_key(&oc) {
            continue;
        }
        let Some(members) = old_members.get(&oc) else {
            continue;
        };
        let mapped: BTreeSet<&str> = members
            .iter()
            .filter_map(|m| mid_map.get(m).map(String::as_str))
            .collect();
        if mapped.len() < 2 {
            continue;
        }
        let mut best: Option<(usize, &str)> = None;
        let mut tied = false;
        for (nc, nm) in &new_members {
            let score = mapped.iter().filter(|m| nm.contains(**m)).count();
            if score < 2 {
                continue;
            }
            match best {
                None => {
                    best = Some((score, nc.as_str()));
                    tied = false;
                }
                Some((best_score, _)) if score > best_score => {
                    best = Some((score, nc.as_str()));
                    tied = false;
                }
                Some((best_score, _)) if score == best_score => {
                    tied = true;
                }
                _ => {}
            }
        }
        if !tied && let Some((_, nc)) = best {
            group_matches.push((oc, nc.to_owned()));
        }
    }
    for (oc, nc) in group_matches {
        mid_map.entry(oc).or_insert(nc);
    }

    Ok(mid_map)
}

fn rewrite_body(body_json: &str, mid_map: &HashMap<String, String>) -> String {
    let Ok(mut body) = serde_json::from_str::<Value>(body_json) else {
        return body_json.to_owned();
    };
    let Some(obj) = body.as_object_mut() else {
        return body_json.to_owned();
    };
    let mut changed = false;
    if let Some(contact) = obj.get_mut("Contact").and_then(Value::as_object_mut)
        && let Some(old_mid) = contact.get("mid").and_then(Value::as_str)
        && let Some(new_mid) = mid_map.get(old_mid)
    {
        contact.insert("mid".into(), Value::String(new_mid.clone()));
        changed = true;
    }
    if let Some(system) = obj.get_mut("System").and_then(Value::as_object_mut)
        && let Some(params) = system.get("params").and_then(Value::as_str)
        && !params.is_empty()
    {
        let rewritten = params
            .split('\x1e')
            .map(|group| {
                group
                    .split('\x1f')
                    .map(|unit| mid_map.get(unit).map_or(unit, String::as_str))
                    .collect::<Vec<_>>()
                    .join("\x1f")
            })
            .collect::<Vec<_>>()
            .join("\x1e");
        if rewritten != params {
            system.insert("params".into(), Value::String(rewritten));
            changed = true;
        }
    }
    if changed {
        serde_json::to_string(&body).unwrap_or_else(|_| body_json.to_owned())
    } else {
        body_json.to_owned()
    }
}

fn rewrite_reactions(reactions_json: &str, mid_map: &HashMap<String, String>) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(reactions_json) else {
        return reactions_json.to_owned();
    };
    let Some(items) = value.as_array_mut() else {
        return reactions_json.to_owned();
    };
    let mut changed = false;
    for item in items {
        if let Some(obj) = item.as_object_mut()
            && let Some(actor) = obj.get("actor").and_then(Value::as_str)
            && let Some(new_actor) = mid_map.get(actor)
        {
            obj.insert("actor".into(), Value::String(new_actor.clone()));
            changed = true;
        }
    }
    if changed {
        serde_json::to_string(&value).unwrap_or_else(|_| reactions_json.to_owned())
    } else {
        reactions_json.to_owned()
    }
}

fn rewrite_reply(reply_json: &str, mid_map: &HashMap<String, String>) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(reply_json) else {
        return reply_json.to_owned();
    };
    let Some(obj) = value.as_object_mut() else {
        return reply_json.to_owned();
    };
    if let Some(sender) = obj.get("sender_id").and_then(Value::as_str)
        && let Some(new_sender) = mid_map.get(sender)
    {
        obj.insert("sender_id".into(), Value::String(new_sender.clone()));
        return serde_json::to_string(&value).unwrap_or_else(|_| reply_json.to_owned());
    }
    reply_json.to_owned()
}

impl Store {
    /// Copies preferences from a Chrome-era store before chat sync completes,
    /// stripping `last_chat` so it never points at an unmapped Chrome MID.
    pub fn import_chrome_preferences(&mut self, old_db: &Path) -> Result<bool> {
        let old = open_readonly(old_db)?;
        if user_version(&old)? < 13 {
            return Ok(false);
        }
        let current_raw: String =
            self.conn
                .query_row("SELECT value FROM preferences WHERE singleton=1", [], |r| {
                    r.get(0)
                })?;
        if current_raw.trim() != "{}" {
            return Ok(false);
        }
        let Some(old_raw): Option<String> = old
            .query_row("SELECT value FROM preferences WHERE singleton=1", [], |r| {
                r.get(0)
            })
            .optional()?
        else {
            return Ok(false);
        };
        let Ok(mut value) = serde_json::from_str::<Value>(&old_raw) else {
            return Ok(false);
        };
        let Some(obj) = value.as_object_mut() else {
            return Ok(false);
        };
        if obj.is_empty() {
            return Ok(false);
        }
        obj.remove("last_chat");
        if obj.is_empty() {
            return Ok(false);
        }
        let encoded =
            serde_json::to_string(&value).map_err(|e| super::StoreError::Invalid(e.to_string()))?;
        self.conn.execute(
            "UPDATE preferences SET value=? WHERE singleton=1",
            [encoded],
        )?;
        self.writes += 1;
        Ok(true)
    }

    /// Non-destructively imports confirmed messages, segments, withdrawals, drafts,
    /// history cutoffs, and `last_chat` from a Chrome-era SQLite store into `self`.
    pub fn import_chrome_history(&mut self, old_db: &Path) -> Result<ChromeMigrationReport> {
        let old = open_readonly(old_db)?;
        let old_version = user_version(&old)?;
        if old_version < 13 {
            return Ok(ChromeMigrationReport::default());
        }
        let mid_map = build_mid_map(&old, &self.conn)?;
        let mut report = ChromeMigrationReport {
            mapped_mids: mid_map.len(),
            ..Default::default()
        };

        let tx = self.conn.transaction()?;
        let new_chats: HashSet<String> = {
            let mut stmt = tx.prepare("SELECT chat_id FROM chat")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };

        if old_version >= 18 {
            let mut stmt = old.prepare(
                "SELECT chat_id, history_before, cleared_unread, cleared_through FROM chat WHERE history_before IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?;
            for row in rows {
                let (old_chat, before, cleared_unread, cleared_through) = row?;
                if let Some(new_chat) = mid_map.get(&old_chat)
                    && new_chats.contains(new_chat)
                {
                    tx.execute(
                        "UPDATE chat SET
                            history_before=COALESCE(history_before, ?1),
                            cleared_unread=CASE WHEN history_before IS NULL THEN ?2 ELSE cleared_unread END,
                            cleared_through=CASE WHEN history_before IS NULL THEN ?3 ELSE cleared_through END
                         WHERE chat_id=?4",
                        params![before, cleared_unread, cleared_through, new_chat],
                    )?;
                }
            }
        } else if old_version >= 16 {
            let mut stmt = old.prepare(
                "SELECT chat_id, history_before FROM chat WHERE history_before IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (old_chat, before) = row?;
                if let Some(new_chat) = mid_map.get(&old_chat)
                    && new_chats.contains(new_chat)
                {
                    tx.execute(
                        "UPDATE chat SET history_before=COALESCE(history_before, ?1) WHERE chat_id=?2",
                        params![before, new_chat],
                    )?;
                }
            }
        }

        // Confirmed messages only (skip pending server_id IS NULL rows).
        {
            let mut stmt = old.prepare(
                "SELECT chat_id, server_id, local_id, request_seq, sort_ts, sort_id,
                        sender_id, outgoing, body_json, reactions_json, reactions_rev,
                        body_rev, delivery, created_at_local, mentioned, skip_badge, reply_json
                 FROM message
                 WHERE server_id IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, String>(12)?,
                    r.get::<_, i64>(13)?,
                    r.get::<_, i64>(14)?,
                    r.get::<_, i64>(15)?,
                    r.get::<_, String>(16)?,
                ))
            })?;
            for row in rows {
                let (
                    old_chat,
                    server_id,
                    local_id,
                    request_seq,
                    sort_ts,
                    sort_id,
                    old_sender,
                    outgoing,
                    body_json,
                    reactions_json,
                    reactions_rev,
                    body_rev,
                    delivery,
                    created_at_local,
                    mentioned,
                    skip_badge,
                    reply_json,
                ) = row?;
                let Some(new_chat) = mid_map.get(&old_chat) else {
                    continue;
                };
                if !new_chats.contains(new_chat) {
                    continue;
                }
                let new_sender = mid_map.get(&old_sender).unwrap_or(&old_sender);
                let new_body = rewrite_body(&body_json, &mid_map);
                let new_reactions = rewrite_reactions(&reactions_json, &mid_map);
                let new_reply = rewrite_reply(&reply_json, &mid_map);
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO message(
                        chat_id, server_id, local_id, request_seq, sort_ts, sort_id,
                        sender_id, outgoing, body_json, reactions_json, reactions_rev,
                        body_rev, delivery, created_at_local, mentioned, skip_badge, reply_json
                    ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                    params![
                        new_chat,
                        server_id,
                        local_id,
                        request_seq,
                        sort_ts,
                        sort_id,
                        new_sender,
                        outgoing,
                        new_body,
                        new_reactions,
                        reactions_rev,
                        body_rev,
                        delivery,
                        created_at_local,
                        mentioned,
                        skip_badge,
                        new_reply,
                    ],
                )?;
                report.imported_messages += inserted;
            }
        }

        // Segments merged cleanly via add_segment.
        {
            let mut stmt = old.prepare(
                "SELECT chat_id, lo_ts, lo_id, hi_ts, hi_id, reaches_start FROM segment",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, bool>(5)?,
                ))
            })?;
            for row in rows {
                let (old_chat, lo_ts, lo_id, hi_ts, hi_id, start) = row?;
                let Some(new_chat) = mid_map.get(&old_chat) else {
                    continue;
                };
                if !new_chats.contains(new_chat) {
                    continue;
                }
                super::messages::add_segment(
                    &tx,
                    &ChatId(new_chat.clone()),
                    Segment {
                        lo: Cursor {
                            sort_ts: lo_ts,
                            sort_id: lo_id,
                        },
                        hi: Cursor {
                            sort_ts: hi_ts,
                            sort_id: hi_id,
                        },
                        start,
                    },
                )?;
                report.imported_segments += 1;
            }
        }

        // Withdrawals.
        {
            let mut stmt = old.prepare("SELECT server_id FROM withdrawal")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for row in rows {
                let sid = row?;
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO withdrawal(server_id) VALUES(?)",
                    [sid],
                )?;
                report.imported_withdrawals += inserted;
            }
        }

        // Drafts.
        {
            let mut stmt = old
                .prepare("SELECT chat_id, text, cursor, updated, anchor, reply_json FROM draft")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })?;
            for row in rows {
                let (old_chat, text, cursor, updated, anchor, reply_json) = row?;
                let Some(new_chat) = mid_map.get(&old_chat) else {
                    continue;
                };
                if !new_chats.contains(new_chat) {
                    continue;
                }
                let new_reply = rewrite_reply(&reply_json, &mid_map);
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO draft(chat_id, text, cursor, updated, anchor, reply_json)
                     VALUES(?1,?2,?3,?4,?5,?6)",
                    params![new_chat, text, cursor, updated, anchor, new_reply],
                )?;
                report.imported_drafts += inserted;
            }
        }

        // Preferences & last_chat remapping.
        if let Some(old_raw) = old
            .query_row("SELECT value FROM preferences WHERE singleton=1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            && let Ok(Value::Object(mut old_obj)) = serde_json::from_str::<Value>(&old_raw)
        {
            let current_raw: String =
                tx.query_row("SELECT value FROM preferences WHERE singleton=1", [], |r| {
                    r.get(0)
                })?;
            if let Ok(Value::Object(mut cur_obj)) = serde_json::from_str::<Value>(&current_raw) {
                let mut changed = false;
                if cur_obj.is_empty() && !old_obj.is_empty() {
                    if let Some(last) = old_obj.remove("last_chat")
                        && let Some(old_last) = last.as_str()
                        && let Some(new_last) = mid_map.get(old_last)
                        && new_chats.contains(new_last)
                    {
                        old_obj.insert("last_chat".into(), Value::String(new_last.clone()));
                    }
                    cur_obj = old_obj;
                    changed = !cur_obj.is_empty();
                } else if cur_obj
                    .get("last_chat")
                    .is_none_or(|v| v.is_null() || v.as_str().is_some_and(str::is_empty))
                    && let Some(old_last) = old_obj.get("last_chat").and_then(Value::as_str)
                    && let Some(new_last) = mid_map.get(old_last)
                    && new_chats.contains(new_last)
                {
                    cur_obj.insert("last_chat".into(), Value::String(new_last.clone()));
                    changed = true;
                }
                if changed {
                    let encoded = serde_json::to_string(&Value::Object(cur_obj))
                        .map_err(|e| super::StoreError::Invalid(e.to_string()))?;
                    tx.execute(
                        "UPDATE preferences SET value=? WHERE singleton=1",
                        [encoded],
                    )?;
                    report.updated_prefs = true;
                }
            }
        }

        tx.commit()?;
        if report.any_changes() {
            self.writes += 1;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::SCHEMA_VERSION;

    fn make_store(dir: &Path, own_mid: &str, display_name: &str) -> Store {
        let store = Store::open(dir).unwrap();
        let profile = serde_json::json!({ "displayName": display_name }).to_string();
        store
            .conn
            .execute(
                "UPDATE account SET own_mid=?1, profile_json=?2 WHERE singleton=1",
                params![own_mid, profile],
            )
            .unwrap();
        store
            .conn
            .pragma_update(None, "user_version", SCHEMA_VERSION)
            .unwrap();
        store
    }

    #[test]
    fn discover_source_handles_pending_prev_single_ambiguous_and_done() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let new_mid = format!("u{}", "0".repeat(32));
        let old_a = format!("U{}", "a".repeat(43));
        let old_b = format!("U{}", "b".repeat(43));

        // Non-canonical target MID is ignored.
        assert_eq!(discover_source(root, &old_a, "Alice", None), None);

        // Single Chrome dir discovered automatically.
        let _sa = make_store(&root.join(&old_a), &old_a, "Alice");
        assert_eq!(
            discover_source(root, &new_mid, "Alice", None).as_deref(),
            Some(old_a.as_str())
        );

        // Multiple Chrome dirs disambiguated by displayName.
        let _sb = make_store(&root.join(&old_b), &old_b, "Bob");
        assert_eq!(
            discover_source(root, &new_mid, "Bob", None).as_deref(),
            Some(old_b.as_str())
        );
        // Ambiguous displayName without previous_last_account returns None.
        assert_eq!(discover_source(root, &new_mid, "Unknown", None), None);
        // previous_last_account breaks ties.
        assert_eq!(
            discover_source(root, &new_mid, "Unknown", Some(&old_a)).as_deref(),
            Some(old_a.as_str())
        );

        // Pending marker wins over previous_last_account.
        let new_dir = root.join(&new_mid);
        std::fs::create_dir_all(&new_dir).unwrap();
        std::fs::write(new_dir.join(PENDING_MARKER), &old_b).unwrap();
        assert_eq!(
            discover_source(root, &new_mid, "Alice", Some(&old_a)).as_deref(),
            Some(old_b.as_str())
        );

        // Done marker suppresses discovery.
        std::fs::write(new_dir.join(DONE_MARKER), &old_b).unwrap();
        assert_eq!(discover_source(root, &new_mid, "Bob", Some(&old_b)), None);
    }

    #[test]
    fn imports_preferences_and_history_non_destructively_and_idempotently() {
        let tmp = tempfile::tempdir().unwrap();
        let old_self = format!("U{}", "a".repeat(43));
        let old_alice = format!("U{}", "b".repeat(43));
        let old_bob = format!("U{}", "c".repeat(43));
        let old_carol = format!("U{}", "d".repeat(43));
        let old_group_ta = format!("C{}", "e".repeat(43));
        let old_group_mem = format!("C{}", "f".repeat(43));

        let new_self = format!("u{}", "0".repeat(32));
        let new_alice = format!("u{}", "1".repeat(32));
        let new_bob = format!("u{}", "2".repeat(32));
        let new_carol = format!("u{}", "3".repeat(32));
        let new_group_ta = format!("c{}", "4".repeat(32));
        let new_group_mem = format!("c{}", "5".repeat(32));

        let old_dir = tmp.path().join(&old_self);
        let new_dir = tmp.path().join(&new_self);
        let old = make_store(&old_dir, &old_self, "Me");
        let old_db = old_dir.join("store.sqlite3");

        // Contacts: Alice matched by server_id, Bob by unique avatar, Carol by unique original_name.
        old.conn.execute(
            "INSERT INTO contact(mid,name,status,is_group,avatar,original_name,account_type) VALUES(?1,'Alice','',0,NULL,NULL,0)",
            [&old_alice],
        ).unwrap();
        old.conn.execute(
            "INSERT INTO contact(mid,name,status,is_group,avatar,original_name,account_type) VALUES(?1,'Bob','',0,'/bob-av',NULL,0)",
            [&old_bob],
        ).unwrap();
        old.conn.execute(
            "INSERT INTO contact(mid,name,status,is_group,avatar,original_name,account_type) VALUES(?1,'Carol','',0,NULL,'Carol Orig',0)",
            [&old_carol],
        ).unwrap();
        old.conn.execute(
            "INSERT INTO chat(chat_id,is_group,title,avatar,history_before,cleared_unread,cleared_through) VALUES(?1,0,'Alice',NULL,500,2,'199')",
            [&old_alice],
        ).unwrap();
        old.conn
            .execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar) VALUES(?1,1,'Weekend','/wk-av')",
                [&old_group_ta],
            )
            .unwrap();
        old.conn
            .execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar) VALUES(?1,1,'Squad',NULL)",
                [&old_group_mem],
            )
            .unwrap();
        for m in [&old_alice, &old_bob] {
            old.conn
                .execute(
                    "INSERT INTO member(chat_id,mid,is_self,invited) VALUES(?1,?2,0,0)",
                    params![old_group_mem, m],
                )
                .unwrap();
        }
        // Overlap message (server_id=200)
        old.conn.execute(
            "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json)
             VALUES(?1,'200',2000,'200',?1,0,'{\"Text\":{\"text\":\"latest\"}}','[]',0,'Sent',2000,'null')",
            [&old_alice],
        ).unwrap();
        // Historical message with reaction + reply + contact body
        let body = serde_json::json!({ "Contact": { "mid": old_bob, "name": "Bob" } }).to_string();
        let react =
            serde_json::json!([{ "actor": old_self, "kind": { "Predefined": 2 } }]).to_string();
        let reply = serde_json::json!({ "message_id": "99", "sender_id": old_carol }).to_string();
        old.conn.execute(
            "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json)
             VALUES(?1,'100',1000,'100',?1,0,?2,?3,1,'Sent',1000,?4)",
            params![old_alice, body, react, reply],
        ).unwrap();
        // Pending message must be skipped.
        old.conn.execute(
            "INSERT INTO message(chat_id,server_id,local_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json)
             VALUES(?1,NULL,'local-1',3000,'3000',?2,1,'{\"Text\":{\"text\":\"unsent\"}}','[]',0,'Failed',3000,'null')",
            params![old_alice, old_self],
        ).unwrap();
        // System event in group matched by title+avatar
        let sys_body = serde_json::json!({
            "System": { "kind": "C_PN", "params": format!("{old_alice}\x1f{old_bob}\x1eWeekend") }
        })
        .to_string();
        old.conn.execute(
            "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json)
             VALUES(?1,'150',1500,'150',?2,0,?3,'[]',0,'Sent',1500,'null')",
            params![old_group_ta, old_alice, sys_body],
        ).unwrap();
        // Message in group matched by member overlap
        old.conn.execute(
            "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json)
             VALUES(?1,'160',1600,'160',?2,0,'{\"Text\":{\"text\":\"hi squad\"}}','[]',0,'Sent',1600,'null')",
            params![old_group_mem, old_bob],
        ).unwrap();
        old.conn
            .execute(
                "INSERT INTO segment VALUES(?1,1000,'100',2000,'200',1)",
                [&old_alice],
            )
            .unwrap();
        old.conn
            .execute("INSERT INTO withdrawal VALUES('88')", [])
            .unwrap();
        old.conn
            .execute(
                "INSERT INTO draft VALUES(?1,'wip',3,999,1,?2)",
                params![old_alice, reply],
            )
            .unwrap();
        old.conn
            .execute(
                "UPDATE preferences SET value=?1 WHERE singleton=1",
                [serde_json::json!({ "text_size": 16, "last_chat": old_alice }).to_string()],
            )
            .unwrap();
        drop(old);
        let old_bytes_before = std::fs::read(&old_db).unwrap();

        let mut new = make_store(&new_dir, &new_self, "Me");
        // Early prefs import strips last_chat before chats exist.
        assert!(new.import_chrome_preferences(&old_db).unwrap());
        let early_prefs: Value = serde_json::from_str(
            &new.conn
                .query_row("SELECT value FROM preferences WHERE singleton=1", [], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap(),
        )
        .unwrap();
        assert_eq!(early_prefs["text_size"], 16);
        assert!(early_prefs.get("last_chat").is_none());

        // Populate canonical contacts, chats, members, and overlapping segment/message.
        new.conn.execute(
            "INSERT INTO contact(mid,name,status,is_group,avatar,original_name,account_type) VALUES(?1,'Alice','',0,NULL,NULL,0)",
            [&new_alice],
        ).unwrap();
        new.conn.execute(
            "INSERT INTO contact(mid,name,status,is_group,avatar,original_name,account_type) VALUES(?1,'Bob','',0,'/bob-av',NULL,0)",
            [&new_bob],
        ).unwrap();
        new.conn.execute(
            "INSERT INTO contact(mid,name,status,is_group,avatar,original_name,account_type) VALUES(?1,'Carol','',0,NULL,'Carol Orig',0)",
            [&new_carol],
        ).unwrap();
        new.conn
            .execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar) VALUES(?1,0,'Alice',NULL)",
                [&new_alice],
            )
            .unwrap();
        new.conn
            .execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar) VALUES(?1,1,'Weekend','/wk-av')",
                [&new_group_ta],
            )
            .unwrap();
        new.conn
            .execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar) VALUES(?1,1,'Squad',NULL)",
                [&new_group_mem],
            )
            .unwrap();
        for m in [&new_alice, &new_bob] {
            new.conn
                .execute(
                    "INSERT INTO member(chat_id,mid,is_self,invited) VALUES(?1,?2,0,0)",
                    params![new_group_mem, m],
                )
                .unwrap();
        }
        new.conn.execute(
            "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json)
             VALUES(?1,'200',2000,'200',?1,0,'{\"Text\":{\"text\":\"latest\"}}','[]',0,'Sent',2000,'null')",
            [&new_alice],
        ).unwrap();
        new.conn
            .execute(
                "INSERT INTO segment VALUES(?1,1500,'150',2500,'250',0)",
                [&new_alice],
            )
            .unwrap();

        let report = new.import_chrome_history(&old_db).unwrap();
        assert_eq!(report.imported_messages, 3);
        assert_eq!(report.imported_withdrawals, 1);
        assert_eq!(report.imported_drafts, 1);
        assert!(report.updated_prefs);

        // Verify rewritten message fields.
        let (chat_id, sender_id, body_s, react_s, reply_s): (String, String, String, String, String) = new
            .conn
            .query_row(
                "SELECT chat_id, sender_id, body_json, reactions_json, reply_json FROM message WHERE server_id='100'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(chat_id, new_alice);
        assert_eq!(sender_id, new_alice);
        assert_eq!(
            serde_json::from_str::<Value>(&body_s).unwrap()["Contact"]["mid"],
            new_bob
        );
        assert_eq!(
            serde_json::from_str::<Value>(&react_s).unwrap()[0]["actor"],
            new_self
        );
        assert_eq!(
            serde_json::from_str::<Value>(&reply_s).unwrap()["sender_id"],
            new_carol
        );

        let sys_s: String = new
            .conn
            .query_row(
                "SELECT body_json FROM message WHERE server_id='150'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&sys_s).unwrap()["System"]["params"],
            format!("{new_alice}\x1f{new_bob}\x1eWeekend")
        );

        let squad_chat: String = new
            .conn
            .query_row(
                "SELECT chat_id FROM message WHERE server_id='160'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(squad_chat, new_group_mem);

        // Overlapping segments merged into a single contiguous segment.
        let segs = super::super::messages::segments(&new.conn, &ChatId(new_alice.clone())).unwrap();
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].lo.sort_id, "100");
        assert_eq!(segs[0].hi.sort_id, "250");
        assert!(segs[0].start);

        // history_before and last_chat copied/remapped.
        let (hb, cu, ct): (Option<i64>, i64, Option<String>) = new
            .conn
            .query_row(
                "SELECT history_before, cleared_unread, cleared_through FROM chat WHERE chat_id=?1",
                [&new_alice],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((hb, cu, ct.as_deref()), (Some(500), 2, Some("199")));
        let prefs: Value = serde_json::from_str(
            &new.conn
                .query_row("SELECT value FROM preferences WHERE singleton=1", [], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap(),
        )
        .unwrap();
        assert_eq!(prefs["last_chat"], new_alice);

        // Pending row was skipped.
        let pending: i64 = new
            .conn
            .query_row(
                "SELECT COUNT(*) FROM message WHERE server_id IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pending, 0);

        // Second run is idempotent.
        let second = new.import_chrome_history(&old_db).unwrap();
        assert_eq!(second.imported_messages, 0);
        assert_eq!(second.imported_withdrawals, 0);
        assert_eq!(second.imported_drafts, 0);
        assert!(!second.updated_prefs);

        // Old DB file was never modified.
        assert_eq!(std::fs::read(&old_db).unwrap(), old_bytes_before);
    }
}
