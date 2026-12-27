import json
import pathlib
import sqlite3
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import port_chrome_history as migrator

SCHEMA_PATH = pathlib.Path(__file__).resolve().parent.parent / "src" / "store" / "schema.sql"


def make_db(path: pathlib.Path, own_mid: str) -> sqlite3.Connection:
    conn = sqlite3.connect(str(path))
    conn.executescript(SCHEMA_PATH.read_text(encoding="utf-8"))
    conn.execute("UPDATE account SET own_mid=? WHERE singleton=1", (own_mid,))
    conn.commit()
    return conn


class PortChromeHistoryTests(unittest.TestCase):
    def test_migrates_history_reactions_replies_system_events_drafts_and_is_idempotent(self):
        with tempfile.TemporaryDirectory() as tmp:
            old_path = pathlib.Path(tmp) / "old.sqlite3"
            new_path = pathlib.Path(tmp) / "new.sqlite3"

            old_self = "U" + "a" * 43
            old_alice = "U" + "b" * 43
            old_group = "C" + "c" * 43
            new_self = "u" + "0" * 32
            new_alice = "u" + "1" * 32
            new_group = "c" + "2" * 32

            old = make_db(old_path, old_self)
            old.execute(
                "INSERT INTO contact(mid,name,status,is_group,avatar,original_name,account_type) VALUES(?,?,?,?,?,?,?)",
                (old_alice, "Alice", "", 0, "/avatar-alice", "Alice", 0),
            )
            old.execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar,history_before) VALUES(?,?,?,?,?)",
                (old_alice, 0, "Alice", "/avatar-alice", 500),
            )
            old.execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar) VALUES(?,?,?,?)",
                (old_group, 1, "Weekend", "/avatar-group"),
            )
            # Overlap message
            old.execute(
                "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json) "
                "VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                (old_alice, "200", 2000, "200", old_alice, 0, '{"Text":{"text":"latest"}}', "[]", 0, "Sent", 2000, "null"),
            )
            # Historical message with reaction + reply
            old.execute(
                "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json) "
                "VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                (
                    old_alice,
                    "100",
                    1000,
                    "100",
                    old_alice,
                    0,
                    '{"Text":{"text":"older"}}',
                    json.dumps([{"actor": old_self, "kind": {"Predefined": 2}}]),
                    1,
                    "Sent",
                    1000,
                    json.dumps({"message_id": "99", "sender_id": old_alice}),
                ),
            )
            # Group system message referencing old_alice
            old.execute(
                "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json) "
                "VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                (
                    old_group,
                    "150",
                    1500,
                    "150",
                    old_alice,
                    0,
                    json.dumps({"System": {"kind": "C_PN", "params": f"{old_alice}\x1eWeekend"}}),
                    "[]",
                    0,
                    "Sent",
                    1500,
                    "null",
                ),
            )
            old.execute("INSERT INTO segment VALUES(?,?,?,?,?,?)", (old_alice, 1000, "100", 2000, "200", 1))
            old.execute("INSERT INTO withdrawal VALUES(?)", ("88",))
            old.execute("INSERT INTO draft VALUES(?,?,?,?,?,?)", (old_alice, "wip", 3, 999, 0, "null"))
            old.execute(
                "UPDATE preferences SET value=? WHERE singleton=1",
                (json.dumps({"text_size": 16, "last_chat": old_alice}),),
            )
            old.commit()
            old.close()

            new = make_db(new_path, new_self)
            new.execute(
                "INSERT INTO contact(mid,name,status,is_group,avatar,original_name,account_type) VALUES(?,?,?,?,?,?,?)",
                (new_alice, "Alice", "", 0, "/avatar-alice", "Alice", 0),
            )
            new.execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar) VALUES(?,?,?,?)",
                (new_alice, 0, "Alice", "/avatar-alice"),
            )
            new.execute(
                "INSERT INTO chat(chat_id,is_group,title,avatar) VALUES(?,?,?,?)",
                (new_group, 1, "Weekend", "/avatar-group"),
            )
            new.execute(
                "INSERT INTO message(chat_id,server_id,sort_ts,sort_id,sender_id,outgoing,body_json,reactions_json,reactions_rev,delivery,created_at_local,reply_json) "
                "VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                (new_alice, "200", 2000, "200", new_alice, 0, '{"Text":{"text":"latest"}}', "[]", 0, "Sent", 2000, "null"),
            )
            new.commit()
            new.close()

            # Dry run must not alter new.sqlite3
            dry = migrator.migrate(old_path, new_path, dry_run=True)
            self.assertEqual(dry["imported_messages"], 2)
            self.assertEqual(dry["skipped_messages"], 1)
            self.assertEqual(dry["conflicts"], [])
            check = sqlite3.connect(str(new_path))
            self.assertEqual(check.execute("SELECT COUNT(*) FROM message").fetchone()[0], 1)
            check.close()

            # Real run
            real = migrator.migrate(old_path, new_path, dry_run=False)
            self.assertEqual(real["imported_messages"], 2)
            self.assertEqual(real["imported_segments"], 1)
            self.assertEqual(real["imported_withdrawals"], 1)
            self.assertEqual(real["imported_drafts"], 1)
            self.assertTrue(real["copied_prefs"])

            check = sqlite3.connect(str(new_path))
            check.row_factory = sqlite3.Row
            m100 = check.execute("SELECT * FROM message WHERE server_id='100'").fetchone()
            self.assertEqual(m100["chat_id"], new_alice)
            self.assertEqual(m100["sender_id"], new_alice)
            self.assertEqual(json.loads(m100["reactions_json"])[0]["actor"], new_self)
            self.assertEqual(json.loads(m100["reply_json"])["sender_id"], new_alice)

            m150 = check.execute("SELECT * FROM message WHERE server_id='150'").fetchone()
            self.assertEqual(m150["chat_id"], new_group)
            self.assertEqual(json.loads(m150["body_json"])["System"]["params"], f"{new_alice}\x1eWeekend")

            self.assertEqual(check.execute("SELECT history_before FROM chat WHERE chat_id=?", (new_alice,)).fetchone()[0], 500)
            self.assertEqual(check.execute("SELECT text FROM draft WHERE chat_id=?", (new_alice,)).fetchone()[0], "wip")
            prefs = json.loads(check.execute("SELECT value FROM preferences WHERE singleton=1").fetchone()[0])
            self.assertEqual(prefs["text_size"], 16)
            self.assertEqual(prefs["last_chat"], new_alice)
            check.close()

            # Second run is idempotent
            again = migrator.migrate(old_path, new_path, dry_run=False)
            self.assertEqual(again["imported_messages"], 0)
            self.assertEqual(again["imported_segments"], 0)
            self.assertEqual(again["imported_withdrawals"], 0)
            self.assertEqual(again["imported_drafts"], 0)
            self.assertFalse(again["copied_prefs"])


if __name__ == "__main__":
    unittest.main()
