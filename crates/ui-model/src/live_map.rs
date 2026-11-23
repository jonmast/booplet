//! The shared live-event mapper: Matrix/Beeper event JSON → [`crate::model::Msg`].
//!
//! This is the converged form of the retired GTK app's `Mapper`.
//! It is pure: no Matrix client, no timeline handle, no thread. `ui-model`'s live
//! adapter decodes an SDK timeline item into [`EventInput`] and calls
//! [`map_event`]; fixture tests build the same [`EventInput`] from recorded JSON
//! with [`kind_from_json`], so the Beeper content extensions (edits, per-message
//! profiles, send status, link previews, media specs) are tested without a
//! session or a homeserver.
//!
//! Read-only: nothing here produces an outgoing event.

use std::collections::HashMap;

use serde_json::Value;

use crate::model::{
    Avatar, EncryptedFile, LinkPreview, Media, MediaSpec, MediaThumb, Mention, Msg, Network,
    Reaction, ReplyRef, Tick,
};

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// The send state of an own event, mirroring matrix-sdk-ui's `EventSendState`
/// without the dependency.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SendState {
    #[default]
    None,
    NotSentYet,
    Sent,
    Failed,
}

/// What one source-timeline item is, after the SDK has resolved its type.
#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    /// A room message. `content` is the *effective* content (an edit's
    /// `m.new_content` already applied).
    Message {
        content: Value,
        edited: bool,
    },
    Sticker {
        content: Value,
    },
    Redacted,
    UnableToDecrypt,
    /// `com.beeper.message_send_status`, consumed as a tick for another row.
    SendStatus {
        target: String,
        tick: Tick,
    },
    /// A membership change notice, already worded.
    Membership(String),
    /// "New messages" (matrix-sdk's read-marker virtual item).
    ReadMarker,
    /// "Beginning of conversation".
    Start,
    /// A date divider, state event or anything else the view does not draw.
    Hidden,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReactionInput {
    pub emoji: String,
    pub senders: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReplyInput {
    pub sender: Option<String>,
    pub excerpt: Option<String>,
    pub event_id: Option<String>,
}

/// Everything the mapper needs from one timeline item, in plain data.
#[derive(Clone, PartialEq, Debug)]
pub struct EventInput {
    pub event_id: String,
    pub sender_id: String,
    /// Display name from the room-member profile, when it is ready.
    pub sender_name: Option<String>,
    /// Avatar from the room-member profile or the event's per-message profile,
    /// plain or encrypted (`avatar_file`).
    pub avatar: Option<Avatar>,
    /// Sent by this account (bubble on the right, ticks).
    pub own: bool,
    /// Milliseconds since the epoch.
    pub timestamp_ms: i64,
    pub kind: Kind,
    pub send_state: SendState,
    /// Another user's read receipt is on this event.
    pub read_by_others: bool,
    pub reactions: Vec<ReactionInput>,
    pub reply: Option<ReplyInput>,
}

impl EventInput {
    /// A plain message input; tests fill the metadata in.
    pub fn message(event_id: impl Into<String>, content: Value) -> EventInput {
        EventInput {
            event_id: event_id.into(),
            sender_id: String::new(),
            sender_name: None,
            avatar: None,
            own: false,
            timestamp_ms: 0,
            kind: Kind::Message {
                content,
                edited: false,
            },
            send_state: SendState::None,
            read_by_others: false,
            reactions: Vec::new(),
            reply: None,
        }
    }
}

/// The account and network the open room belongs to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MapContext {
    /// Our own Matrix user id (`@me:beeper.com`); marks `mine` reactions.
    pub me: String,
    pub network: Network,
    /// The room's joined members by user id, for names the SDK event does not
    /// carry: reaction senders are ids, and "who reacted" needs the profile name.
    pub names: HashMap<String, String>,
}

