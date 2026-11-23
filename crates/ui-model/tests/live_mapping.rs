//! P8: the shared live mapper over recorded Beeper event JSON.
//!
//! The fixture is synthetic (no account data): one room's events with the
//! Beeper extensions the port must render — per-message profiles, a bundled
//! link preview whose `og:image` is encrypted, an edited attachment
//! (`m.new_content`), `com.beeper.message_send_status`, a sticker, a redaction
//! that keeps its reactions, and a membership notice.
//!
//! Everything here runs without a session, a homeserver or a window.

use booplet_ui_model::live_diff::{SourceDiff, TimelineChange, TimelineWindow};
use booplet_ui_model::live_map::{
    EventInput, Kind, MapContext, ReactionInput, ReplyInput, SendState, kind_from_json, map_event,
};
use booplet_ui_model::model::{Avatar, Media, Msg, Network, Tick};
use serde_json::Value;

const RICH: &str = include_str!("fixtures/live/rich.json");

fn fixture() -> Value {
    serde_json::from_str(RICH).expect("fixture JSON")
}

fn ctx(doc: &Value) -> MapContext {
    let mut ctx = MapContext::new(
        doc["me"].as_str().expect("me"),
        Network::from_bridge_id(doc["network"].as_str().expect("network")),
    );
    if let Some(names) = doc["names"].as_object() {
        for (id, name) in names {
            if let Some(name) = name.as_str() {
                ctx.names.insert(id.clone(), name.to_owned());
            }
        }
    }
    ctx
}

