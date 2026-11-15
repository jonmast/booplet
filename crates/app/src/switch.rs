//! Pure ordering and cycling rules for the chat switcher.
//!
//! Kept free of GTK so the behaviour that matters in a 360 px side window —
//! "unread and recent first", fuzzy matching, MRU and unread cycling — can be
//! unit-tested without a display.

use std::cmp::Ordering;

/// The fields of a chat the switcher ranks. A borrowed view so the sorter can
/// build it from `ChatData` without cloning.
#[derive(Clone, Copy, Debug)]
pub struct Rank<'a> {
    pub id: &'a str,
    pub name: &'a str,
    /// Group participants. They are searchable, but always rank below a title
    /// match: typing "tess" must open "Tess Larsen" before a group she is in.
    pub members: &'a [String],
    pub network: &'a str,
    pub ts: i64,
    pub unread: u32,
    pub archived: bool,
    pub low_priority: bool,
}

impl<'a> Rank<'a> {
    fn bucket(&self) -> u8 {
        // Inbox chats belong above archive / low priority, which are still
        // reachable from quick switch but should never crowd the first screen.
        u8::from(self.archived || self.low_priority)
    }
}

/// Score one query token against one haystack. Higher is better; `None` means
/// the token does not occur in order.
fn token_score(token: &str, haystack: &str) -> Option<i32> {
    if token.is_empty() {
        return Some(0);
    }
    if let Some(pos) = haystack.find(token) {
        let boundary = haystack[..pos]
            .chars()
            .last()
            .is_none_or(|c| !c.is_alphanumeric());
        // A hit at a word boundary is what people mean by "fuzzy": typing
        // "mila" should find "Mila Fischer" before "Camila Something".
        return Some(1_000 + if boundary { 250 } else { 0 } - (pos as i32).min(80));
    }
    // Subsequence fallback ("ms" -> "Marcus Smith").
    let chars: Vec<char> = haystack.chars().collect();
    let mut at = 0usize;
    let mut previous: Option<usize> = None;
    let mut score = 300;
    for ch in token.chars() {
        let found = chars[at..].iter().position(|c| *c == ch).map(|p| at + p)?;
        if previous.is_some_and(|p| p + 1 == found) {
            score += 18;
        }
        if found == 0 || !chars[found - 1].is_alphanumeric() {
            score += 24;
        }
        previous = Some(found);
        at = found + 1;
    }
    Some(score)
}

/// Score a multi-token query against one haystack (every token must match).
fn field_score(query: &str, text: &str) -> Option<i32> {
    let mut total = 0;
    for token in query.split_whitespace() {
        total += token_score(token, text)?;
    }
    Some(total)
}

/// Best score across the fields a person can reasonably type:
///   1. the chat title (highest),
///   2. group participants (so "tess" still finds the group after Tess Larsen),
///   3. the network name.
/// A title match always outranks a member match, and both always outrank a
/// network-only hit. Previews are deliberately not matched: a switcher hit with
/// no visible reason in the row is confusing.
pub fn score(query: &str, rank: &Rank) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let mut best = field_score(&q, &rank.name.to_lowercase());
    if rank.members.is_empty() {
        if let Some(s) = field_score(&q, &rank.network.to_lowercase()) {
            let value = s - 700;
            best = Some(best.map_or(value, |b: i32| b.max(value)));
        }
    } else {
        // Best member match, penalised below every title hit.
        let mut member_best: Option<i32> = None;
        for member in rank.members {
            if let Some(s) = field_score(&q, &member.to_lowercase()) {
                let value = s - 400;
                member_best = Some(member_best.map_or(value, |b: i32| b.max(value)));
            }
        }
        best = match (best, member_best) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        if let Some(s) = field_score(&q, &rank.network.to_lowercase()) {
            let value = s - 700;
            best = Some(best.map_or(value, |b: i32| b.max(value)));
        }
    }
    best
}

pub fn matches(query: &str, rank: &Rank) -> bool {
    score(query, rank).is_some()
}

    /// Final tiebreak keeps the ordering stable for equally scored rows.
    pub fn compare(a: &Rank, b: &Rank, query: &str) -> Ordering {
        if query.trim().is_empty() {
            let au = u8::from(a.unread == 0);
            let bu = u8::from(b.unread == 0);
            return a
                .bucket()
                .cmp(&b.bucket())
                .then(au.cmp(&bu))
                .then(b.ts.cmp(&a.ts))
                .then(a.name.cmp(b.name))
                .then(a.id.cmp(b.id));
        }
        let (sa, sb) = (score(query, a), score(query, b));
        match (sa, sb) {
            (Some(sa), Some(sb)) => sb
                .cmp(&sa)
                .then(u8::from(a.unread == 0).cmp(&u8::from(b.unread == 0)))
                .then(b.ts.cmp(&a.ts))
                .then(a.name.cmp(b.name))
                .then(a.id.cmp(b.id)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a.name.cmp(b.name),
        }
    }

// ---------------------------------------------------------------------------
// MRU cycler (Ctrl+Tab / Ctrl+Shift+Tab)
// ---------------------------------------------------------------------------

/// A snapshot of the MRU order used for one cycling session. Opening chats
/// normally moves them to the front of the MRU, but during a burst of
/// Ctrl+Tab presses we keep stepping through the snapshot so you never bounce
/// between the same two chats.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cycler {
    pub order: Vec<String>,
    pub pos: usize,
}

impl Cycler {
    /// `current` is where the cursor starts. When it is absent (no chat open),
    /// the first forward step lands on the most recent chat.
    pub fn new(order: Vec<String>, current: Option<&str>) -> Self {
        let pos = current
            .and_then(|c| order.iter().position(|id| id == c))
            .unwrap_or_else(|| order.len().saturating_sub(1));
        Self { order, pos }
    }

