//! Deterministic timelines for the timeline scenes and the render tests.
//!
//! The shared mock (`ui-model::mock`) is the realistic 1,000-chat account; these
//! are the *close-ups*: one small timeline per bubble variant, so a snapshot
//! shows the variant at a readable size instead of wherever it lands in a real
//! conversation, and a test can find its row by id without scrolling.
//!
//! Every fixture is a pure function of `now`, so `BEEPER_NOW` makes the day
//! dividers, clocks and "Today" label identical between runs.

use beeper_lite_ui_model::mock::DAY;
use beeper_lite_ui_model::model::{LinkPreview, Media, MediaSpec, Msg, Reaction, ReplyRef, Tick};

const ME: &str = "You";
const MAYA: &str = "Maya Chen";
const TOM: &str = "Tom Okafor";
const PRIYA: &str = "Priya Raman";

fn at(id: &str, sender: &str, body: &str, mine: bool, ts: i64) -> Msg {
    Msg::new(id, sender, body, mine, ts)
}

fn photo(id: &str, sender: &str, body: &str, mine: bool, ts: i64, index: usize) -> Msg {
    let mut msg = at(id, sender, body, mine, ts);
    msg.media = Media::Image;
    msg.photo = Some(index);
    msg
}

fn spec(kind: Media, mimetype: &str) -> MediaSpec {
    MediaSpec {
        mxc: format!("mxc://mock/{}", kind_label(kind)),
        encrypted: None,
        kind,
        aspect: 0.75,
        width: 1600,
        height: 1200,
        duration_ms: None,
        blurhash: None,
        mimetype: Some(mimetype.into()),
        size: None,
        avatar: false,
        thumbnail: None,
    }
}

fn kind_label(kind: Media) -> &'static str {
    match kind {
        Media::Image => "image",
        Media::Video => "video",
        Media::Voice => "voice",
        Media::File => "file",
        Media::Sticker => "sticker",
        Media::None => "text",
    }
}

/// Images, a gallery, a video poster, a voice note, a sticker and a file: every
/// media bubble variant in one screenful.
pub fn media(now: i64) -> Vec<Msg> {
    let mut rows = Vec::new();
    rows.push(at(
        "media-1",
        MAYA,
        "the roof, the long way home and one from Tuesday",
        false,
        now - 900,
    ));
    let mut video = at("media-5", MAYA, "", false, now - 700);
    video.media = Media::Video;
    video.photo = Some(2);
    let mut video_spec = spec(Media::Video, "video/mp4");
    video_spec.duration_ms = Some(42_000);
    video_spec.aspect = 0.5625;
    video.media_spec = Some(video_spec);
    rows.push(video);
    let mut mine = at("media-6", ME, "", true, now - 620);
    mine.media = Media::Voice;
    let mut voice = spec(Media::Voice, "audio/ogg");
    voice.duration_ms = Some(12_400);
    voice.aspect = 1.0;
    mine.media_spec = Some(voice);
    mine.tick = Tick::Read;
    rows.push(mine);
    let mut sticker = at("media-7", MAYA, "🎉", false, now - 500);
    sticker.media = Media::Sticker;
    rows.push(sticker);
    // A live sticker: an image (webp) with no bytes yet. It must not be blank.
    let mut live_sticker = at("media-11", TOM, "", false, now - 480);
    live_sticker.media = Media::Sticker;
    let mut sticker_spec = spec(Media::Sticker, "image/webp");
    sticker_spec.aspect = 1.0;
    sticker_spec.blurhash = Some("L6PZfSi_.AyE_3t7t7R**0o#DgR4".into());
    live_sticker.media_spec = Some(sticker_spec);
    rows.push(live_sticker);
    let mut file = at("media-8", TOM, "flat-12-lease.pdf", false, now - 400);
    file.media = Media::File;
    let mut file_spec = spec(Media::File, "application/pdf");
    file_spec.size = Some(1_468_006);
    file_spec.aspect = 1.0;
    file.media_spec = Some(file_spec);
    rows.push(file);
    let mut tall = photo(
        "media-9",
        ME,
        "shot this on the walk over",
        true,
        now - 300,
        1,
    );
    tall.tick = Tick::Delivered;
    rows.push(tall);
    rows.push(at(
        "media-10",
        MAYA,
        "three from the roof",
        false,
        now - 210,
    ));
    // A three-image gallery at the end, where the timeline opens: one row draws
    // the grid, two collapse.
    rows.push(photo("media-2", MAYA, "", false, now - 200, 0));
    rows.push(photo("media-3", MAYA, "", false, now - 190, 1));
    rows.push(photo("media-4", MAYA, "", false, now - 180, 2));
    rows
}

