//! The composer's `@` mention picker: which members a token matches, and the
//! token itself.
//!
//! The picker is the `:shortcode:` completion's sibling: it hugs the caret,
//! never takes focus, and the composer keeps the keyboard so the next keystroke
//! filters or dismisses it. This module owns the rules (trigger, ranking, the
//! active row) and nothing else; inserting and sending belong to
//! [`crate::app`] and `booplet_core::mentions`.
//!
//! A mention is inserted as a Rune [`Mark::Pill`](rune::Mark::Pill) carrying the
//! Matrix user id, so deleting it removes the whole token and the send path can
//! recover the id from the pill instead of re-parsing the text.

use booplet_ui_model::fuzzy::fuzzy;
use booplet_ui_model::model::Member;

/// Most rows the popup shows. It hugs the caret, so it stays short.
pub const MAX_ROWS: usize = 8;
/// Longest `@query` still treated as a mention token. A longer run is ordinary
/// prose (or pasted text) and must not open a picker.
pub const MAX_QUERY: usize = 32;

/// The `@` token before the caret: the byte offset of its `@` and the text after
/// it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Trigger {
    pub start: usize,
    pub query: String,
}

/// The `@token` before `cursor`, when there is one.
///
/// A token starts at `@` at the start of the draft or after whitespace, and runs
/// to the caret with no whitespace in between. `alice@example.com` is not a
/// mention, and neither is a token over [`MAX_QUERY`] characters.
pub fn active_query(text: &str, cursor: usize) -> Option<Trigger> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if query.chars().count() > MAX_QUERY || query.chars().any(char::is_whitespace) {
        return None;
    }
    // `@` must begin a word: start of draft, or after whitespace. A sentence
    // comma directly before is a word boundary too (`hi,@al` is rare, but a
    // mention after punctuation should work).
    match before[..at].chars().next_back() {
        None => {}
        Some(c) if c.is_whitespace() || "([{\"'".contains(c) => {}
        // A pill's own label ends with a space, so a second `@` typed right
        // after a name starts a new token only after whitespace.
        _ => return None,
    }
    Some(Trigger {
        start: at,
        query: query.to_owned(),
    })
}

/// Members matching `query`, best first.
///
/// Both the display name and the localpart (`alice` in `@alice:server`) are
/// scored; a display-name hit wins a tie, because that is what the person is
/// called. An empty query is the roster in the backend's order. This account is
/// never offered: you cannot mention yourself.
pub fn matches(members: &[Member], query: &str) -> Vec<Member> {
    let members: Vec<&Member> = members.iter().filter(|member| !member.is_me).collect();
    let query = query.trim();
    if query.is_empty() {
        return members
            .iter()
            .take(MAX_ROWS)
            .map(|m| (*m).clone())
            .collect();
    }
    let mut scored: Vec<(i32, &Member)> = members
        .into_iter()
        .filter_map(|member| {
            let name = fuzzy(query, &member.name);
            let local = fuzzy(query, member.localpart()).map(|score| score - 4);
            name.max(local).map(|score| (score, member))
        })
        .collect();
    scored.sort_by(|(a, am), (b, bm)| {
        b.cmp(a)
            .then_with(|| am.name.to_lowercase().cmp(&bm.name.to_lowercase()))
    });
    scored
        .into_iter()
        .take(MAX_ROWS)
        .map(|(_, member)| member.clone())
        .collect()
}

/// The picker's state. It never takes focus, so the query is what the user
/// typed into the draft, not a field of its own.
#[derive(Clone, Debug, Default)]
pub struct Picker {
    pub open: bool,
    /// Byte offset of the opening `@`.
    pub start: usize,
    pub query: String,
    /// Index into [`Picker::results`].
    pub active: usize,
    pub results: Vec<Member>,
}

impl Picker {
    /// Follow the caret: open for an `@token` before it, closed otherwise. The
    /// active row resets only when the token changes, so a redraw keeps the
    /// user's highlight.
    pub fn sync(&mut self, text: &str, cursor: usize, members: &[Member]) {
        let Some(trigger) = active_query(text, cursor) else {
            self.close();
            return;
        };
        let changed = self.query != trigger.query || self.start != trigger.start;
        self.start = trigger.start;
        self.query = trigger.query;
        self.results = matches(members, &self.query);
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

    pub fn current(&self) -> Option<&Member> {
        self.results.get(self.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members() -> Vec<Member> {
        vec![
            Member::new("@alice:example.org", "Alice Liddell"),
            Member::new("@bob:example.org", "Bob Stone"),
            Member::new("@anna:example.org", "Anna Bell"),
            Member::new("@dana:example.org", "Dana Fox"),
        ]
    }

    #[test]
    fn a_token_starts_after_whitespace_only() {
        assert_eq!(
            active_query("hi @al", 6),
            Some(Trigger {
                start: 3,
                query: "al".into()
            })
        );
        assert_eq!(
            active_query("@a", 2),
            Some(Trigger {
                start: 0,
                query: "a".into()
            })
        );
        assert_eq!(active_query("alice@example.com", 17), None);
        assert_eq!(active_query("hi @al there", 12), None, "a space ends it");
        assert_eq!(
            active_query("hi @", 4).map(|t| t.query),
            Some(String::new())
        );
    }

    #[test]
    fn a_long_run_is_not_a_mention() {
        let long = format!("hi @{}", "a".repeat(MAX_QUERY + 1));
        let cursor = long.len();
        assert!(active_query(&long, cursor).is_none());
    }

    #[test]
    fn both_the_name_and_the_localpart_match() {
        let rows = matches(&members(), "ann");
        assert_eq!(rows[0].name, "Anna Bell");
        assert!(
            matches(&members(), "dana")
                .iter()
                .any(|m| m.name == "Dana Fox"),
            "the localpart finds the person too"
        );
        let rows = matches(&members(), "f");
        assert!(rows.iter().any(|m| m.name == "Dana Fox"));
    }

    #[test]
    fn a_prefix_beats_a_mid_word_hit() {
        // "an" prefixes Anna and also occurs inside "Dana"; the prefix wins.
        assert_eq!(matches(&members(), "an")[0].name, "Anna Bell");
        assert_eq!(matches(&members(), "ali")[0].name, "Alice Liddell");
    }

    #[test]
    fn an_empty_query_lists_the_roster() {
        let rows = matches(&members(), "");
        assert_eq!(rows.len(), members().len());
        assert_eq!(rows[0].name, "Alice Liddell");
    }

    #[test]
    fn the_picker_follows_the_caret_and_keeps_its_row() {
        let all = members();
        let mut picker = Picker::default();
        picker.sync("hi @b", 5, &all);
        assert!(picker.open);
        assert_eq!(picker.results[0].name, "Bob Stone");
        picker.move_by(1);
        let row = picker.active;
        picker.sync("hi @b", 5, &all);
        assert_eq!(
            picker.active, row,
            "a redraw of the same token keeps the row"
        );
        picker.sync("hi @b", 4, &all);
        assert!(picker.open, "the caret is still after `@`");
        picker.sync("hi @b ", 6, &all);
        assert!(!picker.open, "the token ended");
        assert!(picker.results.is_empty());
    }

    #[test]
    fn a_query_with_no_match_closes_the_picker() {
        let mut picker = Picker::default();
        picker.sync("hi @zzz", 7, &members());
        assert!(!picker.open);
    }
}