    pub fn step(&mut self, forward: bool) -> Option<String> {
        if self.order.is_empty() {
            return None;
        }
        let n = self.order.len();
        self.pos = if forward {
            (self.pos + 1) % n
        } else {
            (self.pos + n - 1) % n
        };
        self.order.get(self.pos).cloned()
    }
}

// ---------------------------------------------------------------------------
// Unread cycling (Alt+Down / Alt+Up)
// ---------------------------------------------------------------------------

/// `ids_newest_first` is the unread chats in inbox order (newest first).
/// Stepping from the current chat moves to the next older unread; if the
/// current chat is not unread, the newest unread is the first stop.
pub fn next_unread(
    ids_newest_first: &[String],
    current: Option<&str>,
    forward: bool,
) -> Option<String> {
    if ids_newest_first.is_empty() {
        return None;
    }
    match current.and_then(|c| ids_newest_first.iter().position(|id| id == c)) {
        Some(i) => {
            let n = ids_newest_first.len();
            let j = if forward { (i + 1) % n } else { (i + n - 1) % n };
            ids_newest_first.get(j).cloned()
        }
        None => ids_newest_first.first().cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank<'a>(id: &'a str, name: &'a str, ts: i64, unread: u32) -> Rank<'a> {
        Rank {
            id,
            name,
            members: &[],
            network: "WhatsApp",
            ts,
            unread,
            archived: false,
            low_priority: false,
        }
    }

    #[test]
    fn fuzzy_prefers_word_starts() {
        let exact = score("mila", &rank("1", "Mila Fischer", 0, 0)).unwrap();
        let inside = score("mila", &rank("2", "Camila Something", 0, 0)).unwrap();
        assert!(exact > inside, "word-start match must rank higher");
    }

    #[test]
    fn title_beats_member_match() {
        let members = ["Tess".to_string(), "Ruth".to_string()];
        let group = Rank {
            members: &members,
            ..rank("g", "Trail Running", 500, 0)
        };
        let person = rank("p", "Tess Larsen", 10, 0);
        assert!(matches("tess", &group), "members remain searchable");
        let mut ids = vec!["g", "p"];
        ids.sort_by(|a, b| {
            let pick = |id: &str| if id == "g" { group } else { person };
            compare(&pick(a), &pick(b), "tess")
        });
        assert_eq!(ids.first(), Some(&"p"), "title match must rank first");
    }

    #[test]
    fn fuzzy_matches_subsequences_and_previews() {
        let r = rank("1", "Marcus Smith", 0, 0);
        assert!(matches("ms", &r), "initials should match a name");
        assert!(matches("whatsapp", &r), "network is searchable");
        assert!(!matches("dinner", &r), "previews are not search fields");
        assert!(!matches("zzzz", &r));
    }

    #[test]
    fn empty_query_puts_unread_then_recent_then_archive() {
        let old_unread = rank("u", "Old unread", 10, 2);
        let mut archived = rank("a", "Archived", 500, 1);
        archived.archived = true;
        let mut low = rank("l", "Low", 400, 0);
        low.low_priority = true;
        let recent_read = rank("r", "Recent read", 100, 0);
        let mut ids = vec![
            old_unread.id,
            archived.id,
            low.id,
            recent_read.id,
        ];
        ids.sort_by(|a, b| {
            let pick = |id: &str| match id {
                "u" => old_unread,
                "a" => archived,
                "l" => low,
                _ => recent_read,
            };
            compare(&pick(a), &pick(b), "")
        });
        assert_eq!(ids, vec!["u", "r", "a", "l"]);
    }

    #[test]
    fn query_ranks_stronger_name_matches_first() {
        let exact = rank("n", "Mila", 1, 0);
        let loose = rank("p", "Camila Something", 100, 0);
        let mut ids = vec!["p", "n"];
        ids.sort_by(|a, b| {
            let pick = |id: &str| if id == "p" { loose } else { exact };
            compare(&pick(a), &pick(b), "mila")
        });
        assert_eq!(ids.first(), Some(&"n"));
    }

    #[test]
    fn mru_cycler_wraps_both_ways() {
        let mut c = Cycler::new(vec!["a".into(), "b".into(), "c".into()], Some("a"));
        assert_eq!(c.step(true).as_deref(), Some("b"));
        assert_eq!(c.step(true).as_deref(), Some("c"));
        assert_eq!(c.step(true).as_deref(), Some("a"));
        assert_eq!(c.step(false).as_deref(), Some("c"));
        assert_eq!(c.step(false).as_deref(), Some("b"));
    }

    #[test]
    fn mru_cycler_without_current_starts_at_newest() {
        let mut c = Cycler::new(vec!["a".into(), "b".into()], None);
        assert_eq!(c.step(true).as_deref(), Some("a"));
        assert_eq!(c.step(true).as_deref(), Some("b"));
        let mut fresh = Cycler::new(vec!["a".into(), "b".into()], None);
        assert_eq!(fresh.step(false).as_deref(), Some("a"));
    }

    #[test]
    fn unread_cycling_moves_older_and_wraps() {
        let ids = vec!["new".to_string(), "mid".to_string(), "old".to_string()];
        assert_eq!(
            next_unread(&ids, Some("new"), true).as_deref(),
            Some("mid")
        );
        assert_eq!(
            next_unread(&ids, Some("old"), true).as_deref(),
            Some("new")
        );
        assert_eq!(
            next_unread(&ids, Some("mid"), false).as_deref(),
            Some("new")
        );
        assert_eq!(next_unread(&ids, Some("read-chat"), true).as_deref(), Some("new"));
        assert_eq!(next_unread(&[], Some("x"), true), None);
    }
}
