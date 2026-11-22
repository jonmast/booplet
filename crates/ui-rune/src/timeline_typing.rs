//! The typing indicator's state and label: receiving, plus the write build's
//! outgoing notice.
//!
//! The live adapter maps Matrix's ephemeral `m.typing` lists to [`Typing::show`]
//! and the mock seeds one unread chat on open, the way the GTK pane did. Sending
//! lives in `ui-model::live_write::set_typing`, reached through `write_live`; a
//! default or read-only live build sends nothing, and `scripts/check-readonly.sh`
//! enforces that.
//!
//! Typing is transient: a list expires on the frame clock ([`Typing::poll`]) so
//! a dropped "stopped typing" event cannot leave the row up forever. The row
//! itself is drawn in `view::timeline`; here the state and the phrasing are pure
//! functions.

/// How long a received typing list stays on screen without an update. Matrix
/// clients send a refresh roughly every 10 s and a final empty list; 45 s is the
/// safety net for a lost stop, not the normal path.
pub const TTL_SECS: f64 = 45.0;

#[derive(Clone, Debug, Default)]
pub struct Typing {
    names: Vec<String>,
    /// Frame-clock second the current list expires at; 0 when nothing is shown.
    until: f64,
}

impl Typing {
    /// A received typing list. Empty names clear the row.
    pub fn show(&mut self, names: Vec<String>, now: f64) -> bool {
        let mut names: Vec<String> = names
            .into_iter()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect();
        names.dedup();
        let showing = !names.is_empty();
        let changed = names != self.names || (showing && self.until <= now);
        self.names = names;
        self.until = if showing { now + TTL_SECS } else { 0.0 };
        changed
    }

    /// A list with an explicit expiry. Scenes and tests use it so a trace can
    /// show the row appearing and then resting after it hides, without waiting
    /// 45 s of frame time.
    pub fn show_until(&mut self, names: Vec<String>, until: f64) {
        self.names = names;
        self.until = if self.names.is_empty() { 0.0 } else { until };
    }

    pub fn clear(&mut self) -> bool {
        let changed = !self.names.is_empty();
        self.names.clear();
        self.until = 0.0;
        changed
    }

    /// Expire a stale list. Returns whether the row changed.
    pub fn poll(&mut self, now: f64) -> bool {
        if !self.names.is_empty() && now > self.until {
            return self.clear();
        }
        false
    }

    /// When the current list expires, for `Tx::wake_at`; `None` at rest.
    pub fn wake_at(&self) -> Option<f64> {
        (!self.names.is_empty()).then_some(self.until)
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// "Maya is typing", "Maya and Tom are typing", "Maya, Tom and Priya are
    /// typing" — using first names, as the GTK row did. More than three names
    /// collapses to "Several people are typing".
    pub fn label(&self) -> String {
        let names: Vec<String> = self
            .names
            .iter()
            .map(|n| crate::timeline_menu::short_name(n))
            .collect();
        match names.as_slice() {
            [] => String::new(),
            [one] => format!("{one} is typing"),
            [a, b] => format!("{a} and {b} are typing"),
            [a, b, c] => format!("{a}, {b} and {c} are typing"),
            _ => "Several people are typing".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_read_like_a_person_not_a_list() {
        let mut typing = Typing::default();
        typing.show(vec!["Maya Chen".into()], 0.0);
        assert_eq!(typing.label(), "Maya is typing");
        typing.show(vec!["Maya Chen".into(), "Tom Okafor".into()], 0.0);
        assert_eq!(typing.label(), "Maya and Tom are typing");
        typing.show(
            vec![
                "Maya Chen".into(),
                "Tom Okafor".into(),
                "Priya Raman".into(),
            ],
            0.0,
        );
        assert_eq!(typing.label(), "Maya, Tom and Priya are typing");
        typing.show(
            vec![
                "Maya Chen".into(),
                "Tom Okafor".into(),
                "Priya Raman".into(),
                "Sam".into(),
            ],
            0.0,
        );
        assert_eq!(typing.label(), "Several people are typing");
    }

    #[test]
    fn a_stale_list_expires_and_asks_for_no_more_frames() {
        let mut typing = Typing::default();
        assert!(typing.show(vec!["Maya".into()], 0.0));
        assert_eq!(typing.wake_at(), Some(TTL_SECS));
        assert!(!typing.poll(TTL_SECS - 1.0));
        assert!(typing.poll(TTL_SECS + 0.1));
        assert!(typing.is_empty());
        assert_eq!(typing.wake_at(), None);
        assert_eq!(typing.label(), "");
    }

    #[test]
    fn an_empty_list_hides_the_row_at_once() {
        let mut typing = Typing::default();
        typing.show(vec!["Maya".into()], 0.0);
        assert!(typing.show(Vec::new(), 1.0));
        assert!(typing.is_empty());
        assert_eq!(typing.wake_at(), None);
    }
}
