//! The composer's emoji surfaces: picker results and `:shortcode:` completion.
//!
//! Data and ranking are not duplicated here: `beeper_lite_core::emoji` owns the dataset
//! (Unicode 18 / gemoji shortcodes), the trigger rules, the tier ranking and the recents
//! algebra, and the GTK app reads the same code. This module is the UI seam the composer
//! view needs:
//!
//! * what the picker shows for a query, a category, or nothing typed yet;
//! * where the active cell is, given the grid's column count;
//! * the glyph a cell stands for at the current skin tone;
//! * what to insert when a completion is accepted (the token range and the trailing space).
//!
//! It has no Rune types, so the rules are unit-testable without a runtime and the view stays
//! a pure function of `&AppState`.

use beeper_lite_core::emoji::{self, Emoji, Group, SkinTone};

/// Category tabs, in the order the picker shows them.
pub const GROUPS: [Group; 9] = [
    Group::SmileysAndEmotion,
    Group::PeopleAndBody,
    Group::AnimalsAndNature,
    Group::FoodAndDrink,
    Group::TravelAndPlaces,
    Group::Activities,
    Group::Objects,
    Group::Symbols,
    Group::Flags,
];

/// Skin tones, `Default` first (no modifier), then light → dark.
pub const TONES: [SkinTone; 6] = [
    SkinTone::Default,
    SkinTone::Light,
    SkinTone::MediumLight,
    SkinTone::Medium,
    SkinTone::MediumDark,
    SkinTone::Dark,
];

/// Most cells the picker builds for one query or category.
pub const VISIBLE: usize = 60;
/// Most rows in the `:shortcode:` popup (it hugs the caret, so it stays short).
pub const COMPLETION_MAX: usize = 8;
const MAX_RECENTS: usize = 32;

/// The emoji picker's state. The composer keeps keyboard focus while it is open, so the query
/// is typed here (not into a field of its own) and the draft is untouched.
#[derive(Clone, Debug)]
pub struct Picker {
    pub open: bool,
    pub query: String,
    /// Active category tab (`None` = recents + popular).
    pub group: Option<usize>,
    /// Index into [`Picker::rows`].
    pub active: usize,
    pub tone: SkinTone,
    /// Most recent first, shared with the completion popup (one dataset, two surfaces).
    pub recents: Vec<&'static Emoji>,
}

impl Default for Picker {
    fn default() -> Self {
        Picker {
            open: false,
            query: String::new(),
            group: None,
            active: 0,
            tone: SkinTone::Default,
            recents: Vec::new(),
        }
    }
}

impl Picker {
    /// The cells to show, in display order.
    pub fn rows(&self) -> Vec<&'static Emoji> {
        if !self.query.trim().is_empty() {
            return emoji::search(&self.query, &self.recents, VISIBLE);
        }
        if let Some(group) = self.group.and_then(|i| GROUPS.get(i)) {
            return group.emojis().take(VISIBLE).collect();
        }
        self.recents_and_popular()
    }

    fn recents_and_popular(&self) -> Vec<&'static Emoji> {
        let mut out: Vec<&'static Emoji> = self.recents.clone();
        for emoji in emoji::popular() {
            if out.len() >= VISIBLE {
                break;
            }
            if !out.iter().any(|e| e.as_str() == emoji.as_str()) {
                out.push(emoji);
            }
        }
        out
    }

    /// The cell the ring is on, if any.
    pub fn active_emoji(&self) -> Option<&'static Emoji> {
        self.rows().get(self.active).copied()
    }

    /// Keep the active index on a cell after the rows change (filter, category, tone).
    pub fn clamp(&mut self) {
        let n = self.rows().len();
        self.active = if n == 0 { 0 } else { self.active.min(n - 1) };
    }

    /// Arrow-key movement over `columns`-wide rows. Left at the start of a row wraps to the
    /// previous row's end, as a grid does; the ends clamp rather than cycle.
    pub fn move_by(&mut self, dx: i32, dy: i32, columns: usize) {
        let n = self.rows().len();
        if n == 0 {
            self.active = 0;
            return;
        }
        let columns = columns.max(1);
        let mut at = self.active.min(n - 1) as i64;
        if dy != 0 {
            at += i64::from(dy) * columns as i64;
        }
        if dx != 0 {
            at += i64::from(dx);
        }
        self.active = at.clamp(0, n as i64 - 1) as usize;
    }

    pub fn push_text(&mut self, text: &str) {
        self.query.push_str(text);
        self.active = 0;
    }

    pub fn pop_query(&mut self) {
        self.query.pop();
        self.active = 0;
    }

    /// One pick, shared by the picker and the completion popup.
    pub fn remember(&mut self, emoji: &'static Emoji) {
        // Store the default-tone variant so a later tone change applies to the whole list.
        let base = emoji
            .skin_tones()
            .and_then(|mut it| it.next())
            .unwrap_or(emoji);
        self.recents.retain(|e| e.as_str() != base.as_str());
        self.recents.insert(0, base);
        self.recents.truncate(MAX_RECENTS);
    }

    /// The glyph a cell draws at the current tone.
    pub fn glyph(&self, emoji: &'static Emoji) -> &'static str {
        toned(emoji, self.tone).as_str()
    }
}