impl MapContext {
    /// A context with no member names yet (the adapter fills them once the room
    /// is open). Tests use it too; a reaction then falls back to the localpart.
    pub fn new(me: impl Into<String>, network: Network) -> MapContext {
        MapContext {
            me: me.into(),
            network,
            names: HashMap::new(),
        }
    }
}

/// One mapped item. `row` is `None` for source items the view does not draw;
/// `tick` is set by a send-status event for a row that may already be on screen.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Mapped {
    pub row: Option<Msg>,
    pub tick: Option<(String, Tick)>,
}

// ---------------------------------------------------------------------------
// Mapping
// ---------------------------------------------------------------------------

/// Map one decoded item to a row.
pub fn map_event(input: &EventInput, ctx: &MapContext, statuses: &HashMap<String, Tick>) -> Mapped {
    let ts = input.timestamp_ms.div_euclid(1000);
    match &input.kind {
        Kind::SendStatus { target, tick } => Mapped {
            row: None,
            tick: Some((target.clone(), *tick)),
        },
        Kind::Hidden => Mapped::default(),
        Kind::ReadMarker => Mapped {
            row: Some(read_marker_row()),
            tick: None,
        },
        Kind::Start => Mapped {
            row: Some(notice("virtual:start", "Beginning of conversation", ts)),
            tick: None,
        },
        Kind::Membership(text) => {
            let mut msg = Msg::new(
                input.event_id.clone(),
                sender_name(input, None),
                text.clone(),
                false,
                ts,
            );
            msg.sender_id = Some(input.sender_id.clone());
            msg.notice = true;
            Mapped {
                row: Some(msg),
                tick: None,
            }
        }
        Kind::Redacted => {
            let mut msg = base_row(input, ts);
            msg.redacted = true;
            msg.reactions = reactions(input, ctx);
            msg.tick = tick_for(input, ctx, statuses);
            Mapped {
                row: Some(msg),
                tick: None,
            }
        }
        Kind::UnableToDecrypt => {
            let mut msg = base_row(input, ts);
            msg.body = "Waiting for message keys".to_owned();
            msg.utd = true;
            msg.tick = tick_for(input, ctx, statuses);
            Mapped {
                row: Some(msg),
                tick: None,
            }
        }
        Kind::Sticker { content } => {
            let mut msg = base_row(input, ts);
            msg.media = Media::Sticker;
            msg.media_spec = media_spec(content, Media::Sticker);
            msg.forward = crate::forward::ForwardContent::from_sticker(content);
            msg.tick = tick_for(input, ctx, statuses);
            Mapped {
                row: Some(msg),
                tick: None,
            }
        }
        Kind::Message { content, edited } => {
            let mut msg = base_row(input, ts);
            let (profile_name, profile_avatar, has_fallback) = per_message_profile(content);
            msg.sender = profile_name
                .clone()
                .unwrap_or_else(|| sender_name(input, input.sender_name.as_deref()));
            msg.sender_avatar = profile_avatar.or_else(|| input.avatar.clone());
            let mut body = content
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if has_fallback {
                body = strip_profile_fallback(&body, &msg.sender);
            }
            // Mentions are matrix.to user pills in `formatted_body`; the bridge
            // also writes the display name into `body`, which is where the span
            // is placed. Recover them before the emote prefix shifts the text.
            let mut mentions = content
                .get("formatted_body")
                .and_then(Value::as_str)
                .map(|html| mentions_in(&body, html, &ctx.me))
                .unwrap_or_default();
            let (media, duration) = media_kind(content);
            if content.get("msgtype").and_then(Value::as_str) == Some("m.emote") {
                body = format!("* {body}");
                for mention in &mut mentions {
                    mention.start += 2;
                    mention.end += 2;
                }
            }
            msg.media = media;
            msg.media_spec = media_spec(content, media);
            if let Some(spec) = &mut msg.media_spec {
                spec.duration_ms = duration;
            }
            msg.body = body;
            msg.mentions = mentions;
            msg.edited = *edited;
            msg.reactions = reactions(input, ctx);
            msg.reply = reply_ref(input.reply.as_ref());
            msg.link_preview = link_preview(content);
            // The effective content (an edit's `m.new_content` already applied)
            // is the source of a forward: body, HTML body, mentions, and the
            // media `url`/`file` all travel, without the relation envelope.
            msg.forward = crate::forward::ForwardContent::from_message(content);
            msg.tick = tick_for(input, ctx, statuses);
            Mapped {
                row: Some(msg),
                tick: None,
            }
        }
    }
}

