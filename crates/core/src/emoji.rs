//! UI-agnostic emoji data for a picker and `:shortcode:` completion.
//!
//! One dataset (`emojis` crate: Unicode 18 / gemoji shortcodes, so `:+1:`,
//! `:thumbsup:`, `:joy:`, `:heart:`, `:fire:`, `:pray:` and `:100:` all work)
//! and one recents/skin-tone store feed every frontend. Nothing here touches a
//! GUI toolkit, so the trigger and ranking rules are unit-testable without a
//! display.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

pub use emojis::{Emoji, Group, SkinTone};

/// A shortcode needs at least two characters before the popup opens (`:t`
/// would be noise; `:th` is already useful).
pub const MIN_QUERY_CHARS: usize = 2;

/// Most results the completion popup and the picker's search grid render.
pub const MAX_RESULTS: usize = 64;

/// An open `:query` directly before the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trigger<'a> {
    /// Byte offset of the leading `:` in the composer text.
    pub start: usize,
    pub query: &'a str,
}

/// True when `c` may precede the opening `:` of a shortcode. This is what
/// keeps `12:30` and `https://…` from opening the popup: in both cases the
/// colon follows a letter/digit, not whitespace or opening punctuation.
fn boundary_ok(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => c.is_whitespace() || "([{<\"'`,;!?>".contains(c),
    }
}

fn shortcode_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '+' || c == '-'
}

/// The run of shortcode characters that ends at `cursor`, if it is preceded by
/// a `:` with a valid boundary before it.
fn token_at(text: &str, cursor: usize) -> Option<(usize, &str)> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    let mut run_start = cursor;
    for (i, c) in before.char_indices().rev() {
        if shortcode_char(c) {
            run_start = i;
        } else {
            break;
        }
    }
    if run_start == cursor {
        return None;
    }
    let colon = before[..run_start].char_indices().next_back()?;
    if colon.1 != ':' || !boundary_ok(before[..colon.0].chars().next_back()) {
        return None;
    }
    Some((colon.0, &text[run_start..cursor]))
}

/// The active completion query before `cursor`, or `None` when the popup
/// should stay closed. Handles the URL/time exclusions.
pub fn active_query(text: &str, cursor: usize) -> Option<Trigger<'_>> {
    let (start, query) = token_at(text, cursor)?;
    if query.chars().count() < MIN_QUERY_CHARS {
        return None;
    }
    Some(Trigger { start, query })
}

/// A fully typed `:name:` immediately before `cursor` (the user just typed the
/// closing colon), returning the byte range and name for auto-conversion.
pub fn complete_token(text: &str, cursor: usize) -> Option<(usize, usize, &str)> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    if !before.ends_with(':') {
        return None;
    }
    let close = cursor - 1;
    let open = before[..close].rfind(':')?;
    if !boundary_ok(before[..open].chars().next_back()) {
        return None;
    }
    let name = &text[open + 1..close];
    if name.is_empty() || name.chars().count() < MIN_QUERY_CHARS {
        return None;
    }
    if !name.chars().all(shortcode_char) {
        return None;
    }
    lookup(name)?;
    Some((open, cursor, name))
}

/// Look a shortcode (or gemoji alias) up exactly.
pub fn lookup(shortcode: &str) -> Option<&'static Emoji> {
    emojis::get_by_shortcode(shortcode)
}

