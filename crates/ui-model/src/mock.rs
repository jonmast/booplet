//! Deterministic fixtures: the same 1,000-chat Beeper account the retired GTK
//! app's `MockBackend` fabricated (same PRNG, seed, pools and weights), in plain
//! data.
//!
//! The account is a fixture, not a simulation: the UI owns sending, drafts and
//! local mutations. That is what keeps the Rune state single-owner and makes the
//! mock reproducible in a test without a window.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use booplet_core::classify::ChatType;
use booplet_core::features::RoomCapabilities;
use booplet_core::roomlist::preview_line;
use booplet_core::util::preview_body;

use crate::backend::{Backend, BackendEvent, MediaRequest, Outgoing, WakeFn};
use crate::model::{
    Account, Avatar, Chat, Media, Member, Msg, Network, Reaction, ReplyRef, Tick, inbox_order,
};
use crate::seed::hash64;

// ---------------------------------------------------------------------------
// Deterministic PRNG (identical to the retired GTK backend's)
// ---------------------------------------------------------------------------

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9e37_79b9_7f4a_7c15)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            lo
        } else {
            lo + (self.next() % ((hi - lo) as u64)) as i64
        }
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() as f64 / u64::MAX as f64) < p
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len() as u64) as usize]
    }
}

pub const DAY: i64 = 86_400;

/// How far back the mock's fixture history goes. `older` fabricates pages from
/// its cursor, so without a floor a search for a term that never matches would
/// page forever; this is the mock's "start of the room" (the live adapter learns
/// the same thing from `/messages` returning no `end` token).
pub const HISTORY_DAYS: i64 = 120;

/// One message this old (or older) is where the fixture puts the archive marker:
/// a phrase that appears in no pool, so "finding a hit beyond the loaded pages"
/// has a deterministic needle to look for.
pub const DEEP_AFTER_DAYS: i64 = 30;
pub const DEEP_BODY: &str = "the old landlord left the boiler serial in the top drawer";

/// The mock's reactor cast. Deterministic, so a "who reacted" still and a test
/// name the same people; a count above the cast repeats the neutral "Someone".
const REACTORS: [&str; 4] = ["Maya", "Tom", "Priya", "Sam"];

