//! Forwarding: the sanitized event content a message is forwarded as.
//!
//! A forward is a **copy** of the source message sent as a new event in the
//! target room. Element Web's `ForwardDialog` does exactly that: it takes a
//! shallow copy of `event.getContent()` and removes `m.relates_to` (leaving the
//! body, the HTML body and any `url`/`file` untouched), then calls
//! `sendEvent(roomId, type, content)` in each chosen room. Because the content
//! keeps its `url`/`file`, a forwarded picture or file is the *same* blob on the
//! homeserver: no download, no re-upload. Beeper's bridges read the same
//! `m.room.message` / `m.sticker` content, so a copied mxc is what makes a
//! cross-network forward work without touching the bytes.
//!
//! Two additions to Element's shape, both required here:
//!
//! * The Matrix spec (Client-Server API, "Rich replies", changed in v1.13) says
//!   clients **SHOULD** still remove the legacy reply fallback before rendering:
//!   body lines starting with `> ` at the start, and an `<mx-reply>` element at
//!   the start of `formatted_body`. A forward must not carry another room's
//!   quote, so this module strips it. An effective `m.new_content` (an edit's
//!   replacement) is used as the source, and the leftover envelope fields
//!   (`m.new_content`, `m.relates_to`) are dropped.
//! * The target room's `com.beeper.room_features` decides whether the content
//!   type is accepted at all. [`ForwardContent::block`] is that gate; the UI
//!   greys the target out with the sentence and the transport re-reads the live
//!   event before sending.
//!
//! The module is pure: no Matrix client and no UI types.

use serde_json::{Map, Value};

use booplet_core::features::RoomCapabilities;

use crate::model::{Media, Msg};

/// The Matrix event type of a forwardable message.
pub const ROOM_MESSAGE: &str = "m.room.message";
/// The Matrix event type of a forwarded sticker.
pub const STICKER: &str = "m.sticker";

/// A message cannot be forwarded at all (a notice row, an undecryptable event,
/// a location/poll this client does not copy).
pub const NO_FORWARD: &str = "This message cannot be forwarded";
/// Text is not accepted by the target room.
pub const NO_TEXT: &str = "This chat does not accept text messages";
/// A media type is not accepted by the target room.
pub const NO_IMAGE: &str = "This chat does not accept images";
pub const NO_VIDEO: &str = "This chat does not accept videos";
pub const NO_AUDIO: &str = "This chat does not accept audio";
pub const NO_FILE: &str = "This chat does not accept files";
pub const NO_STICKER: &str = "This chat does not accept stickers";
/// A caption cannot ride on the media event (bridgev2 rejects it at -2).
pub const NO_CAPTION: &str = "This chat cannot carry a caption on that attachment";

/// A sanitized copy of one event, ready to send into another room.
///
/// `content` is the event content exactly as the forward should send it: the
/// media `url`/`file` and `info` are the source event's, so the homeserver's
/// blob is reused. `event_type` is `m.room.message` or `m.sticker`.
#[derive(Clone, Debug, PartialEq)]
pub struct ForwardContent {
    pub event_type: String,
    pub content: Value,
}

impl ForwardContent {
    /// Shape an `m.room.message` content for forwarding, or `None` when this
    /// client cannot forward that msgtype.
    ///
    /// Relations and the legacy reply fallback are removed; everything else
    /// (HTML body, mentions, filename, encrypted `file`, `info`) is kept.
    /// A media msgtype without either `url` or `file` has no blob to copy and
    /// is refused; this is also what keeps a malformed event from producing a
    /// request the homeserver would reject.
    pub fn from_message(content: &Value) -> Option<Self> {
        let msgtype = content.get("msgtype")?.as_str()?;
        if !matches!(
            msgtype,
            "m.text" | "m.emote" | "m.notice" | "m.image" | "m.video" | "m.audio" | "m.file"
        ) {
            return None;
        }
        if msgtype != "m.text" && msgtype != "m.emote" && msgtype != "m.notice" {
            let has_blob = content.get("url").and_then(Value::as_str).is_some()
                || content.get("file").is_some_and(Value::is_object);
            if !has_blob {
                return None;
            }
        }
        Some(Self {
            event_type: ROOM_MESSAGE.to_owned(),
            content: sanitize(content, true),
        })
    }

    /// Shape an `m.sticker` content for forwarding. A sticker has no msgtype;
    /// its `url`/`file` and `info` are copied as-is.
    pub fn from_sticker(content: &Value) -> Option<Self> {
        content.get("url").and_then(Value::as_str)?;
        Some(Self {
            event_type: STICKER.to_owned(),
            content: sanitize(content, false),
        })
    }

