#!/usr/bin/env python3
"""One-time migrator from a Chrome-era sen SQLite store (44-char opaque MIDs)
to a native PC LEGY SQLite store (33-char canonical MIDs).

Opens --old strictly read-only. Rewrites MIDs across messages, segments,
withdrawals, drafts, reactions, replies, system events, and contact shares in a
single transaction on --new.
"""
import argparse
import json
import pathlib
import sqlite3
import sys


def open_readonly(path: pathlib.Path) -> sqlite3.Connection:
    uri = f"{path.resolve().as_uri()}?mode=ro"
    conn = sqlite3.connect(uri, uri=True)
    conn.row_factory = sqlite3.Row
    return conn


def build_mid_map(old: sqlite3.Connection, new: sqlite3.Connection) -> tuple[dict[str, str], list[str]]:
    mid_map: dict[str, str] = {}
    conflicts: list[str] = []

    def add(old_mid: str | None, new_mid: str | None, reason: str) -> None:
        if not old_mid or not new_mid:
            return
        if old_mid in mid_map:
            if mid_map[old_mid] != new_mid:
                conflicts.append(f"conflict ({reason}): {old_mid} -> {mid_map[old_mid]} vs {new_mid}")
            return
        mid_map[old_mid] = new_mid

    # 1. Own account MID
    old_own = old.execute("SELECT own_mid FROM account WHERE singleton=1").fetchone()
    new_own = new.execute("SELECT own_mid FROM account WHERE singleton=1").fetchone()
    if old_own and new_own:
        add(old_own["own_mid"], new_own["own_mid"], "account")

    # 2. Exact message.server_id overlap
    old_msgs = {
        r["server_id"]: (r["chat_id"], r["sender_id"])
        for r in old.execute("SELECT server_id, chat_id, sender_id FROM message WHERE server_id IS NOT NULL")
    }
    for r in new.execute("SELECT server_id, chat_id, sender_id FROM message WHERE server_id IS NOT NULL"):
        if r["server_id"] in old_msgs:
            oc, os_ = old_msgs[r["server_id"]]
            add(oc, r["chat_id"], "server_id.chat")
            add(os_, r["sender_id"], "server_id.sender")

    # 3. Unique (is_group, avatar) match on contact
    def unique_index(conn: sqlite3.Connection, sql: str) -> dict[tuple, str]:
        buckets: dict[tuple, list[str]] = {}
        for r in conn.execute(sql):
            key = tuple(r[1:])
            if any(v is None or v == "" for v in key):
                continue
            buckets.setdefault(key, []).append(r[0])
        return {k: v[0] for k, v in buckets.items() if len(v) == 1}

    old_avatar = unique_index(old, "SELECT mid, is_group, avatar FROM contact")
    new_avatar = unique_index(new, "SELECT mid, is_group, avatar FROM contact")
    for k, om in old_avatar.items():
        if k in new_avatar and om not in mid_map:
            add(om, new_avatar[k], "contact.avatar")

    # 4. Unique (is_group, original_name) match on contact
    old_name = unique_index(old, "SELECT mid, is_group, original_name FROM contact")
    new_name = unique_index(new, "SELECT mid, is_group, original_name FROM contact")
    for k, om in old_name.items():
        if k in new_name and om not in mid_map:
            add(om, new_name[k], "contact.name")

    # 5. Group chat matching by unique (title, avatar) or mapped member overlap
    old_group_ta = unique_index(old, "SELECT chat_id, title, avatar FROM chat WHERE is_group=1")
    new_group_ta = unique_index(new, "SELECT chat_id, title, avatar FROM chat WHERE is_group=1")
    for k, oc in old_group_ta.items():
        if k in new_group_ta and oc not in mid_map:
            add(oc, new_group_ta[k], "chat.title_avatar")

    new_members: dict[str, set[str]] = {}
    for r in new.execute("SELECT chat_id, mid FROM member"):
        new_members.setdefault(r["chat_id"], set()).add(r["mid"])
    old_members: dict[str, set[str]] = {}
    for r in old.execute("SELECT chat_id, mid FROM member"):
        old_members.setdefault(r["chat_id"], set()).add(r["mid"])

    for r in old.execute("SELECT chat_id FROM chat WHERE is_group=1"):
        oc = r["chat_id"]
        if oc in mid_map:
            continue
        mapped = {mid_map[m] for m in old_members.get(oc, set()) if m in mid_map}
        if len(mapped) < 2:
            continue
        scores = sorted(
            ((len(mapped & nm), nc) for nc, nm in new_members.items()),
            reverse=True,
        )
        if scores and scores[0][0] >= 2 and (len(scores) == 1 or scores[0][0] > scores[1][0]):
            add(oc, scores[0][1], "chat.member_overlap")

    return mid_map, conflicts