/// Replies: a quote that jumps, a reply to an image, and a reply whose original
/// is no longer loaded (the toast path).
pub fn replies(now: i64) -> Vec<Msg> {
    let mut rows = Vec::new();
    rows.push(at("reply-1", MAYA, "on my way", false, now - 1500));
    let mut answer = at("reply-2", ME, "perfect, see you in ten", true, now - 1400);
    answer.reply = Some(ReplyRef {
        sender: MAYA.into(),
        excerpt: "on my way".into(),
        event_id: Some("reply-1".into()),
    });
    answer.tick = Tick::Read;
    rows.push(answer);
    rows.push(photo(
        "reply-3",
        MAYA,
        "the view from the roof",
        false,
        now - 1200,
        0,
    ));
    let mut to_photo = at("reply-4", TOM, "that balcony though", false, now - 1100);
    to_photo.reply = Some(ReplyRef {
        sender: MAYA.into(),
        excerpt: "the view from the roof".into(),
        event_id: None,
    });
    rows.push(to_photo);
    // A long paragraph, so the quote sits above a wrapped body.
    let mut long = at(
        "reply-5",
        PRIYA,
        "So the short version is: the landlord finally fixed the radiator, the neighbours are \
         quiet, and there's a balcony that gets sun until about four. I think we should take it — \
         the only catch is the kitchen is smaller than the one we looked at on Tuesday.",
        false,
        now - 900,
    );
    long.reply = Some(ReplyRef {
        sender: TOM.into(),
        excerpt: "that balcony though".into(),
        event_id: Some("reply-4".into()),
    });
    rows.push(long);
    rows.push(at(
        "reply-6",
        MAYA,
        "agreed, let's take it",
        false,
        now - 600,
    ));
    rows
}

/// Reactions: a row with one, one with four, one with seven (the overflow chip)
/// and one of ours.
pub fn reactions(now: i64) -> Vec<Msg> {
    let mut rows = Vec::new();
    let mut one = at(
        "react-1",
        MAYA,
        "we're outside whenever you're ready",
        false,
        now - 900,
    );
    one.reactions = vec![Reaction {
        emoji: "❤️".into(),
        count: 3,
        mine: true,
        senders: vec!["You".into(), "Maya".into(), "Tom".into()],
    }];
    rows.push(one);
    let mut four = at(
        "react-2",
        TOM,
        "booked the table for eight",
        false,
        now - 800,
    );
    four.reactions = vec![
        Reaction {
            emoji: "👍".into(),
            count: 4,
            mine: false,
            senders: vec!["Maya".into(), "Tom".into(), "Priya".into(), "Sam".into()],
        },
        Reaction {
            emoji: "😂".into(),
            count: 1,
            mine: false,
            senders: vec!["Maya".into()],
        },
        Reaction {
            emoji: "🎉".into(),
            count: 2,
            mine: true,
            senders: vec!["You".into(), "Tom".into()],
        },
        Reaction {
            emoji: "🔥".into(),
            count: 1,
            mine: false,
            senders: vec!["Priya".into()],
        },
    ];
    rows.push(four);
    let mut seven = at(
        "react-3",
        PRIYA,
        "the build finally went green",
        false,
        now - 700,
    );
    seven.reactions = [
        ("❤️", 3, false),
        ("😂", 2, false),
        ("👍", 5, false),
        ("🎉", 1, true),
        ("🔥", 2, false),
        ("🙌", 1, false),
        ("🚀", 4, false),
    ]
    .into_iter()
    .map(|(emoji, count, mine)| {
        let mut senders: Vec<String> = Vec::new();
        if mine {
            senders.push("You".into());
        }
        for name in ["Maya", "Tom", "Priya", "Sam", "Ade"] {
            if senders.len() < count as usize {
                senders.push(name.into());
            }
        }
        while senders.len() < count as usize {
            senders.push("Someone".into());
        }
        Reaction {
            emoji: emoji.into(),
            count,
            mine,
            senders,
        }
    })
    .collect();
    rows.push(seven);
    let mut mine = at("react-4", ME, "nice work on this 🎉", true, now - 600);
    mine.tick = Tick::Read;
    mine.reactions = vec![Reaction {
        emoji: "❤️".into(),
        count: 1,
        mine: false,
        senders: vec!["Maya".into()],
    }];
    rows.push(mine);
    rows.push(at("react-5", MAYA, "see you tomorrow", false, now - 300));
    rows
}