fn mock_senders(rng: &mut Rng, count: u32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for _ in 0..count {
        let name = *rng.pick(&REACTORS);
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    while (out.len() as u32) < count {
        out.push("Someone".to_string());
    }
    out
}

/// Aspect ratios (w / h) of the procedural photos the mock references by index.
pub const PHOTO_RATIO: [f32; 3] = [3.0 / 2.0, 3.0 / 4.0, 16.0 / 9.0];

/// Wall-clock seconds, or the frozen value from `BOOPLET_NOW` when set.
///
/// Goldens must not drift with the wall clock: the inbox's relative times ("6m",
/// "14:22") and the day dividers are derived from `now`, so `rune-snap.sh` sets
/// `BOOPLET_NOW` to a fixed instant. The value is read once per process.
pub fn now_secs() -> i64 {
    use std::sync::OnceLock;
    static FROZEN: OnceLock<Option<i64>> = OnceLock::new();
    let frozen = FROZEN.get_or_init(|| {
        std::env::var("BOOPLET_NOW")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
    });
    if let Some(t) = frozen {
        return *t;
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Pools (copied from the retired GTK backend)
// ---------------------------------------------------------------------------

const FIRST: &[&str] = &[
    "Maya", "Daniel", "Priya", "Tom", "Sofia", "Liam", "Noor", "Ethan", "Amara", "Jonas", "Elena",
    "Marcus", "Yuki", "Ines", "Omar", "Clara", "Felix", "Rosa", "Hugo", "Nadia", "Sam", "Leah",
    "Ben", "Anika", "Diego", "Freya", "Kai", "Zoe", "Ravi", "Mila", "Oskar", "Tess", "Andre",
    "Lina", "Noah", "Ivy", "Kofi", "Ruth", "Viktor", "Hana", "Miles", "Nora", "Pablo", "Sana",
    "Eli", "Greta", "Jae", "Lucia", "Theo", "Wren",
];

const LAST: &[&str] = &[
    "Chen",
    "Okafor",
    "Bauer",
    "Silva",
    "Kowalski",
    "Nakamura",
    "Haddad",
    "Larsen",
    "Moreau",
    "Rossi",
    "Novak",
    "Fischer",
    "Reyes",
    "Walter",
    "Ibrahim",
    "Sato",
    "Klein",
    "Duarte",
    "Meyer",
    "Ali",
    "Berger",
    "Costa",
    "Nguyen",
    "Olsen",
    "Petrov",
    "Quinn",
    "Rahman",
    "Varga",
    "Weiss",
    "Lindqvist",
    "Osei",
    "Ferreira",
    "Hartmann",
    "Yilmaz",
    "Kim",
    "Dubois",
    "Bianchi",
    "Andersen",
];

const GROUP_NAMES: &[(Network, &[&str])] = &[
    (
        Network::IMessage,
        &[
            "Sunday Hikers",
            "Family",
            "Apartment 4B",
            "Book Club",
            "Cabin Trip 🏔️",
            "Soccer Parents",
            "Maya & Tom",
            "Roomies",
            "Thanksgiving Plans",
            "Neighborhood Watch",
            "D&D Tuesdays",
        ],
    ),
    (
        Network::WhatsApp,
        &[
            "Familia ❤️",
            "München Crew",
            "Flat 12",
            "Choir Practice",
            "Ravi's Wedding",
            "Neighbours",
            "CS Study Group",
            "Lisbon Trip",
            "Cousins",
            "Wine & Cheese",
            "Football ⚽",
        ],
    ),
    (
        Network::Signal,
        &[
            "Privacy Book Club",
            "Node Ops",
            "Trail Running",
            "Crypto Tea",
            "Local Mesh",
            "Board Games",
            "Bike Repair",
            "Alice & Bob",
        ],
    ),
    (
        Network::Telegram,
        &[
            "Rust Daily · Updates",
            "Frontend Weekly",
            "Berlin Meetups",
            "Design Critique",
            "Cookbook Club",
            "Home Automation",
            "Photo Walks",
            "Type Nerdery",
            "Local First",
        ],
    ),
    (
        Network::Discord,
        &[
            "general — Rust Guild",
            "design-system",
            "gaming-night",
            "frontend-help",
            "MEE6",
            "Dyno",
            "Carl-bot",
            "release-plz",
            "off-topic",
        ],
    ),
    (
        Network::Sms,
        &["Mom", "Dad", "Soccer Team", "Pizza Night", "Landlord"],
    ),
];

const OWN: &[&str] = &[
    "on my way",
    "haha yes",
    "sounds good, see you then",
    "I'll take a look after lunch",
    "just sent you the file",
    "perfect, thanks!",
    "I can do Thursday",
    "that's wild 😂",
    "let me know how it goes",
    "grabbing coffee, want anything?",
    "I think we're overthinking it",
    "OK — booking it now",
    "will be there in 5",
    "sure thing",
    "let's talk about it tomorrow",
    "nice work on this 🎉",
    "adding it to the list",
    "good call",
];

const INCOMING: &[&str] = &[
    "did you see the new place?",
    "we're outside whenever you're ready",
    "that was a great call",
    "sending the photos now",
    "can you send me the address?",
    "I booked the table for 8",
    "the build finally went green",
    "how did the interview go?",
    "we should do this again soon",
    "I'm running about ten minutes late",
    "are you free tomorrow morning?",
    "the train is delayed again",
    "just landed, will call after I get my bag",
    "that's exactly what I meant",
    "no worries at all",
    "let me check and get back to you",
];

const DISCORD_BODIES: &[&str] = &[
    "anyone around for a game later?",
    "pushed a fix to main",
    "this crate is so nice to use",
    "lol",
    "does anyone have the link to the design file?",
    "CI is failing on windows again",
    "making some coffee, back in 10",
    "that's a skill issue",
    "the new renderer is buttery smooth",
    "who's reviewing #482?",
    "gg",
    "I'll take a look after work",
    "we hit 1000 stars ⭐",
    "the type inference here is wild",
];

const TELEGRAM_BODIES: &[&str] = &[
    "📌 Weekly digest: 12 new crates, 3 releases",
    "the meetup is on the 21st, RSVP in the pinned message",
    "new nightly is out, no regressions",
    "does anyone want to pair on the parser?",
    "slides from last night are up",
    "this talk is worth an hour of your time",
];

const WA_BODIES: &[&str] = &[
    "ok see you there 👍",
    "did you get the groceries?",
    "call me when you can",
    "the kids are asleep",
    "I'll pick up the parcel tomorrow",
    "send me the recipe please",
    "we're at the park if you want to join",
    "that photo is amazing 😍",
];

const SIGNAL_BODIES: &[&str] = &[
    "key rotation is done",
    "moved us to the new group",
    "the doc is encrypted, link works",
    "verified your safety number",
    "no metadata, no problem",
    "call at 9?",
];

const SMS_BODIES: &[&str] = &[
    "Your verification code is 481-902",
    "Appointment confirmed for Tue 10:30",
    "Package delivered to the front desk",
    "Reply STOP to unsubscribe",
    "Dinner at 7?",
];

const IMESSAGE_BODIES: &[&str] = &[
    "reacted ❤️ to your message",
    "laughed at your message",
    "shared a photo",
    "you: see you soon!",
    "checking in — how's the new apartment?",
];

fn pick_body(rng: &mut Rng, net: Network) -> &'static str {
    match net {
        Network::Discord => rng.pick(DISCORD_BODIES),
        Network::Telegram => rng.pick(TELEGRAM_BODIES),
        Network::WhatsApp => rng.pick(WA_BODIES),
        Network::Signal => rng.pick(SIGNAL_BODIES),
        Network::Sms => rng.pick(SMS_BODIES),
        Network::IMessage => rng.pick(IMESSAGE_BODIES),
        Network::Other => rng.pick(INCOMING),
    }
}

fn phone(rng: &mut Rng) -> String {
    let area = [415, 510, 646, 954, 312, 206, 787, 833][rng.below(8) as usize];
    format!("({area}) {}-{:04}", 555 + rng.below(100), rng.below(10_000))
}

fn group_members(chat_id: &str, count: u32) -> Vec<String> {
    let mut rng = Rng::new(hash64(&format!("members-{chat_id}")));
    let mut names = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut guard = 0;
    while names.len() < count.min(5) as usize && guard < 60 {
        guard += 1;
        let name = format!("{} {}", rng.pick(FIRST), rng.pick(LAST));
        if seen.insert(name.clone()) {
            names.push(name);
        }
    }
    names
}

/// The Matrix id the mock gives one fixture participant: `@first.last:mock.local`.
fn member_id(name: &str) -> String {
    let mut local = String::new();
    for c in name.chars() {
        if c.is_alphanumeric() {
            local.extend(c.to_lowercase());
        } else if !local.is_empty() && !local.ends_with('.') {
            local.push('.');
        }
    }
    let local = local.trim_matches('.').to_string();
    let local = if local.is_empty() {
        "member".to_string()
    } else {
        local
    };
    format!("@{local}:mock.local")
}

/// Fixture members for the composer's `@` picker and the info panel's roster.
///
/// A group offers the names the timeline fixtures use, then fills the rest of
/// the chat's joined count with deterministic names, so the panel can list the
/// whole roster the row claims. This account itself is the last row
/// ([`Member::me`]): the picker filters it out, the panel shows it.
fn members_of(chat: &Chat) -> Vec<Member> {
    if chat.is_dm {
        return vec![
            Member::new(member_id(&chat.name), chat.name.clone()),
            Member::me("@you:mock.local", "You"),
        ];
    }
    let others = (chat.members as usize).saturating_sub(1);
    let mut out: Vec<Member> = chat
        .member_names
        .iter()
        .take(others)
        .map(|name| Member::new(member_id(name), name.clone()))
        .collect();
    let mut rng = Rng::new(hash64(&format!("roster-{}", chat.id)));
    let mut guard = 0;
    while out.len() < others && guard < others * 8 + 32 {
        guard += 1;
        let name = format!("{} {}", rng.pick(FIRST), rng.pick(LAST));
        if out.iter().any(|member| member.name == name) {
            continue;
        }
        out.push(Member::new(member_id(&name), name));
    }
    // The fixture's name pools can collide: finish the roster with numbered
    // names rather than handing the panel fewer people than the row claims.
    while out.len() < others {
        let name = format!("Member {}", out.len() + 1);
        out.push(Member::new(member_id(&name), name));
    }
    out.push(Member::me("@you:mock.local", "You"));
    out
}

// ---------------------------------------------------------------------------
// The account
// ---------------------------------------------------------------------------

pub fn chats(count: usize) -> Vec<Chat> {
    let mut rng = Rng::new(0xB33F_E12A_9D5C_0042);
    let now = now_secs();
    let mut out: Vec<Chat> = Vec::with_capacity(count);
    let mut used: std::collections::HashMap<String, u32> = std::collections::HashMap::new();

    let networks = [
        (Network::WhatsApp, 29),
        (Network::IMessage, 22),
        (Network::Telegram, 16),
        (Network::Sms, 14),
        (Network::Signal, 13),
        (Network::Discord, 6),
    ];

    for i in 0..count {
        let mut roll = rng.below(100) as u32;
        let mut net = Network::WhatsApp;
        for (n, w) in networks {
            if roll < w {
                net = n;
                break;
            }
            roll -= w;
        }

        let is_group = rng.chance(0.34);
        let name = if is_group {
            let pool = GROUP_NAMES
                .iter()
                .find(|(n, _)| *n == net)
                .map(|(_, v)| *v)
                .unwrap_or(&["Group"][..]);
            let named_after_member = rng.chance(0.25);
            let base = if named_after_member {
                format!("{} {}", rng.pick(FIRST), rng.pick(LAST))
            } else {
                rng.pick(pool).to_string()
            };
            let entry = used.entry(format!("{net:?}{base}")).or_insert(0);
            *entry += 1;
            if *entry == 1 {
                base
            } else if net == Network::Sms {
                format!("{}, and {} others", phone(&mut rng), rng.range(2, 6))
            } else if named_after_member {
                format!("{base} & {}", rng.pick(FIRST))
            } else {
                format!("{base} · {}", rng.pick(FIRST))
            }
        } else {
            let name = format!("{} {}", rng.pick(FIRST), rng.pick(LAST));
            let entry = used.entry(format!("{net:?}{name}")).or_insert(0);
            *entry += 1;
            if *entry > 1 {
                format!("{name} {}", *entry + 1)
            } else {
                name
            }
        };
        let name = if net == Network::Sms && !is_group && rng.chance(0.55) {
            phone(&mut rng)
        } else {
            name
        };

        let id = format!("chat-{i:04}");
        let members = if is_group { rng.range(3, 42) as u32 } else { 2 };
        let member_names = if is_group {
            group_members(&id, members)
        } else {
            Vec::new()
        };

        let ii = i as i64;
        let minutes = 3 + ii * 23 + (ii * ii) / 34 + rng.range(0, 240);
        let ts = now - minutes * 60;

        let unread = if ii < 12 {
            rng.range(1, 4) as u32
        } else if rng.chance(0.31) {
            let r = rng.next();
            if r % 7 == 0 {
                rng.range(8, 30) as u32
            } else if r % 3 == 0 {
                1
            } else {
                rng.range(2, 7) as u32
            }
        } else {
            0
        };

        let muted = rng.chance(0.13);
        let mention = unread > 0 && rng.chance(0.14);
        let draft = rng.chance(0.09);

        let own = rng.chance(0.32);
        // A few group rows have a sender the client cannot resolve (a ghost or a
        // raw remote id); core renders those as the neutral `Someone: …`.
        let group_sender = if is_group {
            if rng.chance(0.12) {
                None
            } else {
                Some(rng.pick(FIRST).to_string())
            }
        } else {
            None
        };
        let base_body = pick_body(&mut rng, net);
        let chat_type = if is_group {
            ChatType::Group
        } else {
            ChatType::Dm
        };
        // Beeper's preview rules live in one place in core (the same function
        // `RoomRow::preview_line` uses), so the mock and the live adapter show
        // the same line: `You:` for own messages, no sender in a DM, and
        // `Someone:` when a group sender is unresolved.
        let preview = if draft {
            format!("Draft: {}", rng.pick(OWN))
        } else {
            preview_line(&base_body, group_sender.as_deref(), own, chat_type)
        };

        let tick = if own {
            match net {
                Network::Discord => Tick::None,
                Network::Sms => Tick::Sent,
                _ if rng.chance(0.4) => Tick::Read,
                _ => Tick::Delivered,
            }
        } else {
            Tick::None
        };

        out.push(Chat {
            id: id.clone(),
            name: name.clone(),
            network: net,
            is_dm: !is_group,
            members,
            member_names,
            avatar_seed: hash64(&format!("{name}{}", i % 7)),
            ts,
            unread,
            mention,
            muted,
            pinned: ii < 3,
            favourite_order: None,
            archived: false,
            draft,
            preview: preview_body(&preview, 120),
            tick,
            caps: caps_for(net),
        });
    }
    out.sort_by(inbox_order);
    out
}

/// The capabilities a mock network's bridge would advertise.
///
/// SMS mirrors `mautrix/gmessages`' `smsCaps`: the network has no replies,
/// edits, redactions or typing notifications, partial reactions, and MSC2530
/// captions on every media type except voice. Every other mock network is a
/// fully capable bridge (the native-room default), so the gating is visible on
/// the SMS chats a scene opens and absent everywhere else.
fn caps_for(net: Network) -> RoomCapabilities {
    let mut caps = RoomCapabilities::default();
    if net == Network::Sms {
        caps.reply = false;
        caps.edit = false;
        caps.delete = false;
        caps.typing = false;
        caps.files.voice.caption = false;
    }
    caps
}

/// A plausible timeline for one chat: grouped by day, with group notices, reply
/// quotes, reactions, media and delivery ticks. Chat 0 gets a curated tail that
/// exercises every bubble variant.
pub fn messages(chat: &Chat) -> Vec<Msg> {
    let now = now_secs();
    let mut rng = Rng::new(hash64(&chat.id));
    let mut out = Vec::new();
    let mut ts = now - 3 * DAY + rng.range(0, 5000);
    let mut last: Option<(String, String)> = None;
    let mut n = 0u32;

    while ts < now - 90 {
        if !chat.is_dm && rng.chance(0.09) {
            let who = chat
                .member_names
                .first()
                .cloned()
                .unwrap_or_else(|| "Sam".into());
            let action = match rng.below(4) {
                0 => "joined the chat",
                1 => "changed the subject",
                2 => "added a photo to the album",
                _ => "pinned a message",
            };
            let mut m = Msg::new(
                format!("{}-n{n}", chat.id),
                String::new(),
                format!("{who} {action}"),
                false,
                ts,
            );
            m.notice = true;
            out.push(m);
            n += 1;
        }

        let mine = rng.chance(if chat.is_dm { 0.42 } else { 0.34 });
        let sender = if mine {
            "You".to_string()
        } else if chat.is_dm {
            chat.name.clone()
        } else {
            chat.member_names
                .get(rng.below(chat.member_names.len().max(1) as u64) as usize)
                .cloned()
                .unwrap_or_else(|| chat.name.clone())
        };

        let body = if chat.network == Network::Discord {
            rng.pick(DISCORD_BODIES).to_string()
        } else if mine {
            rng.pick(OWN).to_string()
        } else if rng.chance(0.4) {
            pick_body(&mut rng, chat.network).to_string()
        } else {
            rng.pick(INCOMING).to_string()
        };

        let media = if rng.chance(0.05) {
            match rng.below(4) {
                0 => Media::Image,
                1 => Media::Voice,
                2 => Media::Video,
                _ => Media::Image,
            }
        } else {
            Media::None
        };

        let mut m = Msg::new(
            format!("{}-m{n}", chat.id),
            sender.clone(),
            body.clone(),
            mine,
            ts,
        );
        m.media = media;
        if media == Media::Image {
            m.photo = Some((n as usize + rng.below(3) as usize) % 3);
        }
        m.reply = match (&last, rng.chance(0.16)) {
            (Some((s, b)), true) => Some(ReplyRef {
                sender: s.clone(),
                excerpt: preview_body(b, 60),
                event_id: None,
            }),
            _ => None,
        };
        m.reactions = if rng.chance(0.18) {
            let mut r = Vec::new();
            for emoji in ["❤️", "😂", "👍", "🎉"] {
                if rng.chance(0.35) {
                    let count = rng.range(1, 4) as u32;
                    r.push(Reaction {
                        emoji: emoji.to_string(),
                        count,
                        mine: false,
                        senders: mock_senders(&mut rng, count),
                    });
                }
            }
            r
        } else {
            Vec::new()
        };
        m.tick = if mine {
            match chat.network {
                Network::Discord => Tick::None,
                _ if rng.chance(0.35) => Tick::Read,
                _ => Tick::Delivered,
            }
        } else {
            Tick::None
        };

        last = Some((sender, body));
        out.push(m);
        n += 1;
        ts += rng.range(40, 2600);
    }

    if chat.id == "chat-0000" {
        curated_tail(chat, &mut out, now);
    }
    out
}

/// The first chat's last screenful: a short line, a long wrapped paragraph, a
/// reply quote, a 3:2 photo, a tall portrait, reactions on an incoming message
/// and a voice note.
fn curated_tail(chat: &Chat, out: &mut Vec<Msg>, now: i64) {
    let name = chat.name.clone();
    let base = out.last().map(|m| m.ts + 300).unwrap_or(now - 5400);
    let step = 240;
    let mut at = base;
    let mut push = |m: Msg| {
        out.push(m);
    };

    push(Msg::new(
        "cur-1",
        name.clone(),
        "did you see the new place?",
        false,
        at,
    ));
    at += step;

    let mut mine = Msg::new("cur-2", "You", "on my way", true, at);
    mine.tick = Tick::Read;
    push(mine);
    at += step;

    push(Msg::new(
        "cur-3",
        name.clone(),
        "So the short version is: the landlord finally fixed the radiator, the neighbours are \
         quiet, and there's a balcony that gets sun until about four. I think we should take it — \
         the only catch is the kitchen is smaller than the one we looked at on Tuesday.",
        false,
        at,
    ));
    at += step;

    let mut reply = Msg::new(
        "cur-4",
        name.clone(),
        "that's exactly what I meant",
        false,
        at,
    );
    reply.reply = Some(ReplyRef {
        sender: name.clone(),
        excerpt: "on my way".into(),
        event_id: None,
    });
    push(reply);
    at += step;

    let mut photo = Msg::new("cur-5", name.clone(), "the view from the roof", false, at);
    photo.media = Media::Image;
    photo.photo = Some(0);
    push(photo);
    at += step;

    let mut tall = Msg::new("cur-6", "You", "shot this on the walk over", true, at);
    tall.media = Media::Image;
    tall.photo = Some(1);
    tall.tick = Tick::Delivered;
    push(tall);
    at += step;

    let mut reacted = Msg::new(
        "cur-7",
        name.clone(),
        "we're outside whenever you're ready",
        false,
        at,
    );
    reacted.reactions = vec![
        Reaction {
            emoji: "❤️".into(),
            count: 3,
            mine: true,
            senders: vec!["You".into(), "Maya".into(), "Tom".into()],
        },
        Reaction {
            emoji: "😂".into(),
            count: 1,
            mine: false,
            senders: vec!["Priya".into()],
        },
        Reaction {
            emoji: "🎉".into(),
            count: 2,
            mine: false,
            senders: vec!["Sam".into(), "Maya".into()],
        },
    ];
    push(reacted);
    at += step;

    let mut voice = Msg::new("cur-8", "You", String::new(), true, at);
    voice.media = Media::Voice;
    voice.tick = Tick::Read;
    push(voice);
    at += step;

    let mut pano = Msg::new("cur-9", name, "and the long way home", false, at);
    pano.media = Media::Image;
    pano.photo = Some(2);
    push(pano);
}

/// One page of history older than `before`, for back-pagination, newest first.
///
/// The fixture's older history is a finite, **deterministic** list per chat
/// ([`history`]), not a function of the cursor: a search walk and a jump may page
/// it with different page sizes (or after the reader scrolled up), and the same
/// message has to keep the same id and timestamp in every path. `before` only
/// selects where to resume.
pub fn older(chat: &Chat, before: i64, n: usize) -> Vec<Msg> {
    history(chat)
        .iter()
        .rev()
        .filter(|m| m.ts < before)
        .take(n)
        .cloned()
        .collect()
}

/// The chat's whole fixture history, oldest first, cached for the process.
///
/// It spans [`HISTORY_DAYS`] and carries [`DEEP_BODY`] at a fixed cadence once a
/// row is older than [`DEEP_AFTER_DAYS`]: that is the deterministic "message from
/// months ago" a history search is tested against.
pub fn history(chat: &Chat) -> std::sync::Arc<Vec<Msg>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<Vec<Msg>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock()
        && let Some(rows) = map.get(&chat.id)
    {
        return rows.clone();
    }
    let rows = Arc::new(build_history(chat));
    if let Ok(mut map) = cache.lock() {
        map.insert(chat.id.clone(), rows.clone());
    }
    rows
}

/// The mock's room start: [`HISTORY_DAYS`] before now, whatever chat.
pub fn history_start() -> i64 {
    now_secs() - HISTORY_DAYS * DAY
}

fn build_history(chat: &Chat) -> Vec<Msg> {
    /// A ceiling so a small `HISTORY_DAYS` change cannot make one chat huge.
    const MAX_ROWS: usize = 12_000;
    let now = now_secs();
    let floor = now - HISTORY_DAYS * DAY;
    let deep_at = now - DEEP_AFTER_DAYS * DAY;
    let mut rng = Rng::new(hash64(&chat.id) ^ hash64("history"));
    let mut ts = now - 4 * DAY;
    let mut out: Vec<Msg> = Vec::new();
    let mut n = 0usize;
    while ts > floor && out.len() < MAX_ROWS {
        let mine = rng.chance(if chat.is_dm { 0.42 } else { 0.34 });
        let sender = if mine {
            "You".to_string()
        } else if chat.is_dm {
            chat.name.clone()
        } else {
            chat.member_names
                .get(rng.below(chat.member_names.len().max(1) as u64) as usize)
                .cloned()
                .unwrap_or_else(|| chat.name.clone())
        };
        // Every 37th archived row is the marker: fixed cadence, so the search and
        // the jump find the same message with any page size.
        let body = if ts < deep_at && n.is_multiple_of(37) {
            DEEP_BODY.to_string()
        } else if mine {
            rng.pick(OWN).to_string()
        } else if rng.chance(0.45) {
            rng.pick(INCOMING).to_string()
        } else {
            pick_body(&mut rng, chat.network).to_string()
        };
        let mut m = Msg::new(format!("{}-h{n}", chat.id), sender, body, mine, ts);
        if rng.chance(0.06) {
            m.media = Media::Image;
            m.photo = Some(rng.below(3) as usize);
        }
        m.tick = if mine { Tick::Read } else { Tick::None };
        out.push(m);
        n += 1;
        ts -= rng.range(120, 2800);
    }
    out.reverse();
    out
}

/// One incoming message for the mock stream: the pill, preview and timeline all
/// animate.
pub fn incoming(chat: &Chat, seq: u64, now: i64) -> Msg {
    let mut rng = Rng::new(hash64(&chat.id) ^ hash64(&format!("stream-{seq}")));
    let body = if rng.chance(0.25) {
        rng.pick(INCOMING).to_string()
    } else {
        pick_body(&mut rng, chat.network).to_string()
    };
    let sender = if chat.is_dm {
        chat.name.clone()
    } else {
        chat.member_names
            .get(rng.below(chat.member_names.len().max(1) as u64) as usize)
            .cloned()
            .unwrap_or_else(|| chat.name.clone())
    };
    let mut m = Msg::new(format!("{}-s{seq}", chat.id), sender, body, false, now);
    m.fresh = true;
    if rng.chance(0.10) {
        m.media = Media::Image;
        m.photo = Some(rng.below(3) as usize);
    }
    if rng.chance(0.20) {
        m.reactions = vec![Reaction {
            emoji: "❤️".into(),
            count: 1,
            mine: false,
            senders: vec![rng.pick(&REACTORS).to_string()],
        }];
    }
    m
}

// ---------------------------------------------------------------------------
// The mock backend
// ---------------------------------------------------------------------------

/// An in-memory fixture account. Immutable: local sends/drafts belong to the UI
/// state, so a test can hold `&MockBackend` for the whole run.
pub struct MockBackend {
    chats: Vec<Chat>,
    accounts: Vec<Account>,
    /// Whether the new-chat dialog may create a DM. A read-only mock keeps the
    /// contacts and the existing-DM opens (both reads) and refuses a create,
    /// which is what a read-only live build offers.
    can_start: bool,
    /// The mock's one media path (booplet-80y): an avatar request is answered
    /// with a generated fixture PNG through the same event channel a live
    /// backend uses. Non-avatar requests are ignored, so the mock's procedural
    /// timeline media stays exactly as it was.
    media_tx: Sender<BackendEvent>,
    media_rx: Mutex<Option<Receiver<BackendEvent>>>,
    waker: Mutex<Option<WakeFn>>,
}

impl MockBackend {
    /// The realistic 1,000-chat account.
    pub fn new(count: usize) -> Self {
        let (media_tx, media_rx) = channel();
        MockBackend {
            chats: chats(count),
            accounts: mock_accounts(),
            can_start: true,
            media_tx,
            media_rx: Mutex::new(Some(media_rx)),
            waker: Mutex::new(None),
        }
    }

    /// The same fixture with the new-chat create path disabled (the read-only
    /// build's shape), so the dialog's greyed action has a test.
    pub fn read_only() -> Self {
        MockBackend {
            can_start: false,
            ..MockBackend::small()
        }
    }

    /// A small fixture for tests and snapshots (12 chats, instant).
    pub fn small() -> Self {
        MockBackend::new(12)
    }

    pub fn chat(&self, chat_id: &str) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == chat_id)
    }

    /// The dialog's contact book for one mock account.
    ///
    /// Half of it is real: every DM this account already has on the network
    /// becomes a contact that carries its chat id, so "open the existing DM"
    /// is exercised against the fixture rather than a stub. The rest are people
    /// with no chat yet, so both branches of the start action are reachable
    /// (booplet-k6o).
    pub fn contact_book(&self, account_id: &str) -> Option<crate::new_chat::ContactBook> {
        let account = self
            .accounts
            .iter()
            .find(|a| a.account_id() == account_id)?;
        let mut book = crate::new_chat::ContactBook::new(account_id, account.network);
        book.caps = crate::new_chat::ContactCaps {
            contact_list: true,
            resolve: true,
            any_phone: false,
            search: true,
            create_dm: true,
        };
        let mut known: Vec<crate::new_chat::Contact> = self
            .chats
            .iter()
            .filter(|c| c.is_dm && c.network == account.network)
            .take(4)
            .enumerate()
            .map(|(i, c)| {
                let contact = crate::new_chat::Contact::new(
                    format!("{}-{}", account.bridge_id, c.id),
                    c.name.clone(),
                    account_id,
                    account.network,
                )
                .with_dm(c.id.clone());
                // Half the fixture has a picture and half keeps the initials,
                // so both avatar paths are reachable in a mock build
                // (booplet-ta9). `mock_media` answers the picture requests with
                // a generated PNG through the normal `Media` event, so the mock
                // dialog paints a real picture for these and initials for the
                // rest (booplet-80y).
                if i % 2 == 0 {
                    contact.with_avatar(Avatar::plain(format!("mxc://beeper.com/contact-{}", c.id)))
                } else {
                    contact
                }
            })
            .collect();
        known.extend(new_people(account_id, account.network));
        book.contacts = known;
        Some(book)
    }
}