def rewrite_body(body_json: str, mid_map: dict[str, str]) -> str:
    try:
        body = json.loads(body_json)
    except json.JSONDecodeError:
        return body_json
    if not isinstance(body, dict):
        return body_json
    changed = False
    if "Contact" in body and isinstance(body["Contact"], dict):
        old_mid = body["Contact"].get("mid")
        if old_mid in mid_map:
            body["Contact"]["mid"] = mid_map[old_mid]
            changed = True
    if "System" in body and isinstance(body["System"], dict):
        params = body["System"].get("params")
        if isinstance(params, str) and params:
            # LINE LOC_ARGS uses U+001E (record) and U+001F (unit) separators.
            groups = []
            for grp in params.split("\x1e"):
                units = [mid_map.get(u, u) for u in grp.split("\x1f")]
                groups.append("\x1f".join(units))
            rewritten = "\x1e".join(groups)
            if rewritten != params:
                body["System"]["params"] = rewritten
                changed = True
    return json.dumps(body, ensure_ascii=False) if changed else body_json


def rewrite_reactions(reactions_json: str, mid_map: dict[str, str]) -> str:
    try:
        reactions = json.loads(reactions_json)
    except json.JSONDecodeError:
        return reactions_json
    if not isinstance(reactions, list):
        return reactions_json
    changed = False
    for r in reactions:
        if isinstance(r, dict) and r.get("actor") in mid_map:
            r["actor"] = mid_map[r["actor"]]
            changed = True
    return json.dumps(reactions, ensure_ascii=False) if changed else reactions_json


def rewrite_reply(reply_json: str, mid_map: dict[str, str]) -> str:
    try:
        reply = json.loads(reply_json)
    except json.JSONDecodeError:
        return reply_json
    if isinstance(reply, dict) and reply.get("sender_id") in mid_map:
        reply["sender_id"] = mid_map[reply["sender_id"]]
        return json.dumps(reply, ensure_ascii=False)
    return reply_json


