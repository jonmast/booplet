# Probe: Settings/Accounts screen + add-network wizard (MockProvisioner)

- **probe-id:** `accounts-wizard`
- **Binary tested:** `/tmp/blqa/bin/current` = `beeper-lite-46c3a57-dirty` (fix batch 1, incl. accounts
  polish). An earlier partial pass ran against `beeper-lite-ac4db01-dirty`/`f6243b6-dirty` before the
  coordinator replaced the snapshot; all findings below were (re)confirmed on `46c3a57` unless noted.
- **Sessions:** `aw-l1 … aw-l9`, `aw-d1` (all stopped), plus two pre-interruption sessions
  (`accounts-wizard-1/-2`, stopped). Themes: light (`aw-l*`) and dark (`aw-d1`).
- **Screenshots:** `docs/qa/probes/accounts-wizard/` (01–82).

---

## Issues

### P1-1. Escape is the only way to close Settings, and it usually does nothing

**Repro (fresh session, 5 identical cycles, `aw-l9`):**

1. `Ctrl+,` → Settings opens, click inside the body (`640,450`), confirm sway focus `Settings focused=true`.
2. `Escape` (`-s 400`), wait 2 s.
3. Result: cycles 1–4 → window still open; cycle 5 → closed. Repeated 6× in a row in `aw-l7`: **0/6 closed**.
   In `aw-l2` the *first* cycle after startup closed it, then never again. Overall ≈ 1/15 closes.

**Expected:** ux-spec §6 — "Settings opens in a popout window (own title, **ESC closes**)". It is also
the *only* close affordance (no title-bar close button; `Ctrl+,` only re-presents, doesn't toggle —
verified twice in `aw-l7`).

**Actual:** with `Settings focused=true` in sway, Escape is ignored most of the time; the window can
only be dismissed by clicking the profile card first (worked in `aw-l2`/`aw-l4`/`aw-l5` but not
reliably — `aw-l9` cycles also clicked the body) or by killing the window.

**Worse:** while the wizard is open, the *first* Escape closes the Settings window behind it and
leaves the wizard orphaned over the inbox with focus on the main window — afterwards **no** Escape
closes anything (wizard has no Escape handler either, see P2-2)
(`77-escape-closed-settings-wizard-orphaned.png`, `aw-l1`/`aw-l2` traces).

**Suspected location:** `crates/app/src/ui/accounts.rs:72-84` — the key controller is on the window
(bubble phase); if GTK focus sits on a child that swallows keys, or the transient parent keeps
delivering to the main window, the handler never fires. `crates/app/src/ui/mod.rs:877` (main-window
Escape) only handles quick-switcher/info-split/compact and returns `Proceed` otherwise, so nothing
closes the popout from there.

---

### P2-1. Account-action feedback (toasts) is invisible while Settings is open

**Repro:** Settings → scroll to bottom → click **Restart** on "Work Slack" (`64-restart-toast.png`,
`75/76-toast-settings-open.png`): **no feedback anywhere** — the toast is rendered on the *main*
window overlay (`state.flash_toast`, `crates/app/src/ui/mod.rs:601-614`, margin-bottom 96 → screen
y≈592, x≈640), which sits **behind** the Settings popout (280,70→1000,730).

**Expected:** confirmation visible in the window where the click happened.
**Actual:** nothing until Settings is closed, then the toast appears over the chat
(`65-toast-occluded.png` — captured with Settings already gone: "Bridge restart requested (mock)").
Same for the per-row gear (`"Notifications and per-account settings arrive with the live inbox"`)
and "Open native app" — both look like dead buttons when the popout is open.

**Location:** `accounts.rs:298-329` (`flash_toast` from popout) vs `mod.rs:601` (overlay on main window).

---

### P2-2. The wizard never closes with Escape (only ✕)

**Repro:** open `+ Add account` → wizard focused → `Escape` ×2 → still open
(`aw-l1` steps C/D, `aw-l2`, `aw-l5`, `aw-l9` all show `Add account focused=true` surviving Escape).
Note ux-spec/UI-QA claim "Esc closes the popout **and wizard**"; the Settings popout has an explicit
Escape controller (`accounts.rs:72-84`) but **`wizard.rs` has no key controller at all**
(grep: no `EventControllerKey`/`Key::` in `crates/app/src/ui/wizard.rs`).

**Workaround that works:** ✕ button, `Cancel` in steps, `Done` on complete.
**Combined with P1-1:** pressing Esc from the wizard closes Settings behind it and orphans the wizard.

**Location:** `crates/app/src/ui/wizard.rs` (no key handling; add an `EventControllerKey` like
`accounts.rs:72-84`).