impl Backend for MockBackend {
    fn label(&self) -> &str {
        "mock"
    }

    fn can_send(&self) -> bool {
        true
    }

    fn account_name(&self) -> String {
        "Jon".to_string()
    }

    fn chats(&self) -> Vec<Chat> {
        self.chats.clone()
    }

    fn accounts(&self) -> Vec<Account> {
        self.accounts.clone()
    }

    fn open_chat(&self, chat_id: &str) -> Vec<Msg> {
        self.chat(chat_id).map(messages).unwrap_or_default()
    }

    fn older(&self, chat_id: &str, before_ts: i64, limit: usize) -> Vec<Msg> {
        self.chat(chat_id)
            .map(|c| older(c, before_ts, limit))
            .unwrap_or_default()
    }

    fn can_search_history(&self) -> bool {
        true
    }

    fn history_start(&self, chat_id: &str) -> Option<i64> {
        self.chat(chat_id).map(|_| history_start())
    }

    fn send(&self, _chat_id: &str, _body: &str) -> bool {
        true
    }

    fn forward(&self, _chat_id: &str, _content: &crate::forward::ForwardContent) -> bool {
        true
    }

    fn set_favourite_order(&self, _chat_id: &str, _order: f64) -> bool {
        true
    }

    fn members(&self, chat_id: &str) -> Vec<Member> {
        self.chat(chat_id).map(members_of).unwrap_or_default()
    }