/// Mention ranges on a message body, with `mine` set for this account.
fn mentions_in(body: &str, formatted_body: &str, me: &str) -> Vec<Mention> {
    booplet_core::mentions::user_pills(body, formatted_body)
        .into_iter()
        .map(|pill| Mention {
            start: pill.start,
            end: pill.end,
            mine: pill.user_id == me,
            user_id: pill.user_id,
        })
        .collect()
}

fn notice(id: &str, body: &str, ts: i64) -> Msg {
    let mut msg = Msg::new(id, "", body, false, ts);
    msg.notice = true;
    msg
}

/// The generated "New messages" divider.
///
/// The live window does not draw matrix-sdk's virtual read-marker item at its
/// source position: that position is a source-vector anchor, and the rows the
/// client skips (delivery reports) or sends itself would leave the divider
/// stranded at the bottom or frozen above newer, already-read rows. The window
/// places this row against the visible rows instead; [`map_event`] returns it
/// for callers that map a page without the window.
pub fn read_marker_row() -> Msg {
    notice("virtual:read-marker", "New messages", 0)
}

/// The parts every row shares: id, sender identity, timestamp.
fn base_row(input: &EventInput, ts: i64) -> Msg {
    let mut msg = Msg::new(
        input.event_id.clone(),
        sender_name(input, input.sender_name.as_deref()),
        "",
        input.own,
        ts,
    );
    msg.sender_id = Some(input.sender_id.clone());
    msg.sender_avatar = input.avatar.clone();
    msg
}

fn sender_name(input: &EventInput, ready: Option<&str>) -> String {
    if input.own {
        return "You".to_owned();
    }
    if let Some(name) = ready.filter(|n| !n.trim().is_empty()) {
        return name.to_owned();
    }
    let local = localpart(&input.sender_id);
    let mut chars = local.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Unknown".to_owned(),
    }
}

fn reactions(input: &EventInput, ctx: &MapContext) -> Vec<Reaction> {
    input
        .reactions
        .iter()
        .take(6)
        .map(|group| Reaction {
            emoji: group.emoji.clone(),
            count: group.senders.len() as u32,
            mine: group.senders.iter().any(|u| u == &ctx.me),
            senders: group
                .senders
                .iter()
                .map(|id| {
                    if id == &ctx.me {
                        "You".to_owned()
                    } else {
                        ctx.names
                            .get(id)
                            .cloned()
                            .unwrap_or_else(|| localpart(id).to_owned())
                    }
                })
                .collect(),
        })
        .collect()
}

fn reply_ref(reply: Option<&ReplyInput>) -> Option<ReplyRef> {
    let reply = reply?;
    Some(ReplyRef {
        sender: reply.sender.clone().unwrap_or_default(),
        excerpt: reply
            .excerpt
            .clone()
            .unwrap_or_else(|| "…".to_owned())
            .replace('\n', " "),
        event_id: reply.event_id.clone(),
    })
}

/// The delivery tick for an own event: send state first, then read receipts,
/// then the newest `com.beeper.message_send_status`, then a plain sent tick.
pub fn tick_for(input: &EventInput, ctx: &MapContext, statuses: &HashMap<String, Tick>) -> Tick {
    if !input.own {
        return Tick::None;
    }
    match input.send_state {
        SendState::Failed => Tick::Failed,
        SendState::NotSentYet => Tick::Sending,
        SendState::Sent | SendState::None => {
            if input.read_by_others && ctx.network.reads_receipts() {
                Tick::Read
            } else {
                statuses.get(&input.event_id).copied().unwrap_or(Tick::Sent)
            }
        }
    }
}