/// Link previews: one with an `og:image`, one without (the text takes the
/// width), and a body with a bare URL that must be styled and clickable.
pub fn links(now: i64) -> Vec<Msg> {
    let mut rows = Vec::new();
    let mut with_image = at(
        "link-1",
        MAYA,
        "this is the one I meant: https://example.com/balcony-guide",
        false,
        now - 900,
    );
    with_image.link_preview = Some(LinkPreview {
        title: "A small guide to balcony light".into(),
        domain: "example.com".into(),
        description: "Where the sun lands, hour by hour, from a flat in the fourth arrondissement."
            .into(),
        url: "https://example.com/balcony-guide".into(),
        image: Some(MediaSpec::avatar("mxc://mock/og-image")),
        seed: beeper_lite_ui_model::mock::hash64("example.com"),
    });
    rows.push(with_image);
    let mut without = at("link-2", TOM, "and the listing itself", false, now - 800);
    without.link_preview = Some(LinkPreview {
        title: "2-bed apartment, 11th".into(),
        domain: "listings.example".into(),
        description: String::new(),
        url: "https://listings.example/2-bed".into(),
        image: None,
        seed: 7,
    });
    rows.push(without);
    let mut mine = at(
        "link-3",
        ME,
        "no preview here, just https://example.com/plain",
        true,
        now - 600,
    );
    mine.tick = Tick::Read;
    rows.push(mine);
    rows
}

/// The quiet states: an edit, a redaction, an undecryptable event, a failed
/// send, a notice and the tick walk.
pub fn states(now: i64) -> Vec<Msg> {
    let mut rows = Vec::new();
    // Two days, so a divider shows above the older group.
    rows.push(at(
        "state-1",
        MAYA,
        "did you see the new place?",
        false,
        now - DAY - 3_600,
    ));
    let mut edited = at(
        "state-2",
        TOM,
        "I booked the table for 8",
        false,
        now - DAY - 3_000,
    );
    edited.edited = true;
    rows.push(edited);
    let mut mine = at(
        "state-3",
        ME,
        "I'll take the keys on Friday",
        true,
        now - DAY - 2_400,
    );
    mine.tick = Tick::Read;
    rows.push(mine);
    // Today.
    rows.push(at(
        "state-4",
        MAYA,
        "morning! the radiator is fixed",
        false,
        now - 1_500,
    ));
    let mut notice = at("state-5", "", "Priya joined the chat", false, now - 1_200);
    notice.notice = true;
    rows.push(notice);
    let mut redacted = at("state-6", TOM, "the old draft", false, now - 1_000);
    redacted.redacted = true;
    rows.push(redacted);
    let mut utd = at("state-7", PRIYA, "", false, now - 800);
    utd.utd = true;
    rows.push(utd);
    let mut failed = at("state-8", ME, "on my way", true, now - 600);
    failed.tick = Tick::Failed;
    rows.push(failed);
    let mut sent = at("state-9", ME, "still on my way", true, now - 500);
    sent.tick = Tick::Sent;
    rows.push(sent);
    let mut delivered = at("state-10", ME, "outside now", true, now - 400);
    delivered.tick = Tick::Delivered;
    rows.push(delivered);
    let mut read = at("state-11", ME, "see you in a sec", true, now - 300);
    read.tick = Tick::Read;
    rows.push(read);
    rows
}