/// The same emoji at `tone`, when it supports one.
pub fn toned(emoji: &'static Emoji, tone: SkinTone) -> &'static Emoji {
    if tone == SkinTone::Default {
        return emoji;
    }
    emoji.with_skin_tone(tone).unwrap_or(emoji)
}

/// Picker columns for a panel `width` points wide: eight on the narrow layout, ten on the
/// wide one, so a cell never gets so small that a family emoji blurs into a smudge.
pub fn columns(width: f32) -> usize {
    if width < 460.0 { 8 } else { 10 }
}

/// The `:shortcode:` completion popup: a short list above the caret. It never takes focus;
/// the composer keeps the keyboard, so the next keystroke still filters or dismisses it.
#[derive(Clone, Debug)]
pub struct Completion {
    pub open: bool,
    /// Byte offset of the opening `:`.
    pub start: usize,
    pub query: String,
    pub active: usize,
    pub results: Vec<&'static Emoji>,
}

impl Default for Completion {
    fn default() -> Self {
        Completion {
            open: false,
            start: 0,
            query: String::new(),
            active: 0,
            results: Vec::new(),
        }
    }
}

impl Completion {
    /// Follow the caret: open for a `:thu` token before it, close otherwise. The active row
    /// resets only when the query changes, so re-syncing the same token (a redraw) keeps the
    /// user's highlight.
    pub fn sync(&mut self, text: &str, cursor: usize, recents: &[&'static Emoji]) {
        let Some(trigger) = emoji::active_query(text, cursor) else {
            self.close();
            return;
        };
        let changed = self.query != trigger.query || self.start != trigger.start;
        self.start = trigger.start;
        self.query = trigger.query.to_string();
        self.results = emoji::search(&self.query, recents, COMPLETION_MAX);
        self.open = !self.results.is_empty();
        if changed {
            self.active = 0;
        } else {
            self.active = self.active.min(self.results.len().saturating_sub(1));
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.start = 0;
        self.query.clear();
        self.active = 0;
        self.results.clear();
    }

    pub fn move_by(&mut self, step: i32) {
        let n = self.results.len();
        if n == 0 {
            return;
        }
        self.active = (self.active as i32 + step).clamp(0, n as i32 - 1) as usize;
    }

    pub fn current(&self) -> Option<&'static Emoji> {
        self.results.get(self.active).copied()
    }
}

/// What to put in the draft when `glyph` replaces (or follows) a token: one trailing space,
/// unless whitespace or the end of the draft already follows.
pub fn insertion(glyph: &str, next: Option<char>) -> String {
    let space = next.is_none_or(|c| !c.is_whitespace());
    if space {
        format!("{glyph} ")
    } else {
        glyph.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(rows: &[&'static Emoji]) -> Vec<&'static str> {
        rows.iter().map(|e| e.as_str()).collect()
    }

    #[test]
    fn the_popular_grid_is_deduplicated_and_bounded() {
        let mut picker = Picker::default();
        picker.remember(emoji::lookup("fire").unwrap());
        let rows = picker.rows();
        assert_eq!(rows.first().map(|e| e.as_str()), Some("🔥"));
        assert_eq!(names(&rows).iter().filter(|s| **s == "🔥").count(), 1);
        assert!(rows.len() <= VISIBLE);
        assert_eq!(names(&rows).iter().filter(|s| **s == "🙏").count(), 1);
    }

    #[test]
    fn a_query_wins_over_the_category_and_recents() {
        let mut picker = Picker::default();
        picker.group = Some(8); // flags
        picker.query = "joy".into();
        assert_eq!(picker.rows().first().map(|e| e.as_str()), Some("😂"));
        picker.query.clear();
        assert_eq!(
            picker.rows().first().map(|e| e.as_str()),
            Some(emoji::group_glyph(Group::Flags)),
            "an empty query shows the active category"
        );
    }

    #[test]
    fn the_ring_moves_by_rows_and_clamps() {
        let mut picker = Picker::default();
        let n = picker.rows().len();
        assert!(n >= 12);
        picker.move_by(0, 1, 8);
        assert_eq!(picker.active, 8);
        picker.move_by(1, 0, 8);
        assert_eq!(picker.active, 9);
        for _ in 0..50 {
            picker.move_by(0, 1, 8);
        }
        assert_eq!(picker.active, n - 1);
        picker.move_by(0, -1, 8);
        assert_eq!(picker.active, n - 1 - 8);
    }

    #[test]
    fn a_completion_follows_the_caret_and_keeps_its_row() {
        let mut c = Completion::default();
        c.sync("hi :thu", 7, &[]);
        assert!(c.open);
        assert_eq!(c.query, "thu");
        assert_eq!(c.results.first().map(|e| e.as_str()), Some("👍"));
        c.move_by(1);
        let row = c.active;
        c.sync("hi :thu", 7, &[]);
        assert_eq!(c.active, row, "a redraw of the same token keeps the row");
        c.sync("hi :thu", 5, &[]);
        assert!(!c.open, "moving the caret out of the token closes it");
    }

    #[test]
    fn insertion_adds_one_space_only_when_needed() {
        assert_eq!(insertion("👍", None), "👍 ");
        assert_eq!(insertion("👍", Some(' ')), "👍");
        assert_eq!(
            insertion("👍", Some('x')),
            "👍 ",
            "one space before the next word"
        );
    }

    #[test]
    fn tone_applies_where_supported() {
        let wave = emoji::lookup("wave").unwrap();
        assert_eq!(toned(wave, SkinTone::Medium).as_str(), "👋🏽");
        assert_eq!(toned(wave, SkinTone::Default).as_str(), "👋");
        let heart = emoji::lookup("heart").unwrap();
        assert_eq!(toned(heart, SkinTone::Dark).as_str(), "❤️");
    }
}
