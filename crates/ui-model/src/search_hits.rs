//! Search logic: byte ranges, snippets, the in-chat hit list and the mock index
//! global search scans.
//!
//! Everything here is a pure function of plain values, so a test can assert the
//! ranges a highlight paints and the order a result list shows without a window.
//! The two surfaces (the find bar and the global layer) share [`ranges`] and
//! [`snippet`], so a term is found in exactly the same way in both, and a hit's
//! ranges are always UTF-8 byte ranges into the text that is actually drawn.
//!
//! The matcher lives in this crate, not in the UI, because history search is a
//! backend job too: the live adapter pages an encrypted room through `/messages`
//! (which decrypts) and has to ask "does this body match?" without a UI. That is
//! also the seam the global index (booplet-2th) will reuse.
//!
//! Matching is case-insensitive on a per-character fold (`char::to_lowercase`,
//! first scalar), not on lowered strings: a lowered string changes byte lengths
//! (`İ` grows), which would put every range after it one byte out and paint a
//! highlight over the wrong glyph. The fold keeps the haystack's own offsets.

use std::ops::Range;

use crate::model::{Chat, Msg};

/// Characters of context a snippet shows before the first hit.
pub const LEAD: usize = 28;
/// ... and after it.
pub const TAIL: usize = 72;
/// How many messages global search indexes per chat.
pub const PER_CHAT: usize = 40;

/// The one-character fold a case-insensitive match compares on.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn folded(needle: &str) -> Vec<char> {
    needle.chars().map(fold).collect()
}

/// Byte ranges of `needle` in `haystack`, case-insensitive, non-overlapping, in
/// order. An empty needle matches nothing: an empty query shows no highlights.
pub fn ranges(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    let want = folded(needle);
    if want.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = haystack.chars().map(fold).collect();
    // The byte offset of each char, plus the end of the string, so a match's end
    // is the start of the char after it without arithmetic on widths.
    let mut starts: Vec<usize> = haystack.char_indices().map(|(i, _)| i).collect();
    starts.push(haystack.len());

    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let Some(window) = chars.get(i..i + want.len()) else {
            break;
        };
        if window == want.as_slice() {
            let Some(&from) = starts.get(i) else { break };
            let Some(&to) = starts.get(i + want.len()) else {
                break;
            };
            out.push(from..to);
            // Non-overlapping: "aa" in "aaa" is one hit, not two.
            i += want.len();
        } else {
            i += 1;
        }
    }
    out
}

/// Whether `text` matches at all (the cheap question a list row asks).
pub fn matches(text: &str, needle: &str) -> bool {
    !ranges(text, needle).is_empty()
}

/// Whether a message can be a hit at all. One predicate for the loaded timeline
/// and the history walk, so "search older messages" cannot find rows the bar's
/// own list would refuse (notices, redactions, undecryptable events).
pub fn searchable(msg: &Msg) -> bool {
    !msg.redacted && !msg.utd && !msg.notice && !msg.body.trim().is_empty()
}

