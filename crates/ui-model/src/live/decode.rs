//! Timeline-item to `EventInput` decoding for the live adapter (booplet-wz9):
//! the mapping helpers `live_map` does not own (replies, media summaries,
//! membership text and the reply-details retry).

use super::*;

pub(crate) fn decode_item(item: &TimelineItem, ctx: &MapContext) -> EventInput {
    if let Some(virtual_item) = item.as_virtual() {
        let kind = match virtual_item {
            VirtualTimelineItem::ReadMarker => Kind::ReadMarker,
            VirtualTimelineItem::TimelineStart => Kind::Start,
            _ => Kind::Hidden,
        };
        return blank(item_key(item), kind);
    }
    let Some(event) = item.as_event() else {
        return blank(item_key(item), Kind::Hidden);
    };
    let event_id = event
        .event_id()
        .map(ToString::to_string)
        .or_else(|| event.transaction_id().map(ToString::to_string))
        .unwrap_or_else(|| item.unique_id().0.clone());
    let timestamp_ms = i64::try_from(u64::from(event.timestamp().0)).unwrap_or(0);
    let sender_id = event.sender().to_string();
    let (sender_name, avatar) = match event.sender_profile() {
        TimelineDetails::Ready(profile) => (
            profile
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty()),
            profile
                .avatar_url
                .as_ref()
                .map(|url| Avatar::plain(url.to_string())),
        ),
        _ => (None, None),
    };
    let own = event.is_own() || sender_id == ctx.me;
    let read_by_others = event
        .read_receipts()
        .keys()
        .any(|user| user.as_str() != ctx.me.as_str());
    let content = event.content();

    let mut reactions = Vec::new();
    let mut reply = None;
    let mut kind = Kind::Hidden;
    match &content {
        TimelineItemContent::MsgLike(msglike) => {
            reactions = reaction_inputs(&msglike.reactions);
            reply = msglike
                .in_reply_to
                .as_ref()
                .map(|reply| reply_input(reply, ctx));
            let raw = effective_raw(event);
            let raw_content = live_map::effective_content(&raw);
            if raw.get("type").and_then(Value::as_str) == Some("com.beeper.message_send_status") {
                kind = match live_map::send_status(&raw_content) {
                    Some((target, tick)) => Kind::SendStatus { target, tick },
                    None => Kind::Hidden,
                };
            } else {
                kind = match &msglike.kind {
                    MsgLikeKind::Message(message) => Kind::Message {
                        content: raw_content,
                        edited: message.is_edited(),
                    },
                    MsgLikeKind::Sticker(_) => Kind::Sticker {
                        content: raw_content,
                    },
                    MsgLikeKind::Redacted => Kind::Redacted,
                    MsgLikeKind::UnableToDecrypt(_) => Kind::UnableToDecrypt,
                    _ => Kind::Hidden,
                };
            }
        }
        TimelineItemContent::MembershipChange(change) => {
            kind = Kind::Membership(membership_text(change));
        }
        _ => {}
    }

    EventInput {
        event_id,
        sender_id,
        sender_name,
        avatar,
        own,
        timestamp_ms,
        kind,
        send_state: send_state(event.send_state()),
        read_by_others,
        reactions,
        reply,
    }
}

/// How long a row's quote-details request waits before it is retried; the
/// second retry doubles it.
const REPLY_RETRY_BASE: std::time::Duration = std::time::Duration::from_secs(30);

/// Attempts per row per open: the first request plus two retries.
const REPLY_MAX_ATTEMPTS: u32 = 3;

pub(crate) struct ReplyAttempt {
    attempts: u32,
    due: std::time::Instant,
}

/// The bounded retry budget for lazy quote details, one entry per reply row.
///
/// matrix-sdk resolves a reply's sender and body with one read-only request.
/// A transient failure (offline burst, 500, rate limit) must not pin "…" for
/// the session, but the retry must neither hammer the server nor busy-loop the
/// UI: a row is asked once, again after 30 s, again after 60 s, and then never
/// (until the room is reopened).
pub(crate) struct ReplyRetries {
    pub(crate) rows: HashMap<String, ReplyAttempt>,
}

impl ReplyRetries {
    pub(crate) fn new() -> ReplyRetries {
        ReplyRetries {
            rows: HashMap::new(),
        }
    }