    fn react(&self, _chat_id: &str, _msg_id: &str, _emoji: &str) -> bool {
        true
    }

    fn edit(&self, _chat_id: &str, _msg_id: &str, _outgoing: &Outgoing) -> bool {
        true
    }

    fn redact(&self, _chat_id: &str, _msg_id: &str) -> bool {
        true
    }

    fn take_events(&self) -> Option<Receiver<crate::backend::BackendEvent>> {
        self.media_rx
            .lock()
            .ok()
            .and_then(|mut receiver| receiver.take())
    }

    fn set_waker(&self, waker: WakeFn) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// The mock's media transport: a square avatar request is answered at once
    /// with a generated fixture PNG, delivered as a `Media` event on the next
    /// poll exactly as the live adapter's fetch is (booplet-80y). Everything
    /// else is a no-op: the mock timeline's photos are procedural pixels, not
    /// blobs.
    fn request_media(&self, request: MediaRequest) {
        if !request.spec.avatar || request.spec.mxc.is_empty() {
            return;
        }
        let bytes: Arc<[u8]> = Arc::from(crate::mock_media::avatar_png(&request.spec.mxc));
        if self
            .media_tx
            .send(BackendEvent::Media {
                key: request.key,
                bytes,
            })
            .is_ok()
            && let Ok(waker) = self.waker.lock()
            && let Some(wake) = waker.as_ref()
        {
            wake();
        }
    }