---

### P2-3. Validation errors leak raw internal error text and go stale

**Repro:** `+ Add account` → iMessage → **Continue** with empty fields
(`60-empty-error.png`, `67-error-raw-protocol-text.png`):

> `provisioning protocol error: field Apple ID is required`

Slack cookies with empty `d` (`69-cookie-error-raw.png`):

> `provisioning protocol error: cookie d is required`

**Expected:** a friendly inline message ("Enter your Apple ID"), ideally attached to the field.
**Actual:** backend/protocol wording shown verbatim, plus the message stays on screen after the user
fixes the fields — it is only cleared by the next submit (`68-error-stale-after-typing.png`: both
fields filled, error still displayed).

Related (same area, counts toward this issue):
- Validation only happens **after** clicking Continue (already known: **P2-8**, note: still true);
  `Continue` stays enabled-looking with empty fields.
- No format validation at all: `not-an-email` + `pw` on Apple ID is accepted and advances to the
  2FA step (`78-imessage-invalid-advanced.png`); mock backend only checks non-emptiness
  (`crates/core/src/provision.rs:1045-1052`) and the UI adds none (`wizard.rs:551+` has no filters
  despite `field_type` email/2fa/phone being available in `core/src/provision.rs:96-126`).

**Location:** `crates/app/src/ui/wizard.rs` `inline_error` / `render_user_input`; `crates/core/src/provision.rs:1032-1094`.

---

### P2-4. Back does nothing on multi-flow networks' flow chooser (WhatsApp)

**Repro:** `+ Add account` → WhatsApp → flow chooser ("Scan QR code" / "Use phone number") → click
the ‹ back button (`367,85`) → **screen unchanged**, twice in a row
(`72-back-noop-flows-chooser-dark.png`, `79-dark-wa-flows-after-back.png`).

**Expected:** back to the network list.
**Actual:** `go_back` (`wizard.rs:407-435`) finds empty history + `flows.len() > 1` and calls
`start_for_network` again → re-renders the same chooser. For single-flow networks Back *does* work
(Signal QR → network list, `70-back-single-flow-networks.png`), so the dead state is only reachable
on WhatsApp.

**Location:** `crates/app/src/ui/wizard.rs:423-434` — the `has_flows` branch should call
`show_networks()` when the chooser itself is the current screen.

---

### P2-5. First character of each `type` burst is dropped — app-vs-harness unresolved (suspected app: no)

**Repro:** focus a field, wait 1–2 s, `type "123456"` → field shows `23456`
(`82-first-char-dropped-harness.png`); a second burst `type "789"` → `2345689` (its `7` also dropped);
`type "ABC"` in the **main composer** → draft reads `BC`
(`73-control-composer-first-char.png`, visible as `Draft: BC` in `76-toast-settings-open.png`).

**Actual:** the first key of *every* `type` invocation is lost, in the wizard **and** in the composer,
so it is neither wizard-specific nor field-specific. `scripts/qa/README.md` documents that `wtype`
"can drop very fast modifier chords"; a lone leading unmodified character still dropped in every
burst across ~10 attempts with 1 s settle, so the harness remains the prime suspect — but it was not
possible to separate app vs `wtype` inside this probe.

**Severity P2 only if confirmed app-side.** Next step: run `wtype -- Zebra` against a plain GTK
entry outside the app; if it drops there too → harness (move to limits), else inspect entry
`grab_focus`/IM-context re-creation (`wizard.rs:617-620`, composer focus path).

---

### P3-0. Chip labels drift from the ux-spec state vocabulary (and dark contrast now looks fixed)

Re-checked `50-dark-settings.png`, `62/63-chips-bottom.png` — chips are legible in both themes on
`46c3a57`; the dark-chip contrast problem noted in known **P2-3** appears improved, no new contrast
issue found.

ux-spec §6.1 lists `connection_required / reconnect_required / attention_required / disconnected /
disabled`, while the app shows `Reconnect required / Needs attention / Temporary disconnect /
Logged out / Bridge unreachable / Not set up` (`model.rs:198-210`). All 10 enum states rendered at
least once across sessions (`40`, `50`, `62`, `63`), tooltips carry the raw bridge state
(`accounts.rs:277-281`), so this is documentation-alignment only → P3.

---

### P3-1. Settings window still has no close button; only Esc (which is broken, P1-1)

Known (**P2-3**), reconfirmed: `adw::HeaderBar` with `set_show_end_title_buttons(false)`
(`accounts.rs:45-49`) and Hyprland/sway gives no decorations → pointer-only users cannot close it at
all. New information: on this binary Esc mostly doesn't work either (P1-1), so the popout can become
effectively un-closeable.

