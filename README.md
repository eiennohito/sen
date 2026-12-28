# 閃 (sen)

![閃 icon](app/assets/icon.svg)

An unofficial, fast desktop client for the [LINE](https://line.me) (not 線)
messenger on Linux, written in Rust with [Slint](https://slint.dev).

<p>
<a href="docs/screenshots/chat.webp"><img src="docs/screenshots/chat.webp" width="41%" alt="A conversation in Japanese and English"></a>
<a href="docs/screenshots/narrow.webp"><img src="docs/screenshots/narrow.webp" width="15%" alt="The same conversation in a narrow window"></a>
<a href="docs/screenshots/group-dark.webp"><img src="docs/screenshots/group-dark.webp" width="41%" alt="A group chat in the dark theme"></a>
</p>

## tl;dr

閃 is a standalone native LINE client for Linux desktops. It speaks LINE's
PC LEGY Thrift Compact protocol (`DESKTOPMAC`) with pure-Rust end-to-end
encryption — no browser, Chrome extension, or WebAssembly module required.
Sign in by scanning a QR code with LINE on your phone.

```sh
# Needs: a recent stable Rust, a C compiler, pkg-config, fontconfig headers,
# and a Secret Service keyring (GNOME Keyring, KWallet, …).
git clone https://github.com/eiennohito/sen.git && cd sen
cargo build --release -p sen-desktop
python3 tools/install-desktop.py   # binary, icon, launcher, D-Bus service for your user
sen                                 # or just run: cargo run --release -p sen-desktop
```

Builds are local only for now: no CI, no packages.

**Signing in to 閃 uses LINE's PC desktop device slot, so it signs out LINE
on another PC** (Windows or macOS). 閃 is not affiliated with or endorsed by LY
Corporation, and using an unofficial client may be against LINE's terms of
service. Use it at your own risk.

## This project is vibe coded

The whole project is vibe coded: AI agents wrote the code, tests and docs. I
directed them, tested the app and fixed what was broken, but I mostly did not
read the source, apart from the worst problems. Expect it to look like that in
places. Bug reports with steps to reproduce are welcome.

| | |
|---|---|
| [![Reactions and who reacted, with Remove your reaction](docs/screenshots/reactions.webp)](docs/screenshots/reactions.webp) | [![Friends and a profile](docs/screenshots/friends.webp)](docs/screenshots/friends.webp) |
| [![Sign in with a QR code](docs/screenshots/sign-in.webp)](docs/screenshots/sign-in.webp) | [![Settings](docs/screenshots/settings.webp)](docs/screenshots/settings.webp) |

## What works

- Chats, groups and friends, with search across kana and romaji.
- **More → Clear chat history** in a chat clears messages from this computer.
  Sen remembers the cutoff for that chat so syncing won't restore removed messages.
  Drafts, unsent messages, downloaded files and history on LINE stay intact.
- Text, replies, mentions, LINE emoji, stickers, photos, files, Flex (rich)
  messages, and official-account RICH (imagemap) messages. Rich text is
  selectable.
- Built-in mipmap photo viewer with zoom, pan, and DPI-aware resampling; videos
  play in your default player (downloaded first; 閃 has no player of its own).
- Sending text, stickers, photos and files, including paste and drag and drop.
- Reactions (set, remove, see who reacted), rendered with colour emoji for
  predefined reactions and fetched artwork for paid reactions; read receipts
  and unread counts.
- Editing your own display name and status message.
- Desktop notifications, tray icon, background mode and autostart.
- Logging out, optionally deleting that account's local data.
- Automatic, non-destructive migration of local chat history from Chrome-era
  Sen stores when signing in (plus `tools/port_chrome_history.py` for offline
  CLI migration).
- History is kept locally, so cached chats open instantly and offline.
- Follows the system light or dark theme; full keyboard navigation and screen
  reader labels.

Not supported (yet): calls, blocking and reporting, group invitations and
member management. Unsupported message types show as "This message type isn't
supported yet".

## How it works

閃 implements LINE's native PC LEGY Thrift Compact protocol (`DESKTOPMAC`) in
Rust and sends requests directly over HTTPS to `legy.line-apps.com` (`/S4`,
`/SYNC4` long-polling, `/RE4`, `/TSHOP4`, `/RS4`, `/EXT/auth/tokenrefresh/v1`,
`/acct/lgn/sq/v1`, and `/acct/lp/lgn/sq/v1`). End-to-end encryption (Letter
Sealing V1 and V2, X25519 key exchange, keychain and group-key unwrapping) and
media encryption (AES-256-CTR, HKDF-SHA256, HMAC-SHA256) are all implemented in
Rust with no external runtime.

The UI is Slint with the software renderer on winit (Wayland and X11). HTTP is
hyper with rustls and WebPKI roots. SQLite holds the local history. See
[docs/core-model.md](docs/core-model.md) for the architecture.

## Data and privacy

- **Session credentials**: `$XDG_DATA_HOME/sen/auth/session.json` (default
  `~/.local/share/sen/`), sealed with a key kept in your desktop keyring
  (`application=sen`). Deleting that keyring item signs you out.
- **History, drafts, preferences and the outbox**: one unencrypted SQLite
  database per account at `$XDG_DATA_HOME/sen/<mid>/store.sqlite3`, with no age
  or size limit.
- **Image cache**: `$XDG_CACHE_HOME/sen/<mid>/` (default `~/.cache/sen/`),
  private files, 128 MiB LRU. It is safe to delete.
- **Emoji font**: colour emoji use Noto Color Emoji (OFL-1.1). If your system
  doesn't have a usable copy, 閃 downloads it once from jsDelivr into
  `$XDG_DATA_HOME/sen/fonts/` and checks for updates at most every 30 days.
  Without it, emoji fall back to system fonts.

閃 talks only to LINE's servers and, for the font, to jsDelivr.

## Install details

`tools/install-desktop.py` installs a release build to XDG locations for the
current user: the `sen` binary, the
icon, a `.desktop` launcher and a D-Bus activation service. `--destdir DIR`
stages `bin/` and `share/` instead, without refreshing desktop caches. The
Wayland app id and X11 class are `org.senclient.Sen`.

## Development

Agents and contributors follow [docs/deslop.md](docs/deslop.md) and
[docs/dependencies.md](docs/dependencies.md).
[docs/ux-model.md](docs/ux-model.md) defines behaviour,
[docs/visual-design.md](docs/visual-design.md) the look, and
[docs/protocol-traces.md](docs/protocol-traces.md) historical protocol notes.

Synthetic demo (no account, no network):

```sh
cargo run --release -p sen-desktop --features demo -- --demo
```

F12 opens demo scenarios and `--demo-dark` selects the dark palette.
`--snapshot FILE` renders headless, for example
`--demo --snapshot-scene photos --snapshot shot.ppm --snapshot-size 360x520`;
`--demo-scale 2` renders at HiDPI (`--scale 2` for the UI checker).

Checks:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p sen-desktop --all-targets --features ui-debug -- -D warnings
cargo test --workspace
```

Desktop service tests are ignored by default. Run them on a private bus with desktop service activation disabled:

```sh
dbus-run-session --config-file tools/test-session.conf -- env SEN_TEST_BUS=1 cargo test -p sen-desktop -- --ignored
```

The UI checker drives a headless `ui-debug` build:

```sh
cargo build --profile fast -p sen-desktop --features ui-debug
python3 tools/check-ui-mcp.py --all --binary target/fast/sen
python3 tools/check-ui-mcp.py --group rich --screenshots target/shots --binary target/fast/sen
```

It prints a seed (`--seed N` reproduces the order) and per-group results.
`python3 tools/run_ui_debug.py --binary target/fast/sen --port 9447 -- --demo`
starts a headless instance for manual inspection.

For emoji in development builds, `python3 tools/fetch_emoji_font.py` (needs
python3-fonttools) fetches the font into the gitignored `fonts/`, and
`SEN_EMOJI_FONT="$PWD/fonts/NotoColorEmoji.ttf"` uses it without downloading.
The checker and launcher set this automatically.

A standalone live probe (`examples/legy-probe.rs`) exercises QR sign-in,
profile fetch, revision lookup and token refresh against LINE using a temporary
directory (note: signing in uses the PC desktop slot):

```sh
cargo run --release --features harness --example legy-probe
```

## Licence

閃 is licensed under the [GNU GPL v3](LICENSE) (`GPL-3.0-only`). The vendored and
patched `parley` crate keeps its own licence (Apache-2.0 or MIT) under
[third_party/](third_party/README.md). Noto Color Emoji is OFL-1.1.

LINE is a trademark of LY Corporation. 閃 is not affiliated with or endorsed by
LY Corporation.