    // -- new chat (booplet-k6o) --------------------------------------------

    fn contacts(&self, account_id: &str) -> crate::new_chat::ContactSource {
        match self.contact_book(account_id) {
            Some(book) => crate::new_chat::ContactSource::Ready(book),
            None => {
                crate::new_chat::ContactSource::Unavailable(format!("no mock account {account_id}"))
            }
        }
    }

    fn resolve_contact(&self, account_id: &str, query: &str) -> crate::new_chat::Lookup {
        let Some(book) = self.contact_book(account_id) else {
            return crate::new_chat::Lookup::Unavailable(format!("no mock account {account_id}"));
        };
        if let Some(found) = crate::new_chat::filter(&book.contacts, query).first() {
            return crate::new_chat::Lookup::Found((*found).clone());
        }
        // A phone number on a network that DMs any number: the fixture must be
        // able to start a chat with someone who is not in the address book.
        if crate::new_chat::looks_like_phone(query) {
            let id = crate::new_chat::digits(query);
            let mut contact = crate::new_chat::Contact::new(
                id.clone(),
                query.trim().to_owned(),
                account_id,
                book.network,
            );
            contact.identifiers = vec![query.trim().to_owned()];
            return crate::new_chat::Lookup::Found(contact);
        }
        crate::new_chat::Lookup::NotFound(format!(
            "No one on {} matches that",
            book.network.label()
        ))
    }