### P3-2. Complete screen leaks the internal string `mock-remote`

Known (**P2-8**), reconfirmed: `mock-remote` visible under the success copy
(`aw-2fa-abc-cont.png`, `aw-invalid-adv.png`). The list *does* update (count 10 → 13 after three
completed flows), that part works.

### P3-3. Row gear / "Open native app" / "Restart" are toast-only stubs

Known-ish (stub text is honest), reconfirmed with screenshots: gear → `"Notifications and
per-account settings arrive with the live inbox"` (`accounts.rs:319-330`); per-account
notification/sound/preview toggles and the trash/delete control required by ux-spec §6.1 are **absent**
(`account_row` has only an action button + gear, `accounts.rs:288-331`). Spec's "trash icon → delete
account" is missing entirely — no delete affordance anywhere on the screen.

### P3-4. Grouping is per-network, not the spec's "On-Device vs Cloud"

ux-spec §6.1 asks for two categories (On-Device / Cloud); the screen groups by network label
("iMessage", "Google Messages / SMS", "WhatsApp · 2 accounts", …) (`accounts.rs:165-230`). Also no
left-nav sections (known **P2-3**).

### P3-5. WhatsApp QR step auto-advances after ~4 s without any scan

Mock `poll` advances after 2 polls × 2 s (`provision.rs` mock `poll`: "Two polls … simulate the scan"),
so the QR screen self-completes (`80-dark-qr-auto-advanced.png` shows it jumping to 2FA after 5 s).
Fine for a mock, but it means the real "waiting for scan" state and the Cancel-during-QR path can't be
observed for long; Cancel was verified only on the QR screen within the first seconds.

---

## Works well

- **All 10 bridge states render with a chip, colour dot and tooltip** in both themes
  (`40`, `50`, `62`, `63`): Connected, Connecting…, Backfilling…, Temporary disconnect, Reconnect
  required, Logged out, Needs attention, Bridge unreachable (+ Starting…/Not set up by enum).
- **Per-state CTA buttons are correct**: accent `Reconnect` on Reconnect required/Logged out,
  `Restart` on Needs attention, `Open native app` on Bridge unreachable (`62`, `63`).
- **Reconnect → wizard handoff works**: clicking `Reconnect` opens the wizard already bound to that
  network/login (`54-reconnect.png`).
- **Every wizard flow completed end-to-end on this binary**: WhatsApp QR → 2FA → complete, WhatsApp
  pairing (phone → code display), Signal QR → complete, Google Messages QR, iMessage Apple ID → 2FA →
  complete, Slack workspace → cookies → complete (`46`–`48`, `60`, `70`, `80`). Complete screen,
  expiry countdown ("This login expires in 29:5x"), and `Done` returning to Settings all behave.
- **Back works** on single-flow networks (QR step → network list, `70`) and between iMessage steps
  (2FA → Apple ID, values preserved).
- **Cancel closes the session and the window** at each step (QR, user-input, cookies) without
  leaving zombie sessions; no GTK criticals from cancel/close paths.
- **Dark theme parity**: settings popout and every wizard screen render correctly dark
  (`50`–`54`, `72`, `79`, `80`).
- **Tab order** in forms: first field auto-focused (`wizard.rs:617-620`), Tab moves through entries →
  Continue; focus rings visible (system-blue, known **P2-9**).
- **Account list updates live** after completed flows (count 10 → 13), and group counts
  ("WhatsApp · 2 accounts") recompute.

## Could not test

- **True QR scanning / long-wait states** — mock auto-advances after ~4 s (P3-5); expiry timeout
  (30 min) not exercised.
- **Error/timeout states of the wizard** (`show_error` paths for bridge errors) — MockProvisioner has
  no scripted failing step; only client-side empty-field errors could be triggered.
- **Real keyboard focus ring identity in a real compositor** (Hyprland) — headless sway only.
- **Whether the dropped-first-character is app or `wtype`** (P2-5) — needs a non-app control.
- **Delete-account / per-account notification toggles** — not implemented (P3-3), nothing to drive.
- **"Add an account" entry points other than Settings/+**: spec mentions bottom-left `+` and
  list-bottom link; the list-bottom area shows only the mock-provisioning footnote
  (`63-chips-bottom2.png`) — the `+` is top-right only; rail `+` is new-chat, not add-account
  (not re-verified against spec intent).
- **Account avatar/`@`-email issues from P2-3** — cosmetic, present (`on@icloud.com` in
  `61-error-stale.png` shows the `@`-prefix/typo class still), not re-litigated.