/// Newest status report wins, except that a confirmed delivery is not
/// downgraded by a later "sent" report (Beeper protocol §4.1).
pub fn merge_tick(old: Tick, new: Tick) -> Tick {
    match (old, new) {
        (Tick::Read, _) => old,
        (Tick::Delivered, Tick::Sent | Tick::Sending | Tick::None) => old,
        (Tick::Sent, Tick::Sending) => old,
        _ => new,
    }
}

// ---------------------------------------------------------------------------
// Beeper content extensions
// ---------------------------------------------------------------------------

/// The effective content of an event: an edit carries the real content under
/// `m.new_content`. Bridges use edits for late attachments, so every consumer
/// (media, blurhash, previews, profiles) must read this copy.
pub fn effective_content(raw: &Value) -> Value {
    let content = raw.get("content").cloned().unwrap_or(Value::Null);
    content
        .get("m.new_content")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(content)
}

/// Parse `com.beeper.message_send_status` content into `(target, tick)`.
///
/// `PENDING` maps to [`Tick::Sending`]: the timeline shows a pending clock, not
/// a sent tick, until the bridge reports `SUCCESS`.
pub fn send_status(content: &Value) -> Option<(String, Tick)> {
    let target = content
        .get("m.relates_to")?
        .get("event_id")?
        .as_str()?
        .to_owned();
    let status = content.get("status")?.as_str()?;
    let tick = match status {
        "SUCCESS" => {
            let delivered = content
                .get("delivered_to_users")
                .and_then(|v| v.as_array())
                .is_some_and(|a| !a.is_empty());
            if delivered {
                Tick::Delivered
            } else {
                Tick::Sent
            }
        }
        "PENDING" => Tick::Sending,
        "FAIL_RETRIABLE" | "FAIL_PERMANENT" => Tick::Failed,
        _ => Tick::Sent,
    };
    Some((target, tick))
}

/// `(displayname, avatar, has_fallback)` from `com.beeper.per_message_profile`.
pub fn per_message_profile(content: &Value) -> (Option<String>, Option<Avatar>, bool) {
    let Some(profile) = content.get("com.beeper.per_message_profile") else {
        return (None, None, false);
    };
    let name = profile
        .get("displayname")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|n| !n.trim().is_empty());
    let avatar = Avatar::from_fields(
        profile.get("avatar_url").and_then(Value::as_str),
        profile.get("avatar_file"),
    );
    let has_fallback = profile
        .get("has_fallback")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    (name, avatar, has_fallback)
}

/// Strip the `"<Displayname>: "` prefix a bridge adds when `has_fallback` is
/// set, so the sender is not shown twice.
pub fn strip_profile_fallback(body: &str, name: &str) -> String {
    let prefix = format!("{name}: ");
    body.strip_prefix(&prefix).unwrap_or(body).to_owned()
}

