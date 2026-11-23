# Favourite order: `m.favourite` tag `order` (booplet-8af)

How the favourites strip's drag order is stored, and why it is a fractional
`order` on the room's `m.favourite` tag rather than a local list. The pure
arithmetic is `crates/ui-model/src/favourite_order.rs`; the UI state and the one
write are `crates/ui-rune/src/favourites.rs` and
`crates/ui-model/src/live_write.rs::set_favourite_order`.

## The field

Room tags are a room account-data event, `m.tag`, whose `tags` object maps a tag
name to `{"order": <number>}`. The Matrix Client-Server API, *Room Tagging*:

> Ordering information is given under the `order` key as a number between 0 and
> 1. The numbers are compared such that 0 is displayed first. […] If a room has
> a tag without an `order` key then it should appear after the rooms with that
> tag that have an order key.

The tag is `m.favourite`; Beeper's pin is that tag and this client's model has
no separate favourite flag (`docs/research/02-beeper-protocol.md` §3.4). Writing
`order` therefore changes the pin's position on every client that reads the
same account data, including Beeper Desktop and mobile.

## What Beeper's clients write

The reference client (SwiftBeeper, linked from
`docs/research/02-beeper-protocol.md`) writes a pin as:

```go
// Matrix/internal/dispatch/pins.go
lastOrder := 0.0
for _, state := range states {
    if state.IsPinned {
        order := 0.5
        if state.PinOrder != nil {
            order = *state.PinOrder
        }
        lastOrder = max(lastOrder, order)
    }
}
metadata := map[string]float64{"order": (lastOrder + 1) / 2}
```

So a new pin is appended at the midpoint between the current last order and 1,
and each write is one `m.favourite` tag. It reads the same field back and sorts
pins by it (`App/Stores/ChatStore/ChatStore+ChatList.swift`):

```swift
let pins = pinnedChats.sorted {
    let left = $0.pinOrder ?? 1, right = $1.pinOrder ?? 1
    return left == right ? $0.id < $1.id : left < right
}
```

`pinOrder ?? 1` is the spec's "unordered sorts last" rule. That is the shape
this client follows: the tag is the source of truth, an unordered pin compares as
`1.0`, and every write is a fractional midpoint.

## The reorder plan

Given the strip in display order, moving row `from` to `to`:

1. Remove the moved row and reinsert it at `to`.
2. Look at its new neighbours in that array:
   - **Front** (no previous): `next.order / 2`.
   - **End** (no next): `(prev.order + 1) / 2`, Beeper's append rule.
   - **Middle**: `(prev.order + next.order) / 2`.
3. Write **only the moved row** when the result is strictly between the
   neighbours with at least `MIN_GAP = 1e-4` on each side.
4. Otherwise write **every** row, evenly spaced in `(0, 1)`:
   `(index + 1) / (row_count + 1)`. This covers a missing `order` on either
   neighbour, an inverted pair, and a gap that has shrunk below `MIN_GAP`.

`(index + 1) / (n + 1)` rather than `index / (n - 1)` leaves room at both ends
for the next front/end move without an immediate renormalisation, and never
writes `0` or `1` (which are reserved for "first" and "the unordered default").

The plan spans every unarchived pin, not just the nine the strip draws, so a
tenth (hidden) pin cannot inherit a slot after a renormalise. The UI truncates
for display only.

## UI

- **Drag:** a chip's `El::on_drag` owns the gesture. The held chip follows the
  pointer (`El::offset`, raised and scaled), and the chips it passes shift one
  slot with a spring, so the drop target is where the eye expects it. A press
  that never travels 4 pt is still a click and selects the chat; a drag that
  moved swallows the press that follows the release.
- **Keyboard:** Alt+Left/Right and Alt+Up/Down on a focused chip move it one
  slot and keep focus on it. The focused chip's `on_key` claims these before the
  app's Alt+↑/↓ unread walk.
- **Read-only:** `AppState::favourite_reorder_block` refuses a drag and a
  keyboard move with "Read-only account — favourites can't be reordered".
- **Persistence:** a live-write build writes one `m.favourite` tag per changed
  row through `live_write::set_favourite_order`; the next sync brings the order
  back into `RoomRow.pin_order` and `Chat.favourite_order`. The mock applies the
  same plan locally (the session's order is the whole write).