    fn start_chat(
        &self,
        contact: &crate::new_chat::Contact,
    ) -> Option<crate::new_chat::StartOutcome> {
        if let Some(chat_id) = contact.existing_dm() {
            return Some(crate::new_chat::StartOutcome::Opened {
                chat_id: chat_id.to_owned(),
                created: false,
            });
        }
        if !self.can_start {
            return None;
        }
        // A mock DM has no server row; the UI adds the local row from the
        // contact, exactly as a live sync would add the real room later.
        Some(crate::new_chat::StartOutcome::Opened {
            chat_id: format!("dm-{}", crate::new_chat::digits(&contact.id)),
            created: true,
        })
    }

    fn can_start_chat(&self) -> bool {
        self.can_start
    }
}

/// Mock people who are not in the account yet: one per first-class network, so
/// the dialog's "start a new DM" branch is always reachable.
pub fn new_people(account_id: &str, network: Network) -> Vec<crate::new_chat::Contact> {
    let (names, identifiers): (&[&str], &[&str]) = match network {
        Network::WhatsApp => (
            &["Priya Raman", "Tomás Oliveira"],
            &["+1 415 555 0147", "+351 912 345 678"],
        ),
        Network::Sms => (
            &["Alex Chen", "(415) 555-0188"],
            &["+14155550188", "+14155550189"],
        ),
        Network::Signal => (&["Ruth Okafor"], &["+44 7700 900123"]),
        Network::Telegram => (
            &["Nikolai Petrov", "@nikolai"],
            &["@nikolai", "+7 916 555 0101"],
        ),
        Network::Discord => (&["Sam#8812"], &["sam.8812"]),
        Network::IMessage => (&["Grace Lin"], &["grace@example.com"]),
        Network::Other => (&["Jamie Fox"], &["@jamie"]),
    };
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let identifier = identifiers.get(i).copied().unwrap_or_default();
            let contact = crate::new_chat::Contact::new(
                format!("{}-new-{i}", network.id()),
                *name,
                account_id,
                network,
            )
            .with_identifiers(&[identifier]);
            // One fixture contact per network carries a bridge picture and the
            // rest do not: the initials fallback stays exercised.
            if i == 0 {
                contact.with_avatar(Avatar::plain(format!(
                    "mxc://beeper.com/contact-{}-new",
                    network.id()
                )))
            } else {
                contact
            }
        })
        .collect()
}