/// The shortcode to show in the completion list: the one that actually matches
/// what the user typed (`:thu` → `thumbsup`, not gemoji's primary `+1`).
pub fn display_shortcode(emoji: &'static Emoji, query: &str) -> &'static str {
    let q = query
        .trim_start_matches(':')
        .trim_end_matches(':')
        .to_ascii_lowercase();
    emoji
        .shortcodes()
        .find(|s| s.to_ascii_lowercase().starts_with(&q))
        .or_else(|| emoji.shortcode())
        .unwrap_or_else(|| emoji.name())
}

/// Replace the byte range `start..end` with `emoji`, adding a trailing space
/// when the next character is not already whitespace. Returns the new text and
/// the cursor offset (after the emoji and optional space).
pub fn apply_completion(text: &str, start: usize, end: usize, emoji: &str) -> (String, usize) {
    let start = start.min(text.len());
    let end = end.max(start).min(text.len());
    let next = text[end..].chars().next();
    let space = match next {
        Some(c) => !c.is_whitespace(),
        None => true,
    };
    let mut out = String::with_capacity(text.len() + emoji.len() + 1);
    out.push_str(&text[..start]);
    out.push_str(emoji);
    if space {
        out.push(' ');
    }
    out.push_str(&text[end..]);
    (out, start + emoji.len() + usize::from(space))
}

// ---------------------------------------------------------------------------
// Ranking
// ---------------------------------------------------------------------------

/// Ordering tiers, best first. Prefix shortcodes beat name prefixes, which beat
/// substring hits; recents break ties inside a tier and are also what the
/// picker shows before anything is typed.
const TIER_EXACT: u8 = 0;
const TIER_SHORTCODE_PREFIX: u8 = 1;
const TIER_NAME_WORD_PREFIX: u8 = 2;
const TIER_SHORTCODE_SUBSTRING: u8 = 3;
const TIER_NAME_SUBSTRING: u8 = 4;

fn tier(emoji: &Emoji, q: &str) -> Option<u8> {
    let mut best = None;
    for code in emoji.shortcodes() {
        let code = code.to_ascii_lowercase();
        if code == q {
            return Some(TIER_EXACT);
        }
        if code.starts_with(q) {
            best = Some(best.map_or(TIER_SHORTCODE_PREFIX, |b: u8| b.min(TIER_SHORTCODE_PREFIX)));
        } else if code.contains(q) {
            best = Some(best.map_or(TIER_SHORTCODE_SUBSTRING, |b: u8| {
                b.min(TIER_SHORTCODE_SUBSTRING)
            }));
        }
    }
    let name = emoji.name().to_ascii_lowercase();
    if name.starts_with(q) || name.split([' ', '-', '_']).any(|w| w.starts_with(q)) {
        best = Some(best.map_or(TIER_NAME_WORD_PREFIX, |b: u8| b.min(TIER_NAME_WORD_PREFIX)));
    } else if name.contains(q) {
        best = Some(best.map_or(TIER_NAME_SUBSTRING, |b: u8| b.min(TIER_NAME_SUBSTRING)));
    }
    best
}

/// Rank shortcode completions. `recents` is most-recent-first and only breaks
/// ties (and supplies the fallback list for an empty query via [`Store`]).
///
/// Matching is case-insensitive. Prefix matches are ranked before substring
/// matches; recents then reorder equal-tier hits.
pub fn search(query: &str, recents: &[&'static Emoji], limit: usize) -> Vec<&'static Emoji> {
    let q = query
        .trim()
        .trim_start_matches(':')
        .trim_end_matches(':')
        .to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }

    let mut hits: Vec<(u8, usize, usize, &'static Emoji)> = Vec::new();
    for (order, emoji) in emojis::iter().enumerate() {
        let Some(t) = tier(emoji, &q) else {
            continue;
        };
        let recent = recents
            .iter()
            .position(|r| r.as_str() == emoji.as_str())
            .unwrap_or(usize::MAX);
        hits.push((t, recent, order, emoji));
    }
    // Tier first, then recency (recent < never), then CLDR order so the common
    // emoji of a tier (👍 before 👎) wins.
    hits.sort_by_key(|(t, recent, order, _)| (*t, *recent, *order));

    let mut out: Vec<&'static Emoji> = Vec::with_capacity(limit.min(hits.len()));
    for (_, _, _, emoji) in hits {
        if out.iter().any(|e| e.as_str() == emoji.as_str()) {
            continue;
        }
        out.push(emoji);
        if out.len() >= limit {
            break;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Shared store (recents + skin tone)
// ---------------------------------------------------------------------------

const RECENTS_FILE: &str = "emoji-recents.json";
const MAX_RECENTS: usize = 32;

/// Recents and the active skin tone, shared by the picker and the completion
/// popup. Recents are persisted in the app data dir (`emoji-recents.json`);
/// failures are silent — a lost recents list must never break composing.
pub struct Store {
    recents: RefCell<Vec<&'static Emoji>>,
    tone: Cell<SkinTone>,
}

impl Store {
    pub fn load() -> Self {
        let recents = load_recents();
        Store {
            recents: RefCell::new(recents),
            tone: Cell::new(SkinTone::Default),
        }
    }

    pub fn recents(&self) -> Vec<&'static Emoji> {
        self.recents.borrow().clone()
    }

    /// Record a pick. Always stores the default-tone variant so a later tone
    /// change applies to the whole list.
    pub fn push_recent(&self, emoji: &'static Emoji) {
        let base = emoji
            .skin_tones()
            .and_then(|mut it| it.next())
            .unwrap_or(emoji);
        {
            let mut recents = self.recents.borrow_mut();
            recents.retain(|e| e.as_str() != base.as_str());
            recents.insert(0, base);
            recents.truncate(MAX_RECENTS);
        }
        save_recents(&self.recents.borrow());
    }

    pub fn tone(&self) -> SkinTone {
        self.tone.get()
    }

    pub fn set_tone(&self, tone: SkinTone) {
        self.tone.set(tone);
    }

    /// The same emoji adjusted to the selected tone when it supports one.
    pub fn toned(&self, emoji: &'static Emoji) -> &'static Emoji {
        if self.tone.get() == SkinTone::Default {
            return emoji;
        }
        emoji.with_skin_tone(self.tone.get()).unwrap_or(emoji)
    }
}

/// Recents, then a short popular list, deduplicated: what the picker shows
/// before the user types.
pub fn recents_and_popular(store: &Store) -> Vec<&'static Emoji> {
    let mut out = store.recents();
    for emoji in popular() {
        if !out.iter().any(|e| e.as_str() == emoji.as_str()) {
            out.push(emoji);
        }
    }
    out
}

/// A small, opinionated "no recents yet" grid.
pub fn popular() -> Vec<&'static Emoji> {
    [
        "thumbsup",
        "heart",
        "joy",
        "fire",
        "pray",
        "tada",
        "100",
        "heart_eyes",
        "cry",
        "thinking",
        "clap",
        "eyes",
        "rocket",
        "sparkles",
        "wave",
        "ok_hand",
        "sob",
        "smile",
        "sunglasses",
        "muscle",
        "raised_hands",
        "pray",
    ]
    .iter()
    .filter_map(|code| lookup(code))
    .collect()
}

pub fn group_label(group: Group) -> &'static str {
    match group {
        Group::SmileysAndEmotion => "Smileys",
        Group::PeopleAndBody => "People",
        Group::AnimalsAndNature => "Nature",
        Group::FoodAndDrink => "Food",
        Group::TravelAndPlaces => "Travel",
        Group::Activities => "Activities",
        Group::Objects => "Objects",
        Group::Symbols => "Symbols",
        Group::Flags => "Flags",
    }
}

/// The tab icon for a group: its first emoji is a legible, colourful stand-in.
pub fn group_glyph(group: Group) -> &'static str {
    group.emojis().next().map(|e| e.as_str()).unwrap_or("🙂")
}

// ---------------------------------------------------------------------------
// Persistence
// ---------------------------------------------------------------------------

fn recents_path() -> Option<PathBuf> {
    let dir = if let Some(dir) = std::env::var_os("BEEPERLITE_DATA_DIR") {
        PathBuf::from(dir)
    } else if let Some(base) = std::env::var_os("XDG_DATA_HOME") {
        PathBuf::from(base).join("beeper-lite")
    } else {
        PathBuf::from(std::env::var_os("HOME")?).join(".local/share/beeper-lite")
    };
    Some(dir.join(RECENTS_FILE))
}

fn load_recents() -> Vec<&'static Emoji> {
    let Some(path) = recents_path() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(list) = serde_json::from_str::<Vec<String>>(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for s in list {
        if let Some(e) = emojis::get(&s)
            && !out
                .iter()
                .any(|x: &&'static Emoji| x.as_str() == e.as_str())
        {
            out.push(e);
        }
    }
    out.truncate(MAX_RECENTS);
    out
}

fn save_recents(recents: &[&'static Emoji]) {
    let Some(path) = recents_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let list: Vec<&str> = recents.iter().map(|e| e.as_str()).collect();
    if let Ok(body) = serde_json::to_string(&list) {
        let _ = std::fs::write(path, format!("{body}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_code(emoji: &Emoji, want: &str) -> bool {
        emoji.shortcodes().any(|s| s == want)
    }

    #[test]
    fn trigger_opens_after_two_chars() {
        assert_eq!(
            active_query("hi :thu", 7),
            Some(Trigger {
                start: 3,
                query: "thu"
            })
        );
        assert_eq!(
            active_query(":thu", 4),
            Some(Trigger {
                start: 0,
                query: "thu"
            })
        );
        assert_eq!(
            active_query("(:+1", 4),
            Some(Trigger {
                start: 1,
                query: "+1"
            })
        );
        assert_eq!(active_query("hi :t", 5), None);
        assert_eq!(active_query("hi :", 4), None);
        assert_eq!(active_query("hi", 2), None);
    }

    #[test]
    fn colon_in_time_does_not_trigger() {
        assert_eq!(active_query("12:30", 5), None);
        assert_eq!(active_query("at 12:30pm", 10), None);
        assert_eq!(active_query("ratio 2:100", 12), None);
        assert_eq!(active_query("up at 7:45", 9), None);
    }

    #[test]
    fn urls_do_not_trigger() {
        assert_eq!(active_query("https://example.com", 19), None);
        assert_eq!(active_query("https://x.dev/:thu", 20), None);
        assert_eq!(active_query("see http://a.b:80", 18), None);
        assert_eq!(active_query("user@host:25", 12), None);
    }

    #[test]
    fn words_with_colons_do_not_trigger() {
        assert_eq!(active_query("a:b", 3), None);
        assert_eq!(active_query("v1.2:3", 6), None);
        assert_eq!(active_query("snake_case:yes", 15), None);
    }

    #[test]
    fn complete_token_requires_exact_known_name() {
        assert_eq!(complete_token("hi :joy:", 8), Some((3, 8, "joy")));
        assert_eq!(complete_token(":thumbsup:", 10), Some((0, 10, "thumbsup")));
        assert_eq!(complete_token(":+1:", 4), Some((0, 4, "+1")));
        assert_eq!(complete_token("hi :nope:", 9), None);
        assert_eq!(complete_token("http://:joy:", 12), None);
        assert_eq!(complete_token("12:30:", 6), None);
        assert_eq!(complete_token("hi :joy: ", 9), None);
    }

    #[test]
    fn multiline_text_offsets_are_bytes() {
        // The emoji is four bytes; the trigger offsets must stay on boundaries.
        let text = "héllo 😀 :thu";
        assert_eq!(
            active_query(text, text.len()),
            Some(Trigger {
                start: text.len() - 4,
                query: "thu"
            })
        );
    }

    #[test]
    fn common_aliases_resolve() {
        assert_eq!(lookup("+1").map(|e| e.as_str()), Some("👍"));
        assert_eq!(lookup("thumbsup").map(|e| e.as_str()), Some("👍"));
        assert_eq!(lookup("joy").map(|e| e.as_str()), Some("😂"));
        assert_eq!(lookup("heart").map(|e| e.as_str()), Some("❤️"));
        assert_eq!(lookup("fire").map(|e| e.as_str()), Some("🔥"));
        assert_eq!(lookup("pray").map(|e| e.as_str()), Some("🙏"));
        assert_eq!(lookup("100").map(|e| e.as_str()), Some("💯"));
    }

    #[test]
    fn prefix_beats_substring_and_recents_break_ties() {
        let hits = search("thu", &[], MAX_RESULTS);
        assert!(hits.len() >= 2);
        // 👍 is gemoji's `+1`/`thumbsup`; 👎 is `-1`/`thumbsdown`.
        assert!(has_code(hits[0], "thumbsup"), "got {:?}", hits[0].as_str());
        assert!(
            has_code(hits[1], "thumbsdown"),
            "got {:?}",
            hits[1].as_str()
        );

        // A recent item wins inside the same tier.
        let thumbsdown = lookup("thumbsdown").unwrap();
        let hits = search("thu", &[thumbsdown], MAX_RESULTS);
        assert!(has_code(hits[0], "thumbsdown"));
        assert!(has_code(hits[1], "thumbsup"));

        let hits = search("face", &[], MAX_RESULTS);
        let first_name_hit = hits
            .iter()
            .position(|e| e.shortcodes().all(|s| !s.starts_with("face")))
            .unwrap_or(hits.len());
        assert!(first_name_hit > 0, "expected shortcode-prefix hits first");
    }

    #[test]
    fn exact_shortcode_first_for_common_queries() {
        for (query, want) in [
            ("+1", "👍"),
            ("joy", "😂"),
            ("heart", "❤️"),
            ("fire", "🔥"),
            ("pray", "🙏"),
            ("100", "💯"),
        ] {
            let hits = search(query, &[], MAX_RESULTS);
            assert_eq!(hits.first().map(|e| e.as_str()), Some(want), "{query}");
        }
    }

    #[test]
    fn search_is_case_insensitive_and_accepts_colons() {
        assert_eq!(
            search("JOY", &[], 5).first().map(|e| e.as_str()),
            Some("😂")
        );
        assert_eq!(
            search(":joy:", &[], 5).first().map(|e| e.as_str()),
            Some("😂")
        );
        assert!(search("", &[], 5).is_empty());
    }

    #[test]
    fn apply_completion_offsets_and_spacing() {
        let (text, cursor) = apply_completion("hi :thu", 3, 7, "👍");
        assert_eq!(text, "hi 👍 ");
        assert_eq!(cursor, 8); // "hi " (3) + 4 bytes + space
        let (text, cursor) = apply_completion("hi :joy: there", 3, 8, "😂");
        assert_eq!(text, "hi 😂 there");
        assert_eq!(cursor, 7); // no extra space before an existing one
        let (text, _) = apply_completion(":joy:", 0, 5, "😂");
        assert_eq!(text, "😂 ");
    }

    #[test]
    fn display_shortcode_prefers_what_was_typed() {
        let thumbsup = lookup("thumbsup").unwrap();
        assert_eq!(display_shortcode(thumbsup, "thu"), "thumbsup");
        assert_eq!(display_shortcode(thumbsup, "+1"), "+1");
        let joy = lookup("joy").unwrap();
        assert_eq!(display_shortcode(joy, "jo"), "joy");
    }

    #[test]
    fn skin_tone_applies_when_supported() {
        let store = Store::load();
        let wave = lookup("wave").unwrap();
        store.set_tone(SkinTone::Medium);
        assert_eq!(store.toned(wave).as_str(), "👋🏽");
        store.set_tone(SkinTone::Default);
        assert_eq!(store.toned(wave).as_str(), "👋");
        // Emoji without tone variants are returned unchanged.
        let heart = lookup("heart").unwrap();
        assert_eq!(store.toned(heart).as_str(), "❤️");
    }
}