    /// The ids to ask for now, deduped and sorted. Entries whose quote resolved
    /// (or whose row left the page) are dropped, so a settled row is not asked
    /// again and the table cannot grow.
    pub(crate) fn due<'a>(
        &mut self,
        now: std::time::Instant,
        rows: impl IntoIterator<Item = &'a str>,
    ) -> Vec<String> {
        let mut unresolved: Vec<&str> = rows.into_iter().collect();
        unresolved.sort_unstable();
        unresolved.dedup();
        self.rows
            .retain(|id, _| unresolved.binary_search(&id.as_str()).is_ok());
        let mut out = Vec::new();
        for id in unresolved {
            match self.rows.get_mut(id) {
                None => {
                    self.rows.insert(
                        id.to_owned(),
                        ReplyAttempt {
                            attempts: 1,
                            due: now + reply_retry_delay(1),
                        },
                    );
                    out.push(id.to_owned());
                }
                Some(attempt) if attempt.attempts < REPLY_MAX_ATTEMPTS && now >= attempt.due => {
                    attempt.attempts += 1;
                    attempt.due = now + reply_retry_delay(attempt.attempts);
                    out.push(id.to_owned());
                }
                Some(_) => {}
            }
        }
        out
    }
}

pub(crate) fn reply_retry_delay(attempts: u32) -> std::time::Duration {
    REPLY_RETRY_BASE * 2u32.saturating_pow(attempts.saturating_sub(1))
}

/// Ask the timeline to fill in quote details for replies that only carry a
/// target id.
///
/// matrix-sdk-ui fills `in_reply_to` lazily: the item names the replied-to
/// event id and a client request (`Timeline::fetch_details_for_event`, one
/// read-only GET) is what turns it into a sender and an excerpt. Without that
/// request every quote drew the "…" placeholder forever. The request is
/// spawned so it never blocks the diff loop, and retried on the fill tick with
/// [`ReplyRetries`]' bounded backoff when it fails (or succeeds without the SDK
/// producing a `Ready` detail).
pub(crate) fn ask_for_reply_details<'a>(
    timeline: &Arc<Timeline>,
    rows: impl IntoIterator<Item = &'a Msg>,
    retries: &mut ReplyRetries,
) {
    let candidates = reply_ids_needing_details(rows);
    for id in retries.due(
        std::time::Instant::now(),
        candidates.iter().map(String::as_str),
    ) {
        let Ok(event_id) = EventId::parse(&id) else {
            continue;
        };
        let timeline = timeline.clone();
        tokio::spawn(async move {
            if let Err(e) = timeline.fetch_details_for_event(&event_id).await {
                trace(format_args!(
                    "reply details for {} failed (retried on the next window): {e}",
                    id_label(event_id.as_str())
                ));
            }
        });
    }
}

/// The row ids whose quote is still an id. The id is the *reply* event's own
/// id: `fetch_details_for_event` looks that row up and then reads its
/// `in_reply_to`. A local echo's transaction id is not an event id, so it is
/// skipped.
pub(crate) fn reply_ids_needing_details<'a>(
    rows: impl IntoIterator<Item = &'a Msg>,
) -> Vec<String> {
    let mut out = Vec::new();
    for row in rows {
        let Some(reply) = &row.reply else { continue };
        // `live_map::reply_ref` leaves the sender empty and the excerpt "…"
        // until the SDK has the replied-to event's details.
        if !reply.sender.is_empty() && reply.excerpt != "…" {
            continue;
        }
        if !row.id.starts_with('$') {
            continue;
        }
        out.push(row.id.clone());
    }
    out
}

pub(crate) fn blank(id: String, kind: Kind) -> EventInput {
    EventInput {
        event_id: id,
        sender_id: String::new(),
        sender_name: None,
        avatar: None,
        own: false,
        timestamp_ms: 0,
        kind,
        send_state: SendState::None,
        read_by_others: false,
        reactions: Vec::new(),
        reply: None,
    }
}

pub(crate) fn item_key(item: &TimelineItem) -> String {
    item.unique_id().0.clone()
}