/// Flatten to one line and truncate, for a snippet with no match in it.
fn one_line(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let flat = flat.trim();
    if flat.chars().count() <= max {
        return flat.to_string();
    }
    let mut out: String = flat.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// A window of `text` around its first match, with every match's range remapped
/// into the window and an ellipsis where it was cut. Newlines become spaces
/// first (one byte for one byte, so the ranges stay valid).
pub fn snippet(text: &str, needle: &str) -> (String, Vec<Range<usize>>) {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let found = ranges(&flat, needle);
    let Some(first) = found.first().cloned() else {
        return (one_line(&flat, LEAD + TAIL), Vec::new());
    };
    let chars: Vec<char> = flat.chars().collect();
    // Char index of the first hit's start: a window is chosen in characters, so
    // it never cuts a grapheme's bytes in half.
    let first_char = flat
        .get(..first.start)
        .map(|s| s.chars().count())
        .unwrap_or(0);
    let from = first_char.saturating_sub(LEAD);
    let to = (first_char + TAIL).min(chars.len());
    let head = if from > 0 { "…" } else { "" };
    let tail = if to < chars.len() { "…" } else { "" };
    let mut out = String::from(head);
    // Byte offset of each kept char inside `out`, so a range can be rewritten.
    let mut byte_at: Vec<usize> = Vec::with_capacity(to - from + 1);
    for c in chars.get(from..to).unwrap_or(&[]) {
        byte_at.push(out.len());
        out.push(*c);
    }
    byte_at.push(out.len());
    out.push_str(tail);

    let mut ranges_out = Vec::new();
    for r in found {
        let Some(s) = flat.get(..r.start) else {
            continue;
        };
        let Some(e) = flat.get(..r.end) else { continue };
        let (c0, c1) = (s.chars().count(), e.chars().count());
        if c0 < from || c1 > to {
            continue;
        }
        let (Some(&b0), Some(&b1)) = (byte_at.get(c0 - from), byte_at.get(c1 - from)) else {
            continue;
        };
        ranges_out.push(b0..b1);
    }
    (out, ranges_out)
}

/// One search hit: a message, with the text that will be drawn and the ranges in
/// it. `msg_id` is what a jump scrolls to, so a hit survives the timeline being
/// prepended to (a page of history above it shifts its index, never its id).
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub msg_id: String,
    pub chat_id: String,
    pub chat_name: String,
    pub sender: String,
    pub snippet: String,
    pub ranges: Vec<Range<usize>>,
    pub ts: i64,
}

impl Hit {
    pub fn make(chat_id: &str, chat_name: &str, msg: &Msg, needle: &str) -> Option<Hit> {
        if !searchable(msg) {
            return None;
        }
        let (snippet, ranges) = snippet(&msg.body, needle);
        if ranges.is_empty() {
            return None;
        }
        Some(Hit {
            msg_id: msg.id.clone(),
            chat_id: chat_id.to_string(),
            chat_name: chat_name.to_string(),
            sender: msg.sender.clone(),
            snippet,
            ranges,
            ts: msg.ts,
        })
    }
}

/// Every hit in one chat's loaded timeline, **newest first**: the order the find
/// card lists them, so the first row (and the first press of the arrows) is the
/// match nearest the reader, who is at the bottom of the conversation most of the
/// time. The list is derived from the timeline, never from indices, so it can be
/// recomputed after a page is prepended.
pub fn in_chat(chat: &Chat, timeline: &[Msg], needle: &str) -> Vec<Hit> {
    if needle.trim().is_empty() {
        return Vec::new();
    }
    let needle = needle.trim();
    timeline
        .iter()
        .rev()
        .filter_map(|m| Hit::make(&chat.id, &chat.name, m, needle))
        .collect()
}

/// Mutate `hits` into the union of itself and `more`, oldest last: a hit that is
/// already there is *replaced* (the loaded timeline is the authoritative copy of
/// an edited body) but its place is decided by id, never by index. Hits arrive
/// from two sources — the open page and the history walk — and a prepend or a
/// late batch can only add, never renumber.
pub fn merge_hits(hits: &mut Vec<Hit>, more: impl IntoIterator<Item = Hit>) {
    for hit in more {
        match hits.iter_mut().find(|h| h.msg_id == hit.msg_id) {
            Some(slot) => *slot = hit,
            None => hits.push(hit),
        }
    }
    // Newest first, then id: two messages with the same second still have one
    // stable order, so a list never reshuffles between frames.
    hits.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| a.msg_id.cmp(&b.msg_id)));
}

/// One message in the global index: enough to match and to draw a row, without
/// keeping the whole `Msg`.
#[derive(Clone, Debug, PartialEq)]
pub struct Indexed {
    pub chat_id: String,
    pub chat_name: String,
    pub msg_id: String,
    pub sender: String,
    pub body: String,
    pub ts: i64,
}

