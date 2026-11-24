//! The one substring matcher: case-insensitive byte ranges, snippets.
//!
//! Both search surfaces (the in-chat find bar and the global layer) and the
//! persistent index (booplet-2th) must find a term in exactly the same way, so
//! the rules live here, in the UI-agnostic crate, and `booplet_ui_model`'s
//! `search_hits` re-exports them. Nothing here knows about a `Msg`, a chat or a
//! window: it is a pure function of `&str` and returns UTF-8 byte ranges into
//! the text a UI will draw.
//!
//! Matching is case-insensitive on a per-character fold (`char::to_lowercase`,
//! first scalar), not on lowered strings: a lowered string changes byte lengths
//! (`İ` grows), which would put every range after it one byte out and paint a
//! highlight over the wrong glyph. The fold keeps the haystack's own offsets.

use std::ops::Range;

/// Characters of context a snippet shows before the first hit.
pub const LEAD: usize = 28;
/// ... and after it.
pub const TAIL: usize = 72;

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

/// Whether `needle` occurs in `text`, with [`ranges`]' fold and [`snippet`]'s
/// newline flattening, but without building the haystack's char/offset vectors.
/// The persistent index asks this before it builds a snippet, so a scan whose
/// needle matches nothing pays a few comparisons per row, not a window
/// (booplet-8id). KMP, so overlapping prefixes ("aba" in "ababa") match.
pub fn contains(text: &str, needle: &str) -> bool {
    let want: Vec<char> = needle.chars().map(fold).collect();
    if want.is_empty() {
        return false;
    }
    let mut fail = vec![0usize; want.len()];
    for i in 1..want.len() {
        let mut k = fail[i - 1];
        while k > 0 && want[i] != want[k] {
            k = fail[k - 1];
        }
        if want[i] == want[k] {
            k += 1;
        }
        fail[i] = k;
    }
    let mut k = 0usize;
    for c in text.chars() {
        let c = fold(if c == '\n' || c == '\r' { ' ' } else { c });
        while k > 0 && c != want[k] {
            k = fail[k - 1];
        }
        if c == want[k] {
            k += 1;
            if k == want.len() {
                return true;
            }
        }
    }
    false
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!matches("anything", ""));
    }

    #[test]
    fn contains_agrees_with_a_flattened_ranges_scan() {
        let cases = [
            ("the radiator is fixed", "RADIATOR"),
            ("one\ntwo", "one two"),
            ("aaaa", "aa"),
            ("ababa", "aba"),
            ("aaab", "aab"),
            ("İstanbul, then Istanbul", "istanbul"),
            ("日本語 日本", "日本"),
            ("nothing here", "needle"),
        ];
        for (text, needle) in cases {
            let flat: String = text
                .chars()
                .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                .collect();
            assert_eq!(
                contains(text, needle),
                !ranges(&flat, needle).is_empty(),
                "{text:?} / {needle:?}"
            );
        }
        assert!(!contains("anything", ""));
        assert!(!contains("anything", " "));
    }
}