/// The accounts rail's fixtures, one per first-class network.
pub fn mock_accounts() -> Vec<Account> {
    use crate::model::AccountState;
    [
        (Network::IMessage, "iMessage · Apple ID"),
        (Network::Sms, "SMS · Google Messages"),
        (Network::WhatsApp, "WhatsApp · +1 415 555 0142"),
        (Network::Signal, "Signal · linked device"),
        (Network::Telegram, "Telegram · @jon"),
        (Network::Discord, "Discord · jon#4021"),
    ]
    .into_iter()
    .map(|(network, name)| Account {
        network,
        display_name: name.to_string(),
        state: AccountState::Connected,
        bridge_id: network.id().to_string(),
        login_id: None,
        username: None,
        message: None,
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_deterministic() {
        let a = chats(50);
        let b = chats(50);
        assert_eq!(a, b);
        assert_eq!(a.len(), 50);
        assert!(a.iter().all(|c| c.id.starts_with("chat-")));
    }

    #[test]
    fn curated_chat_has_every_variant() {
        let cs = chats(1000);
        let tl = messages(&cs[0]);
        assert!(
            tl.iter()
                .any(|m| m.media == Media::Image && m.photo == Some(1))
        );
        assert!(tl.iter().any(|m| m.reply.is_some()));
        assert!(tl.iter().any(|m| m.reactions.len() == 3));
        assert!(tl.iter().any(|m| m.media == Media::Voice));
        assert!(tl.iter().any(|m| m.body.chars().count() > 200));
        assert!(tl.windows(2).all(|w| w[0].ts <= w[1].ts));
        assert!(tl.iter().any(|m| m.id == "cur-7"));
    }

    #[test]
    fn older_pages_are_ordered_and_strictly_before_the_cursor() {
        let cs = chats(20);
        let cursor = now_secs() - 2 * DAY;
        let page = older(&cs[1], cursor, 25);
        assert_eq!(page.len(), 25);
        assert!(page.windows(2).all(|w| w[0].ts >= w[1].ts));
        assert!(page.iter().all(|m| m.ts < cursor));
    }

    #[test]
    fn history_is_finite_and_the_same_whatever_the_page_size() {
        let cs = chats(20);
        let chat = &cs[1];
        let start = history_start();
        let all = history(chat);
        assert!(!all.is_empty());
        assert!(all.windows(2).all(|w| w[0].ts <= w[1].ts));
        assert!(all.iter().all(|m| m.ts >= start));
        assert!(
            all.iter().any(|m| m.body == DEEP_BODY),
            "the archive marker is in the fixture history"
        );

        // A page read at two different sizes holds the same messages.
        let cursor = all.iter().map(|m| m.ts).nth(all.len() / 2).unwrap_or(0);
        let small = older(chat, cursor, 10);
        let big = older(chat, cursor, 30);
        assert_eq!(small.len(), 10);
        for (a, b) in small.iter().zip(big.iter()) {
            assert_eq!(a, b, "the cursor and the page size only select");
        }
    }

    #[test]
    fn inbox_rows_are_sorted_pinned_then_recent() {
        let cs = chats(100);
        assert!(
            cs.windows(2)
                .all(|w| inbox_order(&w[0], &w[1]) != std::cmp::Ordering::Greater)
        );
    }

    #[test]
    fn the_mock_is_read_only_as_a_source_and_sendable() {
        let b = MockBackend::new(20);
        assert!(b.can_send());
        assert!(!b.is_live());
        assert_eq!(b.chats().len(), 20);
        assert!(!b.open_chat("missing").iter().any(|m| m.mine));
    }

    #[test]
    fn some_contact_fixtures_carry_a_bridge_avatar_and_some_do_not() {
        let b = MockBackend::new(20);
        let account = b
            .accounts
            .first()
            .map(|a| a.account_id())
            .unwrap_or_default();
        let book = b.contact_book(&account).expect("the first account's book");
        assert!(!book.contacts.is_empty());
        assert!(
            book.contacts.iter().any(|c| c.avatar.is_some()),
            "a fixture contact has a picture, so the avatar path is reachable"
        );
        assert!(
            book.contacts.iter().any(|c| c.avatar.is_none()),
            "and one does not, so the initials fallback stays reachable"
        );
    }
}