/// The mock message index global search scans: the newest page of the first
/// `chats` chats, in inbox order. Mock only — a live build has no local body
/// store, so its message results come from the open chat's loaded timeline
/// (`AppState::search` composes both, and says so on screen).
#[cfg(not(feature = "live"))]
pub fn index(chats: &[Chat], limit: usize) -> Vec<Indexed> {
    let mut out = Vec::new();
    for chat in chats.iter().take(limit) {
        for msg in crate::mock::messages(chat).into_iter().rev().take(PER_CHAT) {
            if !searchable(&msg) {
                continue;
            }
            out.push(Indexed {
                chat_id: chat.id.clone(),
                chat_name: chat.name.clone(),
                msg_id: msg.id.clone(),
                sender: msg.sender.clone(),
                body: msg.body.clone(),
                ts: msg.ts,
            });
        }
    }
    out
}

/// Message hits from an index, newest first. `skip` drops a chat whose timeline
/// the caller has already searched (the open one), so a message is never listed
/// twice.
pub fn messages(index: &[Indexed], needle: &str, skip: Option<&str>, limit: usize) -> Vec<Hit> {
    let needle = needle.trim();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut rows: Vec<Hit> = index
        .iter()
        .filter(|row| skip != Some(row.chat_id.as_str()))
        .filter_map(|row| {
            let (snippet, ranges) = snippet(&row.body, needle);
            if ranges.is_empty() {
                return None;
            }
            Some(Hit {
                msg_id: row.msg_id.clone(),
                chat_id: row.chat_id.clone(),
                chat_name: row.chat_name.clone(),
                sender: row.sender.clone(),
                snippet,
                ranges,
                ts: row.ts,
            })
        })
        .collect();
    rows.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| a.msg_id.cmp(&b.msg_id)));
    rows.truncate(limit);
    rows
}

/// One chat that matches: the name, or failing that its preview.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatHit {
    pub chat_id: String,
    pub name: String,
    pub ranges: Vec<Range<usize>>,
    /// `WhatsApp · 4 unread` — the row's second line.
    pub meta: String,
    pub score: i32,
}

