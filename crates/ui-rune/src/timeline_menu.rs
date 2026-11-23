//! The message menu, the reaction picker, the "who reacted" list and the source
//! sheet: their state and the data they show.
//!
//! The popovers themselves are views (`view::timeline_menu`); this module is
//! plain data so the rules are unit-testable without a runtime: which URL a
//! message offers, what its source JSON is, and which names a mock reaction
//! stands for. One [`Menus`] value groups every message-scoped popover, so
//! Escape's layer stack, a chat switch and a missing message can close them all
//! through one function.

use booplet_ui_model::model::{Chat, Media, Msg, Reaction, Tick};

use crate::app::AppState;

/// Beeper's six quick reactions, in the order the GTK popover and context menu
/// show them.
pub const QUICK: [&str; 6] = ["❤️", "👍", "😂", "🎉", "😮", "😢"];

/// Everything a message can open above the timeline.
#[derive(Clone, Debug, Default)]
pub struct Menus {
    /// The context menu's message.
    pub message: Option<String>,
    /// The reaction picker's message.
    pub picker: Option<String>,
    /// The "who reacted" popover's reaction.
    pub reactors: Option<Reactors>,
    /// The source sheet's message.
    pub source: Option<String>,
}

/// One reaction chip's people list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reactors {
    pub msg_id: String,
    pub emoji: String,
    /// Opened by a secondary press (or the Menu key): pointer leave must not
    /// close it, and Escape is the way out.
    pub pinned: bool,
}

impl Menus {
    /// Close everything a chat switch or a missing message invalidates.
    pub fn close(&mut self) {
        self.message = None;
        self.picker = None;
        self.reactors = None;
        self.source = None;
    }

    pub fn any(&self) -> bool {
        self.message.is_some()
            || self.picker.is_some()
            || self.reactors.is_some()
            || self.source.is_some()
    }

    /// Drop a popover whose message left the timeline (a redaction, a chat
    /// switch, a page replaced by a live reset).
    pub fn prune(&mut self, timeline: &[Msg]) -> bool {
        let exists = |id: &str| timeline.iter().any(|m| m.id == id);
        let mut changed = false;
        if self.message.as_deref().is_some_and(|id| !exists(id)) {
            self.message = None;
            changed = true;
        }
        if self.picker.as_deref().is_some_and(|id| !exists(id)) {
            self.picker = None;
            changed = true;
        }
        if self.reactors.as_ref().is_some_and(|r| !exists(&r.msg_id)) {
            self.reactors = None;
            changed = true;
        }
        if self.source.as_deref().is_some_and(|id| !exists(id)) {
            self.source = None;
            changed = true;
        }
        changed
    }
}

/// The key of a message menu's first item, in paint order: the first quick
/// reaction when the account can react, else Reply. The menu requests focus on
/// it when opened from the keyboard/toolbar (booplet-x0u); the view builds the
/// same keys, and `tests/timeline_menu.rs` presses the chord.
pub fn first_item_key(can_react: bool, msg_id: &str) -> String {
    if can_react {
        format!("{msg_id}-quick-{}", QUICK[0])
    } else {
        format!("{msg_id}-reply")
    }
}

/// The first URL a message offers: an inline link, else its preview's URL.
/// Mirrors the GTK menu's `Copy link` / `Open link` condition.
pub fn first_link(msg: &Msg) -> Option<String> {
    if let Some((_, url)) = crate::timeline_bubble::links_in(&msg.body).first() {
        return Some(url.clone());
    }
    msg.link_preview
        .as_ref()
        .map(|preview| {
            if preview.url.is_empty() {
                format!("https://{}", preview.domain)
            } else {
                preview.url.clone()
            }
        })
        .filter(|url| !url.is_empty())
}

fn tick_name(tick: Tick) -> &'static str {
    match tick {
        Tick::None => "none",
        Tick::Sending => "sending",
        Tick::Sent => "sent",
        Tick::Delivered => "delivered",
        Tick::Read => "read",
        Tick::Failed => "failed",
    }
}

