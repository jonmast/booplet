//! Matrix user mentions: the wire shape a bridge understands.
//!
//! A mention is two things in one `m.room.message`:
//!
//! * `formatted_body` with a user link — `<a href="https://matrix.to/#/@u:s">Display</a>`
//!   (and `format: "org.matrix.custom.html"`);
//! * `m.mentions.user_ids` naming the same user.
//!
//! Plain `body` carries the display name where the pill sits, which is the text a
//! network with no notion of mentions (SMS/RCS) shows. bridgev2's connectors read
//! the pill and gate it on `m.mentions`: WhatsApp and Signal turn the anchor into
//! their native mention only when the id is listed, Discord into `<@id>` with
//! `allowed_mentions`, and Google Messages reads only `body`. See
//! `docs/research/ifp-mentions.md` for the per-bridge evidence.
//!
//! This module is pure: it builds the formatted body for an outgoing draft and
//! recovers mention ranges from an incoming one. Nothing here talks to a
//! homeserver or a UI toolkit.

use std::ops::Range;

/// The body of one mention pill in an outgoing message: `body[start..end]` is
/// the display name the user sees, `user_id` the Matrix id the link points to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PillRange {
    pub start: usize,
    pub end: usize,
    pub user_id: String,
}

/// A matrix.to user link recovered from an incoming `formatted_body`, placed on
/// the event's plain `body`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UserPill {
    pub start: usize,
    pub end: usize,
    pub user_id: String,
}

