# Colour emoji patches

Vendored `parley` crate, patched so colour emoji render. `i-slint-renderer-software`
1.19.1 supports colour emoji (COLRv0 and colour bitmaps) upstream, so only
`parley` remains vendored. Local changes against pristine crates.io `parley`
0.12.0:

- `parley` 0.12.0 (`src/shape/mod.rs`): try the Emoji family first for
  emoji-presentation clusters (`once(emoji_family).chain(fonts)` instead of
  `fonts.chain(once(emoji_family))`). Presentation selection (including FE0E)
  is already handled upstream by `parley_emoji::EmojiDFA`.

From the repository root, run:

```sh
cargo test --offline --manifest-path third_party/parley-emoji-tests/Cargo.toml --target-dir target
```

The Parley wrapper runs `parley-0.12.0/tests/emoji.rs` against the patched crate.
The published crate lacks the `parley_dev` dependency needed by its upstream unit
tests. The integration test loads checked-in Noto Color Emoji and DejaVu Sans
subsets without system fonts or environment variables. Regenerate them with fontTools:

```sh
python3 third_party/parley-0.12.0/tests/fonts/subset.py \
  /path/to/DejaVuSans.ttf
```

The script verifies the local emoji input against `tools/fetch_emoji_font.py` and
pins DejaVu Sans 2.37 by SHA256. It downloads nothing. The text fixture contains
only DejaVu Sans glyphs; its licence and the emoji OFL accompany the subsets.
Skin-tone and tag-flag cases are omitted because the text font lacks their bases.
Rebase this patch when upgrading Slint / Parley.