/// Chats whose name or preview matches, best first. A name hit always beats a
/// preview hit: typing "maya" should open Maya, not the chat that mentions her.
pub fn chats(chats: &[Chat], needle: &str, limit: usize) -> Vec<ChatHit> {
    let needle = needle.trim();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<ChatHit> = Vec::new();
    for chat in chats.iter().filter(|c| !c.archived) {
        let name_hit = ranges(&chat.name, needle);
        let preview_hit = ranges(&chat.preview, needle);
        let network_hit = ranges(chat.network.label(), needle);
        let score = if let Some(first) = name_hit.first() {
            1000 - first.start as i32
        } else if let Some(first) = preview_hit.first() {
            500 - first.start as i32
        } else {
            match crate::fuzzy::fuzzy(needle, &chat.name) {
                Some(s) => s,
                None if !network_hit.is_empty() => 40,
                None => continue,
            }
        };
        let meta = if chat.unread > 0 {
            format!("{} · {} unread", chat.network.label(), chat.unread)
        } else {
            chat.network.label().to_string()
        };
        out.push(ChatHit {
            chat_id: chat.id.clone(),
            name: chat.name.clone(),
            ranges: name_hit,
            meta,
            score,
        });
    }
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.chat_id.cmp(&b.chat_id))
    });
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Network;

    #[test]
    fn ranges_are_byte_exact_and_case_insensitive() {
        let text = "The radiator, the Radiator";
        let r = ranges(text, "radiator");
        assert_eq!(r.len(), 2);
        assert_eq!(&text[r[0].clone()], "radiator");
        assert_eq!(&text[r[1].clone()], "Radiator");
    }

    #[test]
    fn ranges_do_not_overlap_or_split_a_char() {
        let text = "aaaa";
        assert_eq!(ranges(text, "aa").len(), 2);
        let wide = "日本語 日本";
        let r = ranges(wide, "日本");
        assert_eq!(r.len(), 2);
        for range in r {
            assert_eq!(&wide[range], "日本");
        }
    }

    #[test]
    fn a_dotted_i_does_not_shift_the_ranges_after_it() {
        // The lowered string is longer than the original; a fold that kept the
        // lowered offsets would paint "stanbul" instead of "Istanbul".
        let text = "İstanbul, then Istanbul";
        let r = ranges(text, "istanbul");
        assert_eq!(r.len(), 2);
        assert_eq!(&text[r[1].clone()], "Istanbul");
    }

    #[test]
    fn a_snippet_windows_around_the_first_hit_and_remaps_its_ranges() {
        let body = format!("{}needle{}", "a".repeat(200), "b".repeat(200));
        let (text, ranges) = snippet(&body, "needle");
        assert!(text.starts_with('…') && text.ends_with('…'));
        assert_eq!(ranges.len(), 1);
        let range = ranges.first().cloned().unwrap_or(0..0);
        assert_eq!(&text[range], "needle");
        assert!(text.chars().count() < 140);
    }

    #[test]
    fn newlines_are_flattened_without_moving_the_ranges() {
        let (text, ranges) = snippet("one\ntwo\nneedle here", "needle");
        let range = ranges.first().cloned().unwrap_or(0..0);
        assert_eq!(&text[range], "needle");
        assert!(!text.contains('\n'));
    }

    #[test]
    fn an_empty_query_matches_nothing() {
        assert!(ranges("anything", " ").is_empty());
        assert!(ranges("anything", "").is_empty());
    }

    #[test]
    fn a_chat_name_hit_outranks_a_preview_hit() {
        let mut maya = Chat::empty("a", "Maya Chen", Network::WhatsApp);
        maya.preview = "see you soon".into();
        let mut other = Chat::empty("b", "Family", Network::Signal);
        other.preview = "Maya says the boiler is fixed".into();
        let hits = chats(&[other, maya], "maya", 5);
        assert_eq!(
            hits.first().map(|h| h.chat_id.as_str()),
            Some("a"),
            "the chat whose name matches comes first"
        );
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn in_chat_hits_skip_notices_and_redactions() {
        let chat = Chat::empty("c", "Maya", Network::WhatsApp);
        let mut notice = Msg::new("n1", "", "Maya joined the chat", false, 10);
        notice.notice = true;
        let mut gone = Msg::new("r1", "Maya", "Maya was here", false, 20);
        gone.redacted = true;
        let rows = vec![
            notice,
            gone,
            Msg::new("m1", "Maya", "the radiator is fixed", false, 30),
        ];
        let hits = in_chat(&chat, &rows, "maya");
        // "Maya" is the sender of m1, but the body says "radiator"; the notice and
        // the redaction are not messages any more.
        assert!(hits.is_empty());
        let hits = in_chat(&chat, &rows, "radiator");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits.first().map(|h| h.msg_id.as_str()), Some("m1"));
    }

    #[test]
    fn merging_hits_keeps_one_row_per_id_and_stays_newest_first() {
        let chat = Chat::empty("c", "Maya", Network::WhatsApp);
        let older = Msg::new("m1", "Maya", "the radiator", false, 10);
        let newer = Msg::new("m2", "Maya", "the radiator again", false, 30);
        let mut hits = in_chat(&chat, std::slice::from_ref(&newer), "radiator");
        merge_hits(
            &mut hits,
            in_chat(&chat, std::slice::from_ref(&older), "radiator"),
        );
        assert_eq!(
            hits.iter().map(|h| h.msg_id.as_str()).collect::<Vec<_>>(),
            vec!["m2", "m1"],
            "newest first"
        );
        // The same id arriving again replaces its row instead of duplicating it.
        let edited = Msg::new("m2", "Maya", "the radiator AGAIN", false, 31);
        merge_hits(
            &mut hits,
            in_chat(&chat, std::slice::from_ref(&edited), "radiator"),
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits.first().map(|h| h.ts), Some(31));
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn the_index_holds_one_page_per_chat_and_messages_sort_newest_first() {
        let chats = crate::mock::chats(3);
        let index = index(&chats, 3);
        assert!(!index.is_empty());
        assert!(index.len() <= 3 * PER_CHAT);
        let hits = messages(&index, "the", None, 5);
        assert!(hits.len() <= 5);
        assert!(hits.windows(2).all(|w| w[0].ts >= w[1].ts), "newest first");
    }
}