/// Escape text for Matrix HTML. The five XML entities are enough: bridges parse
/// with an HTML5 parser, which leaves other characters alone.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// The inverse for the entities [`escape_html`] writes (and the numeric forms
/// other clients emit). Unknown entities are left verbatim.
pub fn unescape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| {
                    entity
                        .strip_prefix('#')
                        .and_then(|dec| dec.parse::<u32>().ok())
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `https://matrix.to/#/{user_id}` — the href every bridge's PillConverter
/// parses (`id.ParseMatrixURIOrMatrixToURL`).
pub fn matrix_to_url(user_id: &str) -> String {
    format!("https://matrix.to/#/{user_id}")
}

/// The anchor element for one mention, with its label escaped.
pub fn pill(user_id: &str, label: &str) -> String {
    format!(
        "<a href=\"{}\">{}</a>",
        escape_html(&matrix_to_url(user_id)),
        escape_html(label)
    )
}

/// Build `formatted_body` from a body and its mention ranges.
///
/// Ranges must be sorted, non-overlapping, on char boundaries and inside
/// `body`; anything else is skipped rather than panicking. Newlines become
/// `<br>` so a multi-line draft keeps its lines in HTML.
pub fn formatted_body(body: &str, pills: &[PillRange]) -> String {
    let mut out = String::with_capacity(body.len() + pills.len() * 48);
    let mut cursor = 0;
    for pill_range in pills {
        let valid = pill_range.start >= cursor
            && pill_range.start < pill_range.end
            && pill_range.end <= body.len()
            && body.is_char_boundary(pill_range.start)
            && body.is_char_boundary(pill_range.end);
        if !valid {
            continue;
        }
        push_text(&mut out, &body[cursor..pill_range.start]);
        out.push_str(&pill(
            &pill_range.user_id,
            &body[pill_range.start..pill_range.end],
        ));
        cursor = pill_range.end;
    }
    push_text(&mut out, &body[cursor..]);
    out
}

fn push_text(out: &mut String, text: &str) {
    if text.contains('\n') {
        out.push_str(&escape_html(text).replace('\n', "<br>"));
    } else {
        out.push_str(&escape_html(text));
    }
}

/// The Matrix user id a link points at, for the two spellings bridges emit:
/// `https://matrix.to/#/@user:server` and `matrix:u/user:server`.
///
/// Returns `None` for room and event links and for anything that is not a user
/// id. Percent-encoded ids (`%40user%3Aserver`) are decoded.
pub fn user_id_from_href(href: &str) -> Option<String> {
    let href = href.trim();
    // The `matrix:` URI spelling (`matrix:u/user:server`) carries no `@`.
    let (rest, bare) = if let Some(rest) = href.strip_prefix("matrix:u/") {
        (rest, true)
    } else {
        let rest = href
            .strip_prefix("https://matrix.to/#/")
            .or_else(|| href.strip_prefix("http://matrix.to/#/"))
            .or_else(|| href.strip_prefix("matrix.to/#/"))?;
        (rest, false)
    };
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let decoded = percent_decode(rest);
    let id = if bare {
        decoded.as_str()
    } else {
        decoded.strip_prefix('@')?
    };
    // A user id is `@localpart:server` and neither part may be empty.
    let (local, server) = id.split_once(':')?;
    if local.is_empty() || server.is_empty() || server.contains(['/', ' ']) {
        return None;
    }
    Some(format!("@{local}:{server}"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// One `<a>` element found in an HTML body: its href and its visible text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Anchor {
    pub href: String,
    pub label: String,
}

/// Every anchor in `html`, in document order. A deliberately small HTML scan:
/// bridge output is generated, so anchors are regular; it does not try to be a
/// validating parser, and it never panics on malformed input.
pub fn anchors(html: &str) -> Vec<Anchor> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(at) = lower[cursor..].find("<a") {
        let open = cursor + at;
        // Only `<a ...>`, not `<abbr>`.
        let after = lower.as_bytes().get(open + 2).copied();
        if !matches!(after, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')) {
            cursor = open + 2;
            continue;
        }
        let Some(tag_end) = lower[open..].find('>').map(|i| open + i) else {
            break;
        };
        let tag = &html[open..tag_end];
        let Some(href) = attribute(tag, "href") else {
            cursor = tag_end + 1;
            continue;
        };
        let Some(close) = lower[tag_end + 1..].find("</a>").map(|i| tag_end + 1 + i) else {
            break;
        };
        let inner = &html[tag_end + 1..close];
        out.push(Anchor {
            href,
            label: unescape_html(&strip_tags(inner)).trim().to_owned(),
        });
        cursor = close + 4;
    }
    out
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut cursor = 0;
    while let Some(at) = lower[cursor..].find(name) {
        let start = cursor + at;
        let before_ok = start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric();
        let mut after = start + name.len();
        while lower
            .as_bytes()
            .get(after)
            .is_some_and(u8::is_ascii_whitespace)
        {
            after += 1;
        }
        if !before_ok || lower.as_bytes().get(after) != Some(&b'=') {
            cursor = start + name.len();
            continue;
        }
        after += 1;
        while lower
            .as_bytes()
            .get(after)
            .is_some_and(u8::is_ascii_whitespace)
        {
            after += 1;
        }
        let quote = *lower.as_bytes().get(after)?;
        if quote != b'"' && quote != b'\'' {
            cursor = after;
            continue;
        }
        let value_start = after + 1;
        let value_end = tag[value_start..].find(quote as char)? + value_start;
        return Some(unescape_html(&tag[value_start..value_end]));
    }
    None
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// Recover mention ranges on an incoming message's plain `body`.
///
/// Bridges write the display name into both `body` and the pill's label, so the
/// label is found in body order. A label that does not occur in the body (a
/// client that renders the pill differently) is skipped rather than guessed at.
pub fn user_pills(body: &str, formatted_body: &str) -> Vec<UserPill> {
    let mut out = Vec::new();
    let mut cursor = 0;
    for anchor in anchors(formatted_body) {
        let Some(user_id) = user_id_from_href(&anchor.href) else {
            continue;
        };
        let label = anchor.label.trim();
        if label.is_empty() {
            continue;
        }
        let Some(found) = body[cursor..].find(label) else {
            continue;
        };
        let start = cursor + found;
        let end = start + label.len();
        if body.is_char_boundary(start) && body.is_char_boundary(end) {
            out.push(UserPill {
                start,
                end,
                user_id,
            });
            cursor = end;
        }
    }
    out
}

/// Keep only mention ranges the body can still hold (a draft may have been
/// edited or trimmed since the pill was inserted).
pub fn clamp_pills(body: &str, pills: &[PillRange]) -> Vec<PillRange> {
    pills
        .iter()
        .filter(|pill| {
            pill.start < pill.end
                && pill.end <= body.len()
                && body.is_char_boundary(pill.start)
                && body.is_char_boundary(pill.end)
                && !pill.user_id.is_empty()
        })
        .cloned()
        .collect()
}

/// A range in `body` as one mention, for a caller that already knows the id.
pub fn range(start: usize, end: usize, user_id: impl Into<String>) -> PillRange {
    PillRange {
        start,
        end,
        user_id: user_id.into(),
    }
}

/// Sort, drop overlaps and keep the first of each duplicate range.
pub fn sorted(pills: impl IntoIterator<Item = PillRange>) -> Vec<PillRange> {
    let mut pills: Vec<PillRange> = pills.into_iter().collect();
    pills.sort_by_key(|pill| (pill.start, pill.end));
    let mut out: Vec<PillRange> = Vec::with_capacity(pills.len());
    for pill in pills {
        if out.last().is_none_or(|last| last.end <= pill.start) {
            out.push(pill);
        }
    }
    out
}

/// A convenience for tests and callers holding a `Range<usize>`.
pub fn pill_at(body: &str, range: Range<usize>, user_id: &str) -> Option<PillRange> {
    (range.start < range.end
        && range.end <= body.len()
        && body.is_char_boundary(range.start)
        && body.is_char_boundary(range.end))
    .then(|| PillRange {
        start: range.start,
        end: range.end,
        user_id: user_id.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALICE: &str = "@alice:example.org";

    #[test]
    fn a_formatted_body_has_one_anchor_per_pill() {
        let body = "Hi Alice, ping Bob";
        let pills = [range(3, 8, ALICE), range(15, 18, "@bob:example.org")];
        assert_eq!(
            formatted_body(body, &pills),
            "Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, ping \
             <a href=\"https://matrix.to/#/@bob:example.org\">Bob</a>"
        );
    }

    #[test]
    fn text_is_escaped_and_newlines_become_br() {
        let body = "a < b & \"c\"\nnext";
        let html = formatted_body(body, &[]);
        assert_eq!(html, "a &lt; b &amp; &quot;c&quot;<br>next");
    }

    #[test]
    fn a_label_is_escaped_inside_the_anchor() {
        let body = "Hi A&B";
        let pills = [range(3, 6, ALICE)];
        assert_eq!(
            formatted_body(body, &pills),
            "Hi <a href=\"https://matrix.to/#/@alice:example.org\">A&amp;B</a>"
        );
    }

    #[test]
    fn out_of_range_or_overlapping_pills_are_skipped() {
        let body = "hello";
        let pills = [range(9, 12, ALICE), range(2, 2, ALICE), range(1, 3, ALICE)];
        assert_eq!(
            formatted_body(body, &pills),
            "h<a href=\"https://matrix.to/#/@alice:example.org\">el</a>lo"
        );
    }

    #[test]
    fn both_user_link_spellings_parse() {
        assert_eq!(
            user_id_from_href("https://matrix.to/#/@a:b.c"),
            Some("@a:b.c".into())
        );
        assert_eq!(user_id_from_href("matrix:u/a:b.c"), Some("@a:b.c".into()));
        assert_eq!(
            user_id_from_href("https://matrix.to/#/%40a%3Ab.c"),
            Some("@a:b.c".into())
        );
        assert_eq!(
            user_id_from_href("https://matrix.to/#/!room:example.org"),
            None
        );
        assert_eq!(user_id_from_href("https://example.com/@a:b"), None);
    }

    #[test]
    fn an_incoming_pill_lands_on_the_body_label() {
        let body = "Hi Alice, ping";
        let html = "Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, ping";
        assert_eq!(
            user_pills(body, html),
            vec![UserPill {
                start: 3,
                end: 8,
                user_id: ALICE.into()
            }]
        );
    }

    #[test]
    fn incoming_labels_are_unescaped_and_matched_in_order() {
        let body = "Hi A&B, A&B";
        let html = "Hi <a href=\"https://matrix.to/#/@a:b\">A&amp;B</a>, \
                    <a href=\"https://matrix.to/#/@c:d\">A&amp;B</a>";
        let pills = user_pills(body, html);
        assert_eq!(pills.len(), 2);
        assert_eq!((pills[0].start, pills[0].end), (3, 6));
        assert_eq!((pills[1].start, pills[1].end), (8, 11));
    }

    #[test]
    fn anchors_are_found_regardless_of_attribute_order_and_quotes() {
        let html = "<a target=\"_blank\" href='https://matrix.to/#/@a:b'>A</a>";
        assert_eq!(
            anchors(html),
            vec![Anchor {
                href: "https://matrix.to/#/@a:b".into(),
                label: "A".into()
            }]
        );
    }

    #[test]
    fn a_missing_label_is_not_guessed() {
        let pills = user_pills(
            "Hello there",
            "<a href=\"https://matrix.to/#/@a:b\">Alice</a>",
        );
        assert!(pills.is_empty());
    }

    #[test]
    fn clamping_drops_what_the_body_cannot_hold() {
        let body = "Hi Alice";
        let pills = [range(3, 99, ALICE), range(3, 8, ALICE)];
        assert_eq!(clamp_pills(body, &pills), vec![range(3, 8, ALICE)]);
    }
}
