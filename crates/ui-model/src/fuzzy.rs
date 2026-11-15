//! Subsequence fuzzy matching for the Ctrl+K switcher.
//!
//! AppKit-style: every query character in order, preferring word starts and
//! contiguous runs. `None` when a character is missing. Pure, so the switcher's
//! ranking is unit-tested without a window.

pub fn fuzzy(q: &str, text: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    let hay: Vec<(usize, char)> = text.char_indices().collect();
    let lower = text.to_lowercase();
    let mut score = 0;
    let mut hay_i = 0;
    let mut last: Option<usize> = None;
    for qc in q.chars() {
        let qc = qc.to_ascii_lowercase();
        let mut found = None;
        while hay_i < hay.len() {
            let (byte, c) = hay[hay_i];
            let cl = c.to_ascii_lowercase();
            hay_i += 1;
            if cl == qc {
                // A match at a word start, or right after the previous match,
                // is worth more.
                let word_start = byte == 0
                    || lower[..byte]
                        .chars()
                        .next_back()
                        .map(|p| !p.is_alphanumeric())
                        .unwrap_or(true);
                score += if word_start {
                    12
                } else if last == Some(hay_i - 2) {
                    8
                } else {
                    2
                };
                if word_start {
                    score += 4;
                }
                let _ = found.insert(hay_i - 1);
                break;
            }
        }
        last = found;
        if last.is_none() {
            return None;
        }
    }
    // A prefix match is what a user means by typing the first letters: it must
    // outrank a subsequence that happens to hit two word starts ("des" should
    // find "Design Critique", not "Daniel Sato").
    if lower.starts_with(&q.to_lowercase()) {
        score += 40;
    }
    // Earlier matches in shorter names win ties.
    Some(score - (hay.len().min(120) as i32) / 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_word_starts_and_rejects_gaps() {
        assert!(fuzzy("maya", "Maya Chen").unwrap() > fuzzy("maya", "Amaya Kaya").unwrap());
        assert!(fuzzy("hugo", "Hugo Okafor").is_some());
        assert!(fuzzy("xyz", "Hugo Okafor").is_none());
        assert!(fuzzy("", "anything").is_some());
        assert!(fuzzy("dsy", "design-system").is_some());
        // A prefix beats scattered word starts.
        assert!(
            fuzzy("des", "Design Critique").unwrap() > fuzzy("des", "Daniel Sato").unwrap(),
            "prefix match must win"
        );
    }

    #[test]
    fn is_case_insensitive_and_accepts_emoji() {
        assert!(fuzzy("FAM", "Familia ❤️").is_some());
        assert!(fuzzy("❤", "Familia ❤️").is_some());
    }
}