    /// A forward of a mock row (no Matrix event behind it).
    ///
    /// The mock's pictures are procedural, so there is no mxc to copy: this
    /// content carries the body and msgtype only, and the mock's local copy
    /// keeps the visual fields. It exists so the menu and the picker behave the
    /// same in the default build and in tests.
    pub fn from_row(msg: &Msg) -> Option<Self> {
        if msg.notice || msg.utd || msg.redacted {
            return None;
        }
        let msgtype = match msg.media {
            Media::None => "m.text",
            Media::Image => "m.image",
            Media::Video => "m.video",
            Media::Voice => "m.audio",
            Media::File => "m.file",
            Media::Sticker => "m.sticker",
        };
        if msgtype == "m.sticker" {
            return Some(Self {
                event_type: STICKER.to_owned(),
                content: serde_json::json!({ "body": msg.body }),
            });
        }
        Some(Self {
            event_type: ROOM_MESSAGE.to_owned(),
            content: serde_json::json!({
                "msgtype": msgtype,
                "body": msg.body,
            }),
        })
    }

    /// The `msgtype` of a room message, or `None` for a sticker.
    pub fn msgtype(&self) -> Option<&str> {
        self.content.get("msgtype").and_then(Value::as_str)
    }

    pub fn body(&self) -> &str {
        self.content
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    /// `info.mimetype`, when the media event carries one.
    pub fn mimetype(&self) -> Option<&str> {
        self.content
            .pointer("/info/mimetype")
            .and_then(Value::as_str)
    }

    /// Whether this is a media/sticker event (as opposed to text).
    pub fn is_media(&self) -> bool {
        self.event_type == STICKER
            || matches!(
                self.msgtype(),
                Some("m.image" | "m.video" | "m.audio" | "m.file")
            )
    }

    /// Whether the media event carries a caption.
    ///
    /// MSC2530: `body` is the caption when a `filename` is present, and the
    /// file name otherwise. bridgev2 rejects a captioned media event when the
    /// type's `caption` level is `-2`, so this is the predicate its rule uses.
    pub fn has_caption(&self) -> bool {
        if !self.is_media() {
            return false;
        }
        let filename = self
            .content
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or("");
        !filename.is_empty() && !self.body().is_empty() && self.body() != filename
    }

    /// Why the target room cannot accept this content, or `None`.
    ///
    /// The levels come from `com.beeper.room_features`; a native room allows
    /// everything, so this never disables a forward by accident. Text keeps its
    /// HTML body even in a room that advertises no formatting: the plain `body`
    /// still arrives, which is a downgrade rather than a rejected event. A
    /// media type or a caption at `-2` *is* rejected by bridgev2, so those are
    /// greyed out.
    pub fn block(&self, caps: &RoomCapabilities) -> Option<&'static str> {
        if self.event_type == STICKER {
            return (!caps.files.sticker.send).then_some(NO_STICKER);
        }
        match self.msgtype()? {
            "m.text" | "m.emote" | "m.notice" => (!caps.text).then_some(NO_TEXT),
            "m.image" => media_block(caps.files.image, NO_IMAGE, self.has_caption()),
            "m.video" => media_block(caps.files.video, NO_VIDEO, self.has_caption()),
            "m.audio" => media_block(caps.files.audio, NO_AUDIO, self.has_caption()),
            "m.file" => media_block(caps.files.file, NO_FILE, self.has_caption()),
            _ => Some(NO_FORWARD),
        }
    }
}

fn media_block(
    support: booplet_core::features::FileSupport,
    reason: &'static str,
    caption: bool,
) -> Option<&'static str> {
    if !support.send {
        return Some(reason);
    }
    (caption && !support.caption).then_some(NO_CAPTION)
}

/// Copy the content, dropping the relation envelope and the reply fallback.
fn sanitize(content: &Value, strip_fallback: bool) -> Value {
    let mut out = content.clone();
    let Some(object) = out.as_object_mut() else {
        return out;
    };
    object.remove("m.relates_to");
    object.remove("m.new_content");
    if strip_fallback {
        strip_body_fallback(object);
        strip_formatted_fallback(object);
    }
    out
}

