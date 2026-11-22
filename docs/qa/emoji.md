# Emoji picker and `:shortcode:` completion

Status: implemented in `booplet-core::emoji` + the Rune composer (originally the
GTK composer, 2026-11-15). The data/ranking/trigger half is toolkit-agnostic and
is reused as-is; the sections below about the old picker are historical.

## Why the old (GTK) picker was empty — history

The composer nested `GtkEmojiChooser` inside a second `GtkPopover` as a plain
child widget:

```rust
let chooser = gtk::EmojiChooser::new();
let popover = gtk::Popover::new();
popover.set_child(Some(&chooser));   // chooser is itself a GtkPopover
popover.set_parent(&emoji_button);
```

`GtkEmojiChooser` is a `GtkPopover` subclass. GTK does not allocate a popover
used as an ordinary child of another popover, so the outer bubble opened with no
content. Popping the chooser up directly works (verified in the headless
harness), and the locale data is present:

- `/org/gtk/libgtk/emoji/en.data` is embedded in `libgtk-4.so`
- localized `*.gresource` files are under `$gtk/share/gtk-4.0/emoji/`
- `GtkEmojiChooser` falls back to `en`, so locale lookup was not the cause

The empty picker was therefore a widget-hierarchy bug, not missing data, CSS,
or the `nix develop` environment.

## What replaced it

One dataset feeds both surfaces:

- `crates/core/src/emoji.rs` (no toolkit imports)
  - `emojis` crate (Unicode 18, gemoji/Slack shortcodes): `:+1:`,
    `:thumbsup:`, `:joy:`, `:heart:`, `:fire:`, `:pray:`, `:100:`, aliases
  - `active_query()`: `:` + 2+ chars before the caret; rejects URLs, times
    (`12:30`), ports, `a:b` and similar because the colon must follow
    whitespace or opening punctuation
  - `complete_token()`: a fully typed `:name:` converts when the closing colon
    is typed (not on cursor movement)
  - `search()`: exact shortcode, shortcode prefix, name-word prefix, shortcode
    substring, name substring; recents only break ties
  - `display_shortcode()`: shows the alias the user is typing (`:thu` →
    `:thumbsup:`, not gemoji's primary `:+1:`)
  - `apply_completion()`: replace the token, add a trailing space when needed
  - `Store`: recents (persisted to `emoji-recents.json` in the data dir, now
    `$XDG_DATA_HOME/booplet/`,
    max 32, default-tone entries) and the selected skin tone
  - 16 unit tests: aliases, ranking/recents tie-break, URL/time triggers,
    offsets, byte-safe cursor positions, tone application
- `crates/ui-rune/src/emoji.rs` (picker/completion state, no Rune types) and
  `crates/ui-rune/src/view/composer.rs` (the picker panel and completion popup);
  tests in `crates/ui-rune/tests/composer_emoji.rs`. Originally `crates/app/src/ui/emoji.rs`.
  - picker: inline searchable grid above the composer, 8–10 columns depending
    on width, category rail (9 groups), recents + popular, colour emoji,
    skin-tone menu, Up/Down/Enter/Tab/click, Escape
  - completion popup: glyph + `:name:` rows, prefix hits first, Up/Down (or
    Tab) cycles, Enter/Tab inserts, Esc dismisses, click inserts
  - Enter is intercepted while the popup is open, so it never sends
- Pick a tone in the picker and both the picker and completion insert that
  tone; picks in either place update the shared recents list.

(History: the GTK picker became an inline panel rather than a popover because a
370 px-tall popover covered the composer at 400 px. The Rune picker is attached
to the composer too.)

## Screenshots

Rune goldens: `docs/qa/rune/scene-emoji*.png` (e.g. `scene-emoji-picker.png`,
`scene-emoji-picker-400.png`, `scene-emoji-shortcode.png`, `scene-emoji-tone.png`) and
`docs/qa/rune/emoji-motion-strip.png`. The GTK screenshots (`docs/screenshots/`) were deleted.

## Tests

```console
nix develop -c cargo test -p booplet-core emoji
nix develop -c cargo test -p booplet-rune emoji
nix develop -c cargo test -p booplet-rune --test composer_emoji
```