/// Per-room media counts for `BOOPLET_TIMELINE_TRACE`: enough to pick a probe
/// room (a sticker, an image, a link preview) without quoting a body or a name.
pub(crate) fn trace_media_summary(label: &str, rows: &[Msg]) {
    if std::env::var_os("BOOPLET_TIMELINE_TRACE").is_none() {
        return;
    }
    let (mut images, mut stickers, mut videos, mut files, mut previews, mut preview_images) =
        (0, 0, 0, 0, 0, 0);
    let mut sticker_thumbs = 0;
    let mut avatars = 0;
    for row in rows {
        if row.sender_avatar.is_some() {
            avatars += 1;
        }
        if let Some(spec) = &row.media_spec {
            match spec.kind {
                Media::Sticker => {
                    stickers += 1;
                    if spec.thumbnail.is_some() {
                        sticker_thumbs += 1;
                    }
                }
                Media::Image => images += 1,
                Media::Video => videos += 1,
                Media::Voice | Media::File | Media::None => files += 1,
            }
        }
        if let Some(preview) = &row.link_preview {
            previews += 1;
            if preview.image.is_some() {
                preview_images += 1;
            }
        }
    }
    trace(format_args!(
        "{label}: media rows: {images} images, {stickers} stickers ({sticker_thumbs} with a \
         stored thumbnail), {videos} videos, {files} voice/files, {previews} link previews \
         ({preview_images} with an image), {avatars} avatars"
    ));
}

pub(crate) fn effective_raw(event: &matrix_sdk_ui::timeline::EventTimelineItem) -> Value {
    event
        .latest_json()
        .or_else(|| event.original_json())
        .and_then(|raw| serde_json::to_value(raw).ok())
        .unwrap_or(Value::Null)
}

pub(crate) fn send_state(state: Option<&EventSendState>) -> SendState {
    match state {
        Some(EventSendState::NotSentYet { .. }) => SendState::NotSentYet,
        Some(EventSendState::SendingFailed { .. }) => SendState::Failed,
        Some(EventSendState::Sent { .. }) | None => SendState::Sent,
    }
}

pub(crate) fn reaction_inputs(
    reactions: &matrix_sdk_ui::timeline::ReactionsByKeyBySender,
) -> Vec<ReactionInput> {
    reactions
        .iter()
        .map(|(emoji, senders)| ReactionInput {
            emoji: emoji.clone(),
            senders: senders.keys().map(ToString::to_string).collect(),
        })
        .collect()
}

pub(crate) fn reply_input(reply: &InReplyToDetails, ctx: &MapContext) -> ReplyInput {
    match &reply.event {
        TimelineDetails::Ready(embedded) => ReplyInput {
            sender: Some(reply_sender_name(
                &embedded.sender_profile,
                &embedded.sender,
                ctx,
            )),
            excerpt: Some(excerpt_of(&embedded.content)),
            event_id: Some(reply.event_id.to_string()),
        },
        _ => ReplyInput {
            sender: None,
            excerpt: None,
            event_id: Some(reply.event_id.to_string()),
        },
    }
}

/// A quote's sender: the loaded profile's display name, the room's member
/// store, or the id's localpart — never the raw `@user:server` id.
pub(crate) fn reply_sender_name(
    profile: &TimelineDetails<Profile>,
    sender: &matrix_sdk::ruma::OwnedUserId,
    ctx: &MapContext,
) -> String {
    if let TimelineDetails::Ready(profile) = profile
        && let Some(name) = profile.display_name.as_deref()
        && !name.trim().is_empty()
    {
        return name.to_owned();
    }
    if let Some(name) = ctx.names.get(sender.as_str()) {
        return name.clone();
    }
    sender.localpart().to_owned()
}

pub(crate) fn excerpt_of(content: &TimelineItemContent) -> String {
    let Some(msglike) = content.as_msglike() else {
        return "…".to_owned();
    };
    match &msglike.kind {
        MsgLikeKind::Message(message) => message.body().replace('\n', " "),
        MsgLikeKind::Redacted => "Message deleted".to_owned(),
        MsgLikeKind::UnableToDecrypt(_) => "Waiting for message keys".to_owned(),
        _ => "…".to_owned(),
    }
}

pub(crate) fn membership_text(change: &RoomMembershipChange) -> String {
    let who = change
        .display_name()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| change.user_id().localpart().to_owned());
    let membership = match change.change() {
        Some(MembershipChange::Joined) | Some(MembershipChange::InvitationAccepted) => {
            Membership::Joined
        }
        Some(MembershipChange::Left) => Membership::Left,
        Some(MembershipChange::Invited) => Membership::Invited,
        Some(MembershipChange::Kicked) | Some(MembershipChange::KickedAndBanned) => {
            Membership::Kicked
        }
        Some(MembershipChange::Banned) => Membership::Banned,
        Some(MembershipChange::Knocked) => Membership::Knocked,
        Some(MembershipChange::InvitationRejected)
        | Some(MembershipChange::InvitationRevoked)
        | Some(MembershipChange::KnockRetracted)
        | Some(MembershipChange::KnockDenied) => Membership::Withdrawn,
        _ => Membership::Other,
    };
    live_map::membership_text(&who, membership)
}