def migrate(old_path: pathlib.Path, new_path: pathlib.Path, dry_run: bool = False, copy_prefs: bool = True) -> dict:
    old = open_readonly(old_path)
    new = sqlite3.connect(str(new_path))
    new.row_factory = sqlite3.Row
    try:
        mid_map, conflicts = build_mid_map(old, new)
        existing_server_ids = {
            r["server_id"]
            for r in new.execute("SELECT server_id FROM message WHERE server_id IS NOT NULL")
        }
        new_chats = {r["chat_id"] for r in new.execute("SELECT chat_id FROM chat")}

        unmapped_chats = []
        for r in old.execute(
            "SELECT c.chat_id, c.title, COUNT(m.key) AS msg_count "
            "FROM chat c LEFT JOIN message m ON m.chat_id=c.chat_id "
            "GROUP BY c.chat_id"
        ):
            if r["chat_id"] not in mid_map:
                unmapped_chats.append({"chat_id": r["chat_id"], "title": r["title"], "messages": r["msg_count"]})

        stats = {
            "mapped_mids": len(mid_map),
            "conflicts": conflicts,
            "imported_messages": 0,
            "skipped_messages": 0,
            "imported_segments": 0,
            "imported_withdrawals": 0,
            "imported_drafts": 0,
            "copied_prefs": False,
            "unmapped_chats": unmapped_chats,
        }

        if not dry_run:
            new.execute("BEGIN")

        for c in old.execute("SELECT chat_id, history_before, cleared_unread, cleared_through FROM chat"):
            nc = mid_map.get(c["chat_id"])
            if nc and nc in new_chats and c["history_before"] is not None:
                if not dry_run:
                    new.execute(
                        "UPDATE chat SET history_before=COALESCE(history_before, ?), "
                        "cleared_unread=CASE WHEN history_before IS NULL THEN ? ELSE cleared_unread END, "
                        "cleared_through=CASE WHEN history_before IS NULL THEN ? ELSE cleared_through END "
                        "WHERE chat_id=?",
                        (c["history_before"], c["cleared_unread"], c["cleared_through"], nc),
                    )

        for m in old.execute("SELECT * FROM message"):
            nc = mid_map.get(m["chat_id"])
            if not nc or nc not in new_chats:
                continue
            sid = m["server_id"]
            if sid is not None and sid in existing_server_ids:
                stats["skipped_messages"] += 1
                continue
            nsender = mid_map.get(m["sender_id"], m["sender_id"])
            nbody = rewrite_body(m["body_json"], mid_map)
            nreact = rewrite_reactions(m["reactions_json"], mid_map)
            nreply = rewrite_reply(m["reply_json"], mid_map)
            stats["imported_messages"] += 1
            if not dry_run:
                new.execute(
                    "INSERT OR IGNORE INTO message("
                    "chat_id, server_id, local_id, request_seq, sort_ts, sort_id, "
                    "sender_id, outgoing, body_json, reactions_json, reactions_rev, "
                    "body_rev, delivery, created_at_local, mentioned, skip_badge, reply_json"
                    ") VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    (
                        nc, sid, m["local_id"], m["request_seq"], m["sort_ts"], m["sort_id"],
                        nsender, m["outgoing"], nbody, nreact, m["reactions_rev"],
                        m["body_rev"], m["delivery"], m["created_at_local"],
                        m["mentioned"], m["skip_badge"], nreply,
                    ),
                )

        existing_segments = {
            (r["chat_id"], r["lo_ts"], r["lo_id"], r["hi_ts"], r["hi_id"])
            for r in new.execute("SELECT chat_id, lo_ts, lo_id, hi_ts, hi_id FROM segment")
        }
        for s in old.execute("SELECT * FROM segment"):
            nc = mid_map.get(s["chat_id"])
            if not nc or nc not in new_chats:
                continue
            key = (nc, s["lo_ts"], s["lo_id"], s["hi_ts"], s["hi_id"])
            if key in existing_segments:
                continue
            stats["imported_segments"] += 1
            if not dry_run:
                new.execute(
                    "INSERT INTO segment(chat_id, lo_ts, lo_id, hi_ts, hi_id, reaches_start) VALUES(?,?,?,?,?,?)",
                    (nc, s["lo_ts"], s["lo_id"], s["hi_ts"], s["hi_id"], s["reaches_start"]),
                )

        for w in old.execute("SELECT server_id FROM withdrawal"):
            exists = new.execute("SELECT 1 FROM withdrawal WHERE server_id=?", (w["server_id"],)).fetchone()
            if not exists:
                stats["imported_withdrawals"] += 1
                if not dry_run:
                    new.execute("INSERT OR IGNORE INTO withdrawal(server_id) VALUES(?)", (w["server_id"],))

        for d in old.execute("SELECT * FROM draft"):
            nc = mid_map.get(d["chat_id"])
            if not nc or nc not in new_chats:
                continue
            exists = new.execute("SELECT 1 FROM draft WHERE chat_id=?", (nc,)).fetchone()
            if not exists:
                stats["imported_drafts"] += 1
                if not dry_run:
                    new.execute(
                        "INSERT OR IGNORE INTO draft(chat_id, text, cursor, updated, anchor, reply_json) VALUES(?,?,?,?,?,?)",
                        (nc, d["text"], d["cursor"], d["updated"], d["anchor"], rewrite_reply(d["reply_json"], mid_map)),
                    )

        if copy_prefs:
            old_p = old.execute("SELECT value FROM preferences WHERE singleton=1").fetchone()
            new_p = new.execute("SELECT value FROM preferences WHERE singleton=1").fetchone()
            if old_p and new_p and new_p["value"] == "{}" and old_p["value"] != "{}":
                try:
                    prefs = json.loads(old_p["value"])
                except json.JSONDecodeError:
                    prefs = None
                if isinstance(prefs, dict):
                    old_last = prefs.get("last_chat")
                    if isinstance(old_last, str):
                        mapped = mid_map.get(old_last)
                        if mapped and mapped in new_chats:
                            prefs["last_chat"] = mapped
                        else:
                            prefs.pop("last_chat", None)
                    encoded = json.dumps(prefs, ensure_ascii=False)
                else:
                    encoded = old_p["value"]
                stats["copied_prefs"] = True
                if not dry_run:
                    new.execute("UPDATE preferences SET value=? WHERE singleton=1", (encoded,))

        if not dry_run:
            new.commit()
        return stats
    except Exception:
        if not dry_run:
            new.rollback()
        raise
    finally:
        old.close()
        new.close()


def main() -> int:
    parser = argparse.ArgumentParser(description="Port Chrome-era sen SQLite history to native PC MIDs.")
    parser.add_argument("--old", required=True, type=pathlib.Path, help="Path to old Chrome store.sqlite3 (read-only)")
    parser.add_argument("--new", required=True, type=pathlib.Path, help="Path to new native PC store.sqlite3")
    parser.add_argument("--dry-run", action="store_true", help="Compute stats without modifying --new")
    parser.add_argument("--no-prefs", action="store_true", help="Do not copy preferences when --new is empty")
    args = parser.parse_args()

    stats = migrate(args.old, args.new, dry_run=args.dry_run, copy_prefs=not args.no_prefs)
    print(json.dumps(stats, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
