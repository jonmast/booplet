# Network logos

The marks in this directory are the official brand logos for the networks
Booplet shows a badge for. They come from **Simple Icons**, the community
icon set of single-path brand marks.

- Project: <https://simple-icons.org> · <https://github.com/simple-icons/simple-icons>
- Source revision: `72da329d40ad13e1c8f3a5ce83195e1f18c0d46e`
  (release **16.38.0**, 2026-11-15), pinned so a later Simple Icons removal or
  redraw cannot silently change a badge.
- Licence: **CC0 1.0 Universal** (public domain dedication), the licence
  Simple Icons applies to its icons (`LICENSE.md` in the repository). The
  brand names and logos remain trademarks of their owners; see “Trademarks”
  below.

## What is here

Each `<slug>.path` file holds one `<path …/>` element taken from the upstream
`icons/<slug>.svg`. The upstream `<svg>` wrapper, `role`, `viewBox` and
`<title>` are dropped because Rune's icon runtime
(`rune::Icon { name, view, body }`) takes the body and the 24 × 24 viewBox
separately, and it only paints inside `<svg>` groups (a `<title>` would swallow
the path). Rune draws the body as a one-colour mask through its glyph atlas, so
the same file is crisp at 1×, 1.5× and 2×: no raster assets, no runtime SVG
decoding and no new dependency.

Three bodies are the upstream path verbatim (`whatsapp`, `discord`). Four are
the mark's **inner glyph**, with the mark's own square/circle "app tile" subpath
removed (because this badge already draws that tile in the brand colour), or —
Signal — only the bubble, without the dashed ring that is invisible and turns
the mark into a solid disc below about 30 px:

| file | body | why |
| --- | --- | --- |
| `imessage.path` | the speech bubble and its tail only | upstream draws a rounded square with the bubble as a *hole*; drawn white it is a white square, the inverse of Apple's green icon. The badge's green tile plus the white bubble is the icon. |
| `googlemessages.path` | the bubble with its three text lines, `fill-rule="evenodd"` so the lines are holes | upstream draws the circular tile with the bubble as a hole. On the badge's blue tile the bubble is white and the lines blue. |
| `telegram.path` | the paper plane only | upstream draws the circular tile with the plane as a hole; the badge's blue tile plus the white plane is the Telegram icon. |
| `signal.path` | the speech bubble and its tail only | the dashed ring around the bubble is thinner than a pixel at badge size and merges the mark into a solid white disc; Signal's own small-size logo is the bubble alone. At the wizard's 28 pt row the ring is dropped too, for one consistent mark. |

`whatsapp` and `discord` are complete marks (bubble + handset; mascot) and need
no composition.

| file | network | Simple Icons slug | brand hex | upstream SVG SHA-256 |
| --- | --- | --- | --- | --- |
| `whatsapp.path` | WhatsApp | `whatsapp` | `#25D366` | `8fb209a53a61618c3483594b3e070481a35575d6aaecbe00a6fe386670c8fb1c` |
| `signal.path` | Signal | `signal` | `#3B45FD` | `391f46b8feaef281a44dfdf40035d9a4546ded17d2c3eb88d6614762779f1930` |
| `telegram.path` | Telegram | `telegram` | `#26A5E4` | `147fd8f8923e7e5f463fe98c0eb9913bead6b2ae59935728cda141002ec8a7c9` |
| `imessage.path` | iMessage | `imessage` | `#34DA50` | `6f0701596b1b44ea9b863828b5a9363b77c30408bbb4655045378c33440de144` |
| `googlemessages.path` | SMS (Google Messages bridge) | `googlemessages` | `#1A73E8` | `6491fd8977ad26f1a9fc906741bfa2e83241cfb4165b549e5a2f8d74d5196f41` |
| `discord.path` | Discord | `discord` | `#5865F2` | `1d364b72c9eaf1fe37d17ca88cd8fb541308dc0f3b09e2ab3b824f380b3493d5` |

The brand hex values are Simple Icons' published `hex` for each slug
(`data/simple-icons.json`, same revision). They are used as the badge tile
fill; the glyph is white.

`Network::Other` (Slack, Instagram, LinkedIn, Beeper itself, …) has **no**
mark here and keeps the generated badge in
`crates/ui-rune/src/view/widgets.rs`. Simple Icons has no Beeper mark, and
several of the networks a Beeper account can add (`slack`, `linkedin`) are not
in the set at this revision (brand-request removals); adding one is a matter
of dropping a `<slug>.path` file here and extending
`crates/ui-rune/src/network_marks.rs`.

To refresh a mark: download
`https://raw.githubusercontent.com/simple-icons/simple-icons/<commit>/icons/<slug>.svg`,
extract its `<path …/>` element (for the four derived marks above, keep the
subpaths in the table's "why" column), add the upstream file's SHA-256 to this
table, and bump the revision above.

## Trademarks

Every mark is the trademark of its owner and is used here only to identify the
network a conversation comes from (nominative use), the same way Beeper and
every multi-network messaging client labels its sources. No affiliation or
endorsement is implied. Some owners publish brand guidelines (WhatsApp and
Signal in the table above) that restrict altered marks, colour changes and
merchandise; the badges keep the official silhouette and brand colour. If
Booplet is ever distributed commercially, review those guidelines (and the
missing Slack/LinkedIn marks) before shipping.