/// The first bundled link preview. The bridge fetched it; the client only
/// renders it.
pub fn link_preview(content: &Value) -> Option<LinkPreview> {
    let previews = content.get("com.beeper.linkpreviews")?.as_array()?;
    let first = previews.first()?;
    let title = first
        .get("og:title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let description = first
        .get("og:description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let url = first
        .get("matched_url")
        .or_else(|| first.get("og:url"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let domain = first
        .get("og:site_name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| domain_of(&url))
        .unwrap_or_default();
    if title.is_empty() && description.is_empty() && domain.is_empty() {
        return None;
    }
    let seed = crate::seed::hash64(&format!("{title}{domain}"));
    Some(LinkPreview {
        title,
        domain,
        description,
        image: preview_image(first),
        url,
        seed,
    })
}

fn preview_image(preview: &Value) -> Option<MediaSpec> {
    let encrypted = preview
        .get("beeper:image:encryption")
        .filter(|v| v.is_object())
        .cloned();
    let mxc = encrypted
        .as_ref()
        .and_then(|e| e.get("url"))
        .and_then(Value::as_str)
        .or_else(|| preview.get("og:image").and_then(Value::as_str))
        .or_else(|| preview.get("og:image:url").and_then(Value::as_str))?;
    if !mxc.starts_with("mxc://") {
        // An http preview image is not fetchable through the Matrix media API;
        // the card renders its text layout instead.
        return None;
    }
    let width = preview
        .get("og:image:width")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let height = preview
        .get("og:image:height")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    Some(MediaSpec {
        mxc: mxc.to_owned(),
        encrypted: encrypted.map(|json| EncryptedFile { json }),
        kind: Media::Image,
        aspect: aspect(width, height).unwrap_or(0.5),
        width,
        height,
        duration_ms: None,
        blurhash: preview
            .get("matrix:image:blurhash")
            .and_then(Value::as_str)
            .map(str::to_owned),
        mimetype: preview
            .get("og:image:type")
            .and_then(Value::as_str)
            .map(str::to_owned),
        size: preview.get("matrix:image:size").and_then(Value::as_u64),
        avatar: false,
        thumbnail: None,
    })
}

fn domain_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split('/').next().unwrap_or("").trim();
    (!host.is_empty()).then(|| host.to_owned())
}

/// The media kind and duration of a room message.
pub fn media_kind(content: &Value) -> (Media, Option<u64>) {
    let info = content.get("info");
    let duration = info.and_then(|i| i.get("duration")).and_then(Value::as_u64);
    match content.get("msgtype").and_then(Value::as_str) {
        Some("m.image") => (Media::Image, None),
        Some("m.video") => (Media::Video, duration),
        Some("m.audio") => (Media::Voice, duration),
        Some("m.file") => (Media::File, None),
        _ => (Media::None, None),
    }
}

/// The media spec for a bubble. Returns `None` for text, plain files and any
/// event without an mxc URL.
pub fn media_spec(content: &Value, kind: Media) -> Option<MediaSpec> {
    if matches!(kind, Media::None | Media::File) {
        return None;
    }
    let encrypted = content.get("file").filter(|v| v.is_object()).cloned();
    let mxc = content
        .get("url")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            encrypted
                .as_ref()
                .and_then(|f| f.get("url"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })?;
    let info = content.get("info");
    let width = info
        .and_then(|i| i.get("w"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let height = info
        .and_then(|i| i.get("h"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    Some(MediaSpec {
        mxc,
        encrypted: encrypted.map(|json| EncryptedFile { json }),
        kind,
        aspect: aspect(width, height).unwrap_or(0.75),
        width,
        height,
        duration_ms: info.and_then(|i| i.get("duration")).and_then(Value::as_u64),
        blurhash: media_blurhash(content),
        mimetype: info
            .and_then(|i| i.get("mimetype"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        size: info.and_then(|i| i.get("size")).and_then(Value::as_u64),
        avatar: false,
        thumbnail: media_thumbnail(info),
    })
}

fn media_thumbnail(info: Option<&Value>) -> Option<MediaThumb> {
    let info = info?;
    let encrypted = info
        .get("thumbnail_file")
        .filter(|v| v.is_object())
        .cloned();
    let mxc = info
        .get("thumbnail_url")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            encrypted
                .as_ref()
                .and_then(|f| f.get("url"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })?;
    let thumb_info = info.get("thumbnail_info");
    Some(MediaThumb {
        mxc,
        encrypted: encrypted.map(|json| EncryptedFile { json }),
        width: thumb_info
            .and_then(|i| i.get("w"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
        height: thumb_info
            .and_then(|i| i.get("h"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
    })
}

pub fn media_blurhash(content: &Value) -> Option<String> {
    content
        .pointer("/info/blurhash")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// `info.w/h` as height / width, clamped so a hostile event cannot create a
/// 1 px × 4000 px bubble.
pub fn media_aspect(content: &Value) -> Option<f32> {
    let info = content.get("info")?;
    let width = info.get("w").and_then(Value::as_u64).unwrap_or(0) as u32;
    let height = info.get("h").and_then(Value::as_u64).unwrap_or(0) as u32;
    aspect(width, height)
}

fn aspect(width: u32, height: u32) -> Option<f32> {
    (width > 0 && height > 0).then(|| (height as f32 / width as f32).clamp(0.2, 2.5))
}

/// Membership vocabulary, decoupled from matrix-sdk's enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Membership {
    Joined,
    Left,
    Invited,
    Kicked,
    Banned,
    Knocked,
    Withdrawn,
    Other,
}

pub fn membership_text(who: &str, membership: Membership) -> String {
    match membership {
        Membership::Joined => format!("{who} joined the chat"),
        Membership::Left => format!("{who} left the chat"),
        Membership::Invited => format!("{who} was invited"),
        Membership::Kicked => format!("{who} was removed"),
        Membership::Banned => format!("{who} was banned"),
        Membership::Knocked => format!("{who} asked to join"),
        Membership::Withdrawn => format!("{who}'s invite was withdrawn"),
        Membership::Other => format!("{who} updated their membership"),
    }
}

/// Infer an [`EventInput::kind`] from raw event JSON. The live adapter uses the
/// SDK's typed content (which knows about undecryptable events); this is the
/// fixture path and a fallback for JSON-only sources.
pub fn kind_from_json(raw: &Value) -> Kind {
    let content = effective_content(raw);
    match raw.get("type").and_then(Value::as_str) {
        Some("m.sticker") => Kind::Sticker { content },
        Some("m.room.redaction") => Kind::Redacted,
        Some("com.beeper.message_send_status") => match send_status(&content) {
            Some((target, tick)) => Kind::SendStatus { target, tick },
            None => Kind::Hidden,
        },
        Some("m.room.member") => {
            let who = content
                .get("displayname")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| {
                    let local = raw
                        .get("state_key")
                        .and_then(Value::as_str)
                        .map(localpart)
                        .unwrap_or_else(|| "someone".to_owned());
                    let mut chars = local.chars();
                    match chars.next() {
                        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                        None => "Someone".to_owned(),
                    }
                });
            let membership = match content.get("membership").and_then(Value::as_str) {
                Some("join") => Membership::Joined,
                Some("leave") => Membership::Left,
                Some("invite") => Membership::Invited,
                Some("ban") => Membership::Banned,
                Some("knock") => Membership::Knocked,
                _ => Membership::Other,
            };
            Kind::Membership(membership_text(&who, membership))
        }
        _ => {
            let edited = raw
                .get("content")
                .and_then(|c| c.get("m.new_content"))
                .is_some();
            Kind::Message { content, edited }
        }
    }
}

pub fn localpart(user_id: &str) -> String {
    user_id
        .split(':')
        .next()
        .unwrap_or(user_id)
        .trim_start_matches('@')
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx() -> MapContext {
        MapContext::new("@me:beeper.com", Network::WhatsApp)
    }

    #[test]
    fn send_status_mapping_covers_delivery_and_failure() {
        let delivered = json!({
            "m.relates_to": {"rel_type": "m.reference", "event_id": "$evt"},
            "status": "SUCCESS",
            "delivered_to_users": ["@whatsapp_1:beeper.com"]
        });
        assert_eq!(
            send_status(&delivered),
            Some(("$evt".to_owned(), Tick::Delivered))
        );

        let sent = json!({
            "m.relates_to": {"event_id": "$evt"},
            "status": "SUCCESS",
            "delivered_to_users": null
        });
        assert_eq!(send_status(&sent), Some(("$evt".to_owned(), Tick::Sent)));

        let pending = json!({"m.relates_to": {"event_id": "$evt"}, "status": "PENDING"});
        assert_eq!(
            send_status(&pending),
            Some(("$evt".to_owned(), Tick::Sending))
        );

        let failed = json!({
            "m.relates_to": {"event_id": "$evt"},
            "status": "FAIL_PERMANENT",
            "message": "User is not on Telegram"
        });
        assert_eq!(
            send_status(&failed),
            Some(("$evt".to_owned(), Tick::Failed))
        );
    }

    #[test]
    fn delivery_is_not_downgraded_by_a_later_sent_report() {
        assert_eq!(merge_tick(Tick::Delivered, Tick::Sent), Tick::Delivered);
        assert_eq!(merge_tick(Tick::Read, Tick::Delivered), Tick::Read);
        assert_eq!(merge_tick(Tick::Sent, Tick::Delivered), Tick::Delivered);
        assert_eq!(merge_tick(Tick::Sent, Tick::Failed), Tick::Failed);
        // A bridge's late PENDING report must not walk a row backwards to the
        // pending clock (P12).
        assert_eq!(merge_tick(Tick::Sent, Tick::Sending), Tick::Sent);
        assert_eq!(merge_tick(Tick::Delivered, Tick::Sending), Tick::Delivered);
        assert_eq!(merge_tick(Tick::Sending, Tick::Sent), Tick::Sent);
    }

    #[test]
    fn per_message_profile_wins_over_the_member_name_and_strips_the_prefix() {
        let content = json!({
            "msgtype": "m.text",
            "body": "Deploy Bot: shipped v1.2",
            "com.beeper.per_message_profile": {
                "displayname": "Deploy Bot",
                "avatar_url": "mxc://beeper.com/abc",
                "has_fallback": true
            }
        });
        let mut input = EventInput::message("$m", content);
        input.sender_id = "@slack_deploy:beeper.com".into();
        input.sender_name = Some("Slack Bridge".into());
        let mapped = map_event(&input, &ctx(), &HashMap::new());
        let row = mapped.row.expect("row");
        assert_eq!(row.sender, "Deploy Bot");
        assert_eq!(row.body, "shipped v1.2");
        assert_eq!(
            row.sender_avatar.as_ref().map(|avatar| avatar.mxc.as_str()),
            Some("mxc://beeper.com/abc")
        );
        assert!(
            row.sender_avatar
                .as_ref()
                .is_some_and(|avatar| avatar.encrypted.is_none()),
            "a plain avatar_url stays plain"
        );
    }

    #[test]
    fn a_per_message_profile_encrypted_avatar_is_carried_for_decryption() {
        let content = json!({
            "msgtype": "m.text",
            "body": "hi",
            "com.beeper.per_message_profile": {
                "displayname": "Deploy Bot",
                "avatar_file": {
                    "url": "mxc://beeper.com/encrypted-bot",
                    "key": {
                        "kty": "oct",
                        "key_ops": ["encrypt", "decrypt"],
                        "alg": "A256CTR",
                        "k": "b64key",
                        "ext": true
                    },
                    "iv": "b64iv",
                    "hashes": { "sha256": "b64hash" },
                    "v": "v2"
                },
                "has_fallback": false
            }
        });
        let input = EventInput::message("$m", content);
        let mapped = map_event(&input, &ctx(), &HashMap::new());
        let row = mapped.row.expect("row");
        let avatar = row.sender_avatar.as_ref().expect("encrypted avatar");
        assert_eq!(avatar.mxc, "mxc://beeper.com/encrypted-bot");
        let file = avatar.encrypted.as_ref().expect("file kept for decryption");
        assert_eq!(file.json["v"], "v2");
        assert_eq!(file.json["url"], "mxc://beeper.com/encrypted-bot");
        // The texture key is unchanged by encryption: the UI looks the picture
        // up by the avatar's mxc and only the fetch needs the key.
        assert_eq!(
            avatar.spec().cache_key(32),
            MediaSpec::avatar("mxc://beeper.com/encrypted-bot").cache_key(32)
        );
        assert!(avatar.spec().is_encrypted());
    }

    #[test]
    fn link_previews_use_bridge_metadata_and_the_encrypted_image() {
        let content = json!({
            "com.beeper.linkpreviews": [{
                "matched_url": "https://example.com/a",
                "og:title": "A title",
                "og:description": "Some description",
                "og:image": "mxc://beeper.com/preview",
                "og:image:width": 1200,
                "og:image:height": 630,
                "matrix:image:blurhash": "LEHV6nWB",
                "beeper:image:encryption": {
                    "url": "mxc://beeper.com/preview",
                    "key": {"kty": "oct", "k": "a2V5"}
                }
            }]
        });
        let preview = link_preview(&content).expect("preview");
        assert_eq!(preview.title, "A title");
        assert_eq!(preview.domain, "example.com");
        assert_eq!(preview.description, "Some description");
        let image = preview.image.expect("image");
        assert!(image.is_encrypted());
        assert!((image.aspect - 0.525).abs() < 1e-6);
        assert_eq!(image.blurhash.as_deref(), Some("LEHV6nWB"));
    }

    #[test]
    fn media_specs_prefer_encrypted_files_and_keep_thumbnails() {
        let content = json!({
            "msgtype": "m.image",
            "body": "photo.jpg",
            "info": {
                "w": 1200,
                "h": 600,
                "blurhash": "LKO2",
                "mimetype": "image/jpeg",
                "size": 4200,
                "thumbnail_url": "mxc://beeper.com/thumb",
                "thumbnail_info": {"w": 300, "h": 150}
            },
            "file": {"url": "mxc://beeper.com/enc", "key": {"kty": "oct"}}
        });
        let spec = media_spec(&content, Media::Image).expect("spec");
        assert_eq!(spec.mxc, "mxc://beeper.com/enc");
        assert!(spec.is_encrypted());
        assert!((spec.aspect - 0.5).abs() < f32::EPSILON);
        assert_eq!(spec.mimetype.as_deref(), Some("image/jpeg"));
        assert_eq!(spec.size, Some(4200));
        let thumb = spec.thumbnail.expect("thumbnail");
        assert_eq!(thumb.mxc, "mxc://beeper.com/thumb");
        assert_eq!((thumb.width, thumb.height), (300, 150));
    }

    #[test]
    fn an_edit_supplies_the_effective_media_content() {
        let placeholder = json!({
            "type": "m.room.message",
            "content": {"msgtype": "m.notice", "body": "Waiting for attachment 4973"}
        });
        assert!(media_spec(&effective_content(&placeholder), Media::Image).is_none());

        let edit = json!({
            "type": "m.room.message",
            "content": {
                "msgtype": "m.image",
                "body": "* 31da.jpg",
                "m.new_content": {
                    "msgtype": "m.image",
                    "body": "31da.jpg",
                    "file": {
                        "url": "mxc://local.beeper.com/abc",
                        "key": {"kty": "oct", "k": "a2V5", "alg": "A256CTR", "ext": true}
                    },
                    "info": {"w": 3024, "h": 4032, "blurhash": "LKO2?U%2Tw=w]~RBVZRi"}
                }
            }
        });
        let kind = kind_from_json(&edit);
        let Kind::Message { content, edited } = kind else {
            panic!("expected an edited message");
        };
        assert!(edited);
        let spec = media_spec(&content, Media::Image).expect("edited media spec");
        assert_eq!(spec.mxc, "mxc://local.beeper.com/abc");
        assert!(spec.is_encrypted());
        assert!((spec.aspect - 4.0 / 3.0).abs() < 1e-6);
        assert_eq!(spec.blurhash.as_deref(), Some("LKO2?U%2Tw=w]~RBVZRi"));
        assert_eq!(content["body"], json!("31da.jpg"));
    }
}