fn events(doc: &Value) -> Vec<EventInput> {
    doc["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(input)
        .collect()
}

fn input(event: &Value) -> EventInput {
    let raw = &event["raw"];
    let kind = match event["sdk_kind"].as_str() {
        Some("redacted") => Kind::Redacted,
        Some("utd") => Kind::UnableToDecrypt,
        Some("read_marker") => Kind::ReadMarker,
        Some("start") => Kind::Start,
        Some("hidden") => Kind::Hidden,
        // The fixture's redaction carries empty content, so the JSON inferrer
        // would call it a text message; the SDK reports the typed kind.
        _ => kind_from_json(raw),
    };
    EventInput {
        event_id: raw["event_id"].as_str().unwrap_or_default().to_owned(),
        sender_id: raw["sender"].as_str().unwrap_or_default().to_owned(),
        sender_name: event["sender_name"].as_str().map(str::to_owned),
        avatar: event["avatar_url"].as_str().map(Avatar::plain),
        own: event["own"].as_bool().unwrap_or(false),
        timestamp_ms: raw["origin_server_ts"].as_i64().unwrap_or(0),
        kind,
        send_state: match event["send_state"].as_str() {
            Some("not_sent") => SendState::NotSentYet,
            Some("failed") => SendState::Failed,
            Some("sent") => SendState::Sent,
            _ => SendState::None,
        },
        read_by_others: event["read_by_others"].as_bool().unwrap_or(false),
        reactions: event["reactions"]
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|reaction| ReactionInput {
                        emoji: reaction["emoji"].as_str().unwrap_or_default().to_owned(),
                        senders: reaction["senders"]
                            .as_array()
                            .map(|senders| {
                                senders
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        reply: event["reply"].as_object().map(|reply| ReplyInput {
            sender: reply
                .get("sender")
                .and_then(Value::as_str)
                .map(str::to_owned),
            excerpt: reply
                .get("excerpt")
                .and_then(Value::as_str)
                .map(str::to_owned),
            event_id: reply
                .get("event_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
    }
}

#[test]
fn recorded_beeper_events_map_to_rich_rows() {
    let doc = fixture();
    let ctx = ctx(&doc);
    let (_window, rows) = TimelineWindow::from_inputs(ctx.clone(), events(&doc));

    // The send-status report is consumed, not drawn.
    let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "$text1:beeper.com",
            "$image1:beeper.com",
            "$own1:beeper.com",
            "$sticker1:beeper.com",
            "$gone1:beeper.com",
            "$join1:beeper.com",
        ]
    );

    // Per-message profile wins over the member name, the bridge prefix is
    // stripped, and the bundled preview (with its encrypted image) is mapped.
    let text = &rows[0];
    assert_eq!(text.sender, "Deploy Bot");
    assert_eq!(text.body, "shipped v1.2\nAll checks green.");
    assert_eq!(
        text.sender_avatar
            .as_ref()
            .map(|avatar| avatar.mxc.as_str()),
        Some("mxc://beeper.com/bot-avatar")
    );
    let preview = text.link_preview.as_ref().expect("link preview");
    assert_eq!(preview.title, "Release v1.2");
    assert_eq!(preview.domain, "Example");
    let image = preview.image.as_ref().expect("preview image");
    assert!(image.is_encrypted());
    assert!((image.aspect - 0.525).abs() < 1e-6);
    assert_eq!(image.blurhash.as_deref(), Some("LEHV6nWB"));
    assert_eq!(text.reactions.len(), 2);
    assert_eq!(text.reactions[0].emoji, "👍");
    assert_eq!(text.reactions[0].count, 2);
    // Reaction senders resolve to display names through the context's member
    // store; this account reads as "You", exactly as the who-reacted list shows.
    assert_eq!(
        text.reactions[0].senders,
        ["You", "Maya Chen"],
        "the live mapper names who reacted"
    );
    assert_eq!(text.reactions[1].senders, ["Maya Chen"]);
    assert!(text.reactions[0].mine);
    assert!(!text.reactions[1].mine);
    let reply = text.reply.as_ref().expect("reply");
    assert_eq!(reply.sender, "Maya Chen");
    assert_eq!(reply.excerpt, "Is the release out?");
    assert_eq!(reply.event_id.as_deref(), Some("$quote:beeper.com"));
    assert_eq!(text.tick, Tick::None, "not ours, so no tick");

    // The attachment arrives as an edit: the media URL exists only in
    // `m.new_content`, and the stored thumbnail comes along.
    let photo = &rows[1];
    assert_eq!(photo.media, Media::Image);
    assert!(photo.edited);
    assert_eq!(photo.body, "31da.jpg");
    assert_eq!(
        photo
            .sender_avatar
            .as_ref()
            .map(|avatar| avatar.mxc.as_str()),
        Some("mxc://beeper.com/avatar-maya")
    );
    let spec = photo.media_spec.as_ref().expect("media spec");
    assert_eq!(spec.mxc, "mxc://local.beeper.com/abc");
    assert!(spec.is_encrypted());
    assert!((spec.aspect - 4.0 / 3.0).abs() < 1e-6);
    assert_eq!(spec.blurhash.as_deref(), Some("LKO2?U%2Tw=w]~RBVZRi"));
    assert_eq!(spec.mimetype.as_deref(), Some("image/jpeg"));
    assert_eq!(spec.size, Some(987_654));
    let thumb = spec.thumbnail.as_ref().expect("stored thumbnail");
    assert_eq!(thumb.mxc, "mxc://local.beeper.com/thumb");
    assert_eq!((thumb.width, thumb.height), (320, 427));

    // A SUCCESS report with delivered_to_users is a delivered tick, and it
    // patches the row that arrived before it.
    assert_eq!(rows[2].tick, Tick::Delivered);

    // Stickers carry a spec like other media.
    assert_eq!(rows[3].media, Media::Sticker);
    let sticker = rows[3].media_spec.as_ref().expect("sticker spec");
    assert_eq!(sticker.mxc, "mxc://beeper.com/sticker");
    assert!((sticker.aspect - 1.0).abs() < f32::EPSILON);

    // A redacted body keeps the reaction pills it was given.
    assert!(rows[4].redacted);
    assert_eq!(rows[4].reactions.len(), 1);
    assert!(rows[4].reactions[0].mine);
    assert_eq!(rows[4].reactions[0].senders, ["You"]);

    // Membership is a centred notice, not a bubble.
    assert!(rows[5].notice);
    assert_eq!(rows[5].body, "Sam joined the chat");
}

#[test]
fn a_send_status_alone_maps_to_a_tick_and_no_row() {
    let doc = fixture();
    let status = events(&doc)
        .into_iter()
        .find(|input| matches!(input.kind, Kind::SendStatus { .. }))
        .expect("status event");
    let mapped = map_event(&status, &ctx(&doc), &Default::default());
    assert!(mapped.row.is_none());
    assert_eq!(
        mapped.tick,
        Some(("$own1:beeper.com".to_owned(), Tick::Delivered))
    );
}

/// The window's incremental changes must be indistinguishable from re-mapping
/// the whole page: the UI applies changes, this test applies them to a plain
/// vector and compares against the window's own rows.
#[test]
fn incremental_changes_equal_a_full_remap() {
    let doc = fixture();
    let ctx = ctx(&doc);
    let all = events(&doc);
    let (mut window, first) = TimelineWindow::from_inputs(ctx.clone(), all[..2].iter().cloned());
    let mut shown = first;
    assert_eq!(shown.len(), 2);

    let diffs = vec![
        SourceDiff::PushBack {
            value: all[2].clone(),
        },
        SourceDiff::PushBack {
            value: all[3].clone(),
        },
        SourceDiff::Set {
            index: 2,
            value: EventInput {
                kind: Kind::Message {
                    content: serde_json::json!({"msgtype": "m.text", "body": "On it now."}),
                    edited: true,
                },
                ..all[2].clone()
            },
        },
        SourceDiff::Append {
            values: all[4..].to_vec(),
        },
        SourceDiff::Remove { index: 0 },
    ];

    let mut saw_tick = false;
    for diff in diffs {
        let changes = window.apply(diff);
        saw_tick |= changes
            .iter()
            .any(|change| matches!(change, TimelineChange::Tick { .. }));
        apply_changes(&mut shown, &changes);
        assert_eq!(shown, window.rows(), "incremental rows diverged");
    }
    assert!(saw_tick, "the status report patched a row in place");
    assert!(!shown.iter().any(|row| row.id == "$text1:beeper.com"));
    assert!(shown.iter().any(|row| row.id == "$sticker1:beeper.com"));
    assert_eq!(shown.len(), 5);
}

fn apply_changes(rows: &mut Vec<Msg>, changes: &[TimelineChange]) {
    for change in changes {
        match change {
            TimelineChange::Replace(next) => *rows = next.clone(),
            TimelineChange::Insert { at, rows: new } => {
                let at = (*at).min(rows.len());
                rows.splice(at..at, new.iter().cloned());
            }
            TimelineChange::Remove { at, len } => {
                let end = (at + len).min(rows.len());
                if *at < end {
                    rows.drain(*at..end);
                }
            }
            TimelineChange::Update { at, msg } => {
                assert!(rows.get(*at).is_some(), "update past the end");
                if let Some(slot) = rows.get_mut(*at) {
                    *slot = msg.clone();
                }
            }
            TimelineChange::Tick { event_id, tick } => {
                if let Some(row) = rows.iter_mut().find(|row| &row.id == event_id) {
                    row.tick = *tick;
                }
            }
        }
    }
}

#[test]
fn a_mention_is_a_pill_range_on_the_body_and_mine_when_it_names_me() {
    let content = serde_json::json!({
        "msgtype": "m.text",
        "body": "Hi Alice, ping Me",
        "format": "org.matrix.custom.html",
        "formatted_body": "Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, \
                           ping <a href=\"https://matrix.to/#/@me:example.org\">Me</a>",
        "m.mentions": {"user_ids": ["@alice:example.org", "@me:example.org"]}
    });
    let mut input = EventInput::message("$mention", content);
    input.sender_id = "@alice:example.org".to_owned();
    let ctx = MapContext::new("@me:example.org", Network::WhatsApp);
    let row = map_event(&input, &ctx, &Default::default())
        .row
        .expect("a message row");
    assert_eq!(row.body, "Hi Alice, ping Me");
    assert_eq!(row.mentions.len(), 2);
    assert_eq!(&row.body[3..8], "Alice");
    assert_eq!(row.mentions[0].user_id, "@alice:example.org");
    assert!(!row.mentions[0].mine);
    assert!(
        row.mentions[1].mine,
        "a pill naming this account is the highlight"
    );
    assert_eq!(&row.body[15..17], "Me");
}

#[test]
fn an_emote_prefix_shifts_mention_ranges_with_the_text() {
    let content = serde_json::json!({
        "msgtype": "m.emote",
        "body": "waves at Alice",
        "format": "org.matrix.custom.html",
        "formatted_body": "waves at <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>"
    });
    let input = EventInput::message("$emote", content);
    let ctx = MapContext::new("@me:example.org", Network::Signal);
    let row = map_event(&input, &ctx, &Default::default())
        .row
        .expect("a message row");
    assert_eq!(row.body, "* waves at Alice");
    assert_eq!(row.mentions.len(), 1);
    assert_eq!(&row.body[11..16], "Alice");
}