/// Remove the legacy plain-text reply fallback (spec "Rich replies").
///
/// Iterate the lines, dropping leading `> ` lines and stopping at the first
/// line without the prefix, then drop the single blank separator the fallback
/// leaves behind.
pub fn strip_reply_fallback(body: &str) -> String {
    if !body.starts_with("> ") {
        return body.to_owned();
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut quoting = true;
    let mut stripped = false;
    for line in body.split('\n') {
        if quoting && line.starts_with("> ") {
            stripped = true;
            continue;
        }
        quoting = false;
        kept.push(line);
    }
    if stripped && kept.first() == Some(&"") {
        kept.remove(0);
    }
    kept.join("\n")
}

/// Remove a leading `<mx-reply>` element from `formatted_body` (spec "Rich
/// replies"). Returns `None` when there is nothing to strip.
pub fn strip_html_reply(html: &str) -> Option<String> {
    let start = html.trim_start();
    if !start.starts_with("<mx-reply") {
        return None;
    }
    let close = start.find("</mx-reply>")?;
    let rest = start[close + "</mx-reply>".len()..].trim_start_matches(['\r', '\n']);
    Some(rest.to_owned())
}

fn strip_body_fallback(object: &mut Map<String, Value>) {
    let Some(body) = object.get("body").and_then(Value::as_str) else {
        return;
    };
    let stripped = strip_reply_fallback(body);
    if stripped != body {
        object.insert("body".to_owned(), Value::String(stripped));
    }
}

fn strip_formatted_fallback(object: &mut Map<String, Value>) {
    let Some(html) = object.get("formatted_body").and_then(Value::as_str) else {
        return;
    };
    let Some(stripped) = strip_html_reply(html) else {
        return;
    };
    if stripped.trim().is_empty() {
        // An HTML body that was only the quote has nothing left to render; the
        // plain `body` is the honest event.
        object.remove("formatted_body");
        object.remove("format");
    } else {
        object.insert("formatted_body".to_owned(), Value::String(stripped));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(content: Value) -> ForwardContent {
        ForwardContent::from_message(&content).expect("forwardable text")
    }

    #[test]
    fn a_plain_text_forward_keeps_its_body_and_formatting() {
        let source = json!({
            "msgtype": "m.text",
            "body": "**hello** there",
            "format": "org.matrix.custom.html",
            "formatted_body": "<strong>hello</strong> there",
            "m.mentions": {"user_ids": ["@alice:example.org"]},
        });
        let forward = text(source);
        assert_eq!(forward.event_type, ROOM_MESSAGE);
        assert_eq!(forward.msgtype(), Some("m.text"));
        assert_eq!(forward.body(), "**hello** there");
        assert_eq!(
            forward
                .content
                .get("formatted_body")
                .and_then(Value::as_str),
            Some("<strong>hello</strong> there")
        );
        assert_eq!(
            forward.content.pointer("/m.mentions/user_ids/0"),
            Some(&json!("@alice:example.org"))
        );
    }

    #[test]
    fn relations_and_edit_envelopes_do_not_follow_the_message() {
        let source = json!({
            "msgtype": "m.text",
            "body": "new text",
            "m.relates_to": {"rel_type": "m.replace", "event_id": "$old"},
            "m.new_content": {"msgtype": "m.text", "body": "new text"},
        });
        let forward = text(source);
        assert!(forward.content.get("m.relates_to").is_none());
        assert!(forward.content.get("m.new_content").is_none());
        assert_eq!(forward.body(), "new text");
    }

    #[test]
    fn the_reply_fallback_is_stripped_from_body_and_html() {
        let source = json!({
            "msgtype": "m.text",
            "body": "> <@alice:example.org> the original\n> second line\n\nmy answer",
            "format": "org.matrix.custom.html",
            "formatted_body": "<mx-reply><blockquote>the original</blockquote></mx-reply>\
                <p>my answer</p>",
        });
        let forward = text(source);
        assert_eq!(forward.body(), "my answer");
        assert_eq!(
            forward
                .content
                .get("formatted_body")
                .and_then(Value::as_str),
            Some("<p>my answer</p>")
        );
    }

    #[test]
    fn an_html_body_that_was_only_the_quote_is_dropped() {
        let source = json!({
            "msgtype": "m.text",
            "body": "answer",
            "format": "org.matrix.custom.html",
            "formatted_body": "<mx-reply><blockquote>quote</blockquote></mx-reply>",
        });
        let forward = text(source);
        assert!(forward.content.get("formatted_body").is_none());
        assert!(forward.content.get("format").is_none());
    }

    #[test]
    fn a_markdown_quote_that_is_not_a_fallback_still_starts_a_message() {
        // The spec's rule is a prefix strip, so this is intentionally the
        // ambiguous case: a first line that starts with "> " reads as a reply
        // fallback. The rest of the message is kept.
        let source = json!({"msgtype": "m.text", "body": "> quoted\nnot a quote"});
        assert_eq!(text(source).body(), "not a quote");
        // A quote anywhere after the first line is ordinary text.
        let source = json!({"msgtype": "m.text", "body": "intro\n> quoted"});
        assert_eq!(text(source).body(), "intro\n> quoted");
    }

    #[test]
    fn a_media_forward_reuses_the_source_blob_and_keeps_its_caption() {
        let source = json!({
            "msgtype": "m.image",
            "body": "a sunset",
            "filename": "sunset.jpg",
            "url": "mxc://beeper.com/abc",
            "info": {"w": 800, "h": 600, "mimetype": "image/jpeg", "size": 1234},
        });
        let forward = text(source);
        assert!(forward.is_media());
        assert!(forward.has_caption());
        assert_eq!(forward.mimetype(), Some("image/jpeg"));
        assert_eq!(
            forward.content.get("url").and_then(Value::as_str),
            Some("mxc://beeper.com/abc")
        );
        assert_eq!(forward.content.pointer("/info/size"), Some(&json!(1234)));
    }

    #[test]
    fn an_encrypted_file_keeps_its_key_verbatim() {
        let file = json!({
            "url": "mxc://beeper.com/enc",
            "key": {"kty": "oct", "k": "a2V5", "alg": "A256CTR", "ext": true},
            "iv": "aXY=",
            "hashes": {"sha256": "aGFzaA"},
            "v": "v2",
        });
        let source = json!({
            "msgtype": "m.image",
            "body": "secret.jpg",
            "file": file.clone(),
            "info": {"w": 10, "h": 10, "mimetype": "image/jpeg"},
        });
        let forward = text(source);
        assert_eq!(forward.content.get("file"), Some(&file));
    }

    #[test]
    fn media_without_a_blob_is_not_forwardable() {
        assert!(
            ForwardContent::from_message(&json!({
                "msgtype": "m.image",
                "body": "no url",
            }))
            .is_none()
        );
        assert!(
            ForwardContent::from_message(&json!({
                "msgtype": "m.location",
                "body": "somewhere",
            }))
            .is_none()
        );
    }

    #[test]
    fn native_and_text_capable_rooms_accept_a_text_forward() {
        let caps = RoomCapabilities::default();
        assert_eq!(
            text(json!({"msgtype": "m.text", "body": "hi"})).block(&caps),
            None
        );
        let no_text = RoomCapabilities::from_features(&json!({"text": 0}));
        assert_eq!(
            text(json!({"msgtype": "m.text", "body": "hi"})).block(&no_text),
            Some(NO_TEXT)
        );
    }

    #[test]
    fn a_media_type_absent_from_the_file_map_is_greyed_out() {
        let caps = RoomCapabilities::from_features(&json!({
            "file": {"m.image": {"caption": 2}}
        }));
        let image = text(json!({
            "msgtype": "m.image", "body": "a.jpg", "url": "mxc://x/y",
        }));
        assert_eq!(image.block(&caps), None);
        let video = text(json!({
            "msgtype": "m.video", "body": "a.mp4", "url": "mxc://x/z",
        }));
        assert_eq!(video.block(&caps), Some(NO_VIDEO));
    }

    #[test]
    fn a_caption_is_gated_by_the_targets_caption_level() {
        let caps = RoomCapabilities::from_features(&json!({
            "file": {"m.image": {"caption": -2}}
        }));
        let captioned = text(json!({
            "msgtype": "m.image",
            "body": "look at this",
            "filename": "sunset.jpg",
            "url": "mxc://x/y",
        }));
        assert_eq!(captioned.block(&caps), Some(NO_CAPTION));
        // body == filename is no caption: the event is the picture alone.
        let bare = text(json!({
            "msgtype": "m.image",
            "body": "sunset.jpg",
            "filename": "sunset.jpg",
            "url": "mxc://x/y",
        }));
        assert_eq!(bare.block(&caps), None);
    }

    #[test]
    fn a_sticker_needs_the_sticker_capability() {
        let source = json!({"body": "a cat", "url": "mxc://x/sticker"});
        let forward = ForwardContent::from_sticker(&source).expect("sticker");
        assert_eq!(forward.event_type, STICKER);
        assert!(forward.is_media());
        let native = RoomCapabilities::default();
        assert_eq!(forward.block(&native), None);
        let no_sticker = RoomCapabilities::from_features(&json!({
            "file": {"m.image": {"caption": 2}}
        }));
        assert_eq!(forward.block(&no_sticker), Some(NO_STICKER));
    }

    #[test]
    fn a_mock_row_becomes_a_forwardable_body() {
        let msg = Msg::new("m1", "Maya", "hello", false, 10);
        let forward = ForwardContent::from_row(&msg).expect("text row");
        assert_eq!(forward.body(), "hello");
        assert_eq!(forward.msgtype(), Some("m.text"));

        let mut notice = Msg::new("m2", "", "Maya joined", false, 10);
        notice.notice = true;
        assert!(ForwardContent::from_row(&notice).is_none());
    }
}