/// A group run: the same sender three times, then a second sender, so the
/// avatar/name grouping is visible, with per-sender name colours.
pub fn group(now: i64) -> Vec<Msg> {
    let mut rows = Vec::new();
    rows.push(at(
        "group-1",
        MAYA,
        "we're outside whenever you're ready",
        false,
        now - 900,
    ));
    rows.push(at("group-2", MAYA, "no rush though", false, now - 880));
    rows.push(at("group-3", MAYA, "I brought the keys", false, now - 860));
    rows.push(at("group-4", TOM, "coming down now", false, now - 700));
    rows.push(at(
        "group-5",
        PRIYA,
        "me too, two minutes",
        false,
        now - 690,
    ));
    rows.push(at("group-6", PRIYA, "hold the lift", false, now - 680));
    let mut mine = at("group-7", ME, "on the way", true, now - 500);
    mine.tick = Tick::Delivered;
    rows.push(mine);
    // A five-minute gap breaks a run even for the same sender.
    rows.push(at("group-8", ME, "almost there", true, now - 500 + 400));
    rows
}

/// Two long paragraphs and one short line: the variable-height measurement
/// test and the cross-bubble selection test.
pub fn text_block(now: i64) -> Vec<Msg> {
    let mut rows = Vec::new();
    rows.push(at("sel-1", MAYA, "first bubble text", false, now - 900));
    rows.push(at(
        "sel-2",
        TOM,
        "a much longer bubble: the landlord finally fixed the radiator, the neighbours are quiet, \
         and there's a balcony that gets sun until about four, which is the whole reason we wanted \
         this flat in the first place, so I think we should take it despite the kitchen.",
        false,
        now - 800,
    ));
    rows.push(at("sel-3", PRIYA, "third bubble text", false, now - 700));
    rows
}

/// A HEIC still with only its container size (the mock has no decoder): the
/// bubble must reserve the right aspect box.
pub fn heic(now: i64) -> Vec<Msg> {
    let mut rows = Vec::new();
    rows.push(at(
        "heic-1",
        MAYA,
        "this one came off the phone as HEIC",
        false,
        now - 900,
    ));
    let mut still = at("heic-2", MAYA, "", false, now - 800);
    still.media = Media::Image;
    let mut heic_spec = spec(Media::Image, "image/heic");
    heic_spec.aspect = 3024.0 / 4032.0;
    heic_spec.width = 4032;
    heic_spec.height = 3024;
    // A photo's own blurred colours, so the placeholder is not a flat block.
    heic_spec.blurhash = Some("L6PZfSi_.AyE_3t7t7R**0o#DgR4".into());
    still.media_spec = Some(heic_spec);
    rows.push(still);
    // A text row between the two photos: consecutive media collapse into one
    // gallery, and the HEIC still is a single bubble whose aspect the test checks.
    rows.push(at(
        "heic-4",
        TOM,
        "and here it is as a JPEG",
        false,
        now - 780,
    ));
    let mut jpeg = at("heic-3", MAYA, "", false, now - 760);
    jpeg.media = Media::Image;
    let mut jpeg_spec = spec(Media::Image, "image/jpeg");
    jpeg_spec.aspect = 0.75;
    jpeg_spec.blurhash = Some("LEHV6nWB2yk8pyo0adR*.7kCMdnj".into());
    jpeg.media_spec = Some(jpeg_spec);
    rows.push(jpeg);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures_are_ordered_and_deterministic() {
        let now = 1_763_251_200;
        for rows in [
            media(now),
            replies(now),
            reactions(now),
            links(now),
            states(now),
            group(now),
            text_block(now),
            heic(now),
        ] {
            assert!(
                rows.windows(2).all(|w| w[0].ts <= w[1].ts),
                "timestamps ascend"
            );
            let again = rows.clone();
            assert_eq!(rows, again);
        }
    }

    #[test]
    fn every_bubble_variant_is_covered() {
        let now = 1_763_251_200;
        let all: Vec<Msg> = [media(now), replies(now), links(now), states(now)].concat();
        for kind in [
            Media::Image,
            Media::Video,
            Media::Voice,
            Media::Sticker,
            Media::File,
        ] {
            assert!(all.iter().any(|m| m.media == kind), "no {kind:?} fixture");
        }
        assert!(all.iter().any(|m| m.reply.is_some()));
        assert!(all.iter().any(|m| m.edited));
        assert!(all.iter().any(|m| m.redacted));
        assert!(all.iter().any(|m| m.utd));
        assert!(all.iter().any(|m| m.link_preview.is_some()));
        assert!(all.iter().any(|m| m.tick == Tick::Failed));
        assert!(all.iter().any(|m| m.notice));
    }
}