fn media_name(media: Media) -> &'static str {
    match media {
        Media::None => "text",
        Media::Image => "image",
        Media::Video => "video",
        Media::Voice => "voice",
        Media::File => "file",
        Media::Sticker => "sticker",
    }
}

/// The source sheet's body: the event as the client models it, pretty JSON.
///
/// It is a *view* of `Msg`, not the raw Matrix event (the live adapter does not
/// keep the source), and it never includes a session token or a key.
pub fn source_json(msg: &Msg) -> String {
    let reactions: Vec<serde_json::Value> = msg
        .reactions
        .iter()
        .map(|r| {
            serde_json::json!({
                "emoji": r.emoji,
                "count": r.count,
                "mine": r.mine,
                "senders": r.senders,
            })
        })
        .collect();
    let reply = msg.reply.as_ref().map(|reply| {
        serde_json::json!({
            "sender": reply.sender,
            "excerpt": reply.excerpt,
            "event_id": reply.event_id,
        })
    });
    let preview = msg.link_preview.as_ref().map(|preview| {
        serde_json::json!({
            "title": preview.title,
            "domain": preview.domain,
            "url": preview.url,
        })
    });
    let text = msg.body.clone();
    let words = text.split_whitespace().count();
    let value = serde_json::json!({
        "event_id": msg.id,
        "sender": msg.sender,
        "sender_id": msg.sender_id,
        "mine": msg.mine,
        "body": text,
        "characters": msg.body.chars().count(),
        "words": words,
        "timestamp": msg.ts,
        "day": msg.day,
        "media": media_name(msg.media),
        "delivery": tick_name(msg.tick),
        "edited": msg.edited,
        "redacted": msg.redacted,
        "undecryptable": msg.utd,
        "reactions": reactions,
        "reply": reply,
        "link_preview": preview,
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
}

/// A compact first name, the way the typing row and reactor list read.
pub fn short_name(name: &str) -> String {
    name.split_whitespace().next().unwrap_or(name).to_string()
}

/// The people a reaction chip stands for, in display order.
///
/// A [`Reaction`] carries its senders' display names now, so a live chip names
/// the people who reacted instead of "You" plus a count. The names are already
/// display-ready: the live mapper resolves member ids through the room's joined
/// member store and writes "You" for this account. A reaction without senders
/// (an older fixture) falls back to the deterministic mock roster below.
pub fn reactor_names(
    s: &AppState,
    chat: Option<&Chat>,
    msg: &Msg,
    reaction: &Reaction,
) -> Vec<(String, bool)> {
    let total = reaction.count as usize;
    if !reaction.senders.is_empty() {
        let mut out: Vec<(String, bool)> = reaction
            .senders
            .iter()
            .map(|name| (name.clone(), name == "You"))
            .collect();
        // A source whose count outran its list (or a fixture that only kept a
        // few) still reports the whole chip: the remainder is a count, never an
        // invented person.
        if out.len() < total {
            let rest = total - out.len();
            out.push((
                format!("{rest} {}", if rest == 1 { "person" } else { "people" }),
                false,
            ));
        }
        out.truncate(total.max(1));
        return out;
    }

    let mut out: Vec<(String, bool)> = Vec::new();
    if reaction.mine {
        out.push(("You".to_string(), true));
    }
    if s.backend.is_live() {
        if out.len() < total {
            let rest = total - out.len();
            out.push((
                format!("{rest} {}", if rest == 1 { "person" } else { "people" }),
                false,
            ));
        }
        return out;
    }

    // The mock's roster: the chat's own people first (the sender makes sense
    // for the first chip), then a small fixed cast so a count above the roster
    // still reads as names.
    let mut pool: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        let short = short_name(name);
        if short.is_empty() || short == "You" {
            return;
        }
        if !pool.iter().any(|existing| existing == &short) {
            pool.push(short);
        }
    };
    if !msg.mine {
        add(&msg.sender);
    }
    if let Some(chat) = chat {
        if chat.is_dm {
            add(&chat.name);
        }
        for name in &chat.member_names {
            add(name);
        }
    }
    for name in ["Maya", "Tom", "Priya", "Sam"] {
        add(name);
    }
    // The message's own sender leads (they are the likeliest reactor), then the
    // chat roster in order. A count above the roster is filled with a neutral
    // "Someone" rather than repeating a person.
    let need = total.saturating_sub(out.len());
    for k in 0..pool.len().min(need) {
        let name = pool[k].clone();
        if !out.iter().any(|(existing, _)| existing == &name) {
            out.push((name, false));
        }
    }
    while out.len() < total {
        out.push(("Someone".to_string(), false));
    }
    out
}

#[cfg(all(test, not(feature = "live")))]
mod tests {
    use super::*;

    fn message() -> Msg {
        let mut msg = Msg::new(
            "m1",
            "Maya Chen",
            "see https://example.com/a, thanks",
            false,
            10,
        );
        msg.reactions = vec![Reaction {
            emoji: "❤️".into(),
            count: 3,
            mine: true,
            senders: vec!["You".into(), "Maya".into(), "Tom".into()],
        }];
        msg
    }

    #[test]
    fn the_first_link_is_the_inline_url_without_sentence_punctuation() {
        assert_eq!(
            first_link(&message()).as_deref(),
            Some("https://example.com/a")
        );
        let mut preview = Msg::new("m2", "Tom", "look", false, 10);
        preview.link_preview = Some(booplet_ui_model::model::LinkPreview {
            title: "Example".into(),
            domain: "example.com".into(),
            description: String::new(),
            url: "https://example.com/card".into(),
            image: None,
            seed: 1,
        });
        assert_eq!(
            first_link(&preview).as_deref(),
            Some("https://example.com/card")
        );
        assert_eq!(first_link(&Msg::new("m3", "Tom", "plain", false, 10)), None);
    }

    #[test]
    fn the_source_json_is_valid_and_holds_the_event_fields() {
        let json = source_json(&message());
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(value["event_id"], "m1");
        assert_eq!(value["body"], "see https://example.com/a, thanks");
        assert_eq!(value["reactions"][0]["emoji"], "❤️");
        assert_eq!(value["reactions"][0]["count"], 3);
        assert_eq!(value["reactions"][0]["senders"][0], "You");
        assert_eq!(value["media"], "text");
        assert_eq!(value["delivery"], "none");
    }

    #[test]
    fn mock_reactors_start_with_you_and_the_sender() {
        let state = AppState::fixture();
        let msg = message();
        let names = reactor_names(&state, None, &msg, &msg.reactions[0]);
        assert_eq!(names.first().map(|n| n.0.as_str()), Some("You"));
        assert!(names.iter().any(|(name, mine)| name == "Maya" && !mine));
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn the_senders_list_is_the_who_reacted_list() {
        // A live reaction carries display names; the popover must read them, not
        // fall back to "You + N people". The mapper writes "You" for this
        // account, which is the row the list accents.
        let state = AppState::fixture();
        let mut msg = message();
        msg.reactions[0].mine = true;
        msg.reactions[0].count = 3;
        msg.reactions[0].senders = vec!["You".into(), "Maya Chen".into(), "Priya Raman".into()];
        let names = reactor_names(&state, None, &msg, &msg.reactions[0]);
        assert_eq!(
            names,
            vec![
                ("You".to_string(), true),
                ("Maya Chen".to_string(), false),
                ("Priya Raman".to_string(), false),
            ]
        );
    }

    #[test]
    fn pruning_drops_popovers_whose_message_left() {
        let mut menus = Menus::default();
        menus.message = Some("gone".into());
        menus.source = Some("here".into());
        assert!(menus.prune(&[Msg::new("here", "Maya", "x", false, 1)]));
        assert!(menus.message.is_none());
        assert_eq!(menus.source.as_deref(), Some("here"));
    }
}
