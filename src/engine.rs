//! Event -> decision state machine (debounce + held modifiers).
//!
//! Pure with respect to I/O and time (the caller supplies `now`), so it can be
//! unit-tested without a MIDI device or a keyboard.

use enigo::Key;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::config::{Action, Mappings};
use crate::midi::{NoteEvent, NoteEventKind};

/// What the caller should do about an event.
#[derive(Debug, PartialEq)]
pub enum Outcome<'a> {
    /// Nothing to do (debounced, or an unmapped note release).
    Ignored,
    /// A held-modifier note was released.
    Released(Key),
    /// A modifier note went down; modifier is now held.
    Held(Key),
    /// Emit `action` with `mods` pressed around it.
    Fire { action: &'a Action, mods: Vec<Key> },
    /// Note-on with no mapping.
    Unmapped,
}

const MODIFIER_ORDER: [Key; 4] = [Key::Shift, Key::Control, Key::Alt, Key::Meta];

pub struct Engine {
    mappings: Mappings,
    debounce: Duration,
    last_hit: HashMap<(u8, u8), Instant>,
    held: HashMap<(u8, u8), Key>,
}

impl Engine {
    pub fn new(mappings: Mappings, debounce: Duration) -> Self {
        Self {
            mappings,
            debounce,
            last_hit: HashMap::new(),
            held: HashMap::new(),
        }
    }

    /// Currently held modifiers in a stable order, without duplicates.
    fn active_modifiers(&self) -> Vec<Key> {
        MODIFIER_ORDER
            .into_iter()
            .filter(|k| self.held.values().any(|v| v == k))
            .collect()
    }

    pub fn handle(&mut self, ev: NoteEvent, now: Instant) -> Outcome<'_> {
        let key = (ev.channel, ev.note);

        if ev.kind == NoteEventKind::Off {
            return match self.held.remove(&key) {
                Some(k) => Outcome::Released(k),
                None => Outcome::Ignored,
            };
        }

        if let Some(prev) = self.last_hit.get(&key) {
            if now.duration_since(*prev) < self.debounce {
                return Outcome::Ignored;
            }
        }
        self.last_hit.insert(key, now);

        match self.mappings.get(ev.channel, ev.note) {
            Some(Action::Hold(k)) => {
                let k = *k;
                self.held.insert(key, k);
                Outcome::Held(k)
            }
            Some(action) => Outcome::Fire {
                action,
                mods: self.active_modifiers(),
            },
            None => Outcome::Unmapped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{build_mappings, parse_config};

    fn engine(json: &str, debounce_ms: u64) -> Engine {
        let m = build_mappings(&parse_config(json).unwrap()).unwrap();
        Engine::new(m, Duration::from_millis(debounce_ms))
    }

    fn on(channel: u8, note: u8) -> NoteEvent {
        NoteEvent {
            kind: NoteEventKind::On,
            channel,
            note,
            vel: 100,
        }
    }

    fn off(channel: u8, note: u8) -> NoteEvent {
        NoteEvent {
            kind: NoteEventKind::Off,
            channel,
            note,
            vel: 0,
        }
    }

    const CFG: &str = r#"{"mappings":{
        "0:40":{"hold":"shift"},
        "2:50":{"hold":"ctrl"},
        "4:60":"a"
    }}"#;

    #[test]
    fn plain_note_fires_without_modifiers() {
        let mut e = engine(CFG, 0);
        assert_eq!(
            e.handle(on(4, 60), Instant::now()),
            Outcome::Fire {
                action: &Action::Text("a".into()),
                mods: vec![]
            }
        );
    }

    #[test]
    fn unmapped_note_on_reported_and_off_ignored() {
        let mut e = engine(CFG, 0);
        let t = Instant::now();
        assert_eq!(e.handle(on(1, 99), t), Outcome::Unmapped);
        assert_eq!(e.handle(off(1, 99), t), Outcome::Ignored);
    }

    #[test]
    fn hold_applies_until_note_off() {
        let mut e = engine(CFG, 0);
        let t = Instant::now();
        assert_eq!(e.handle(on(0, 40), t), Outcome::Held(Key::Shift));
        assert_eq!(
            e.handle(on(4, 60), t),
            Outcome::Fire {
                action: &Action::Text("a".into()),
                mods: vec![Key::Shift]
            }
        );
        assert_eq!(e.handle(off(0, 40), t), Outcome::Released(Key::Shift));
        assert!(matches!(
            e.handle(on(4, 60), t),
            Outcome::Fire { mods, .. } if mods.is_empty()
        ));
    }

    #[test]
    fn multiple_holds_are_ordered_deterministically() {
        let mut e = engine(CFG, 0);
        let t = Instant::now();
        e.handle(on(2, 50), t); // ctrl first
        e.handle(on(0, 40), t); // then shift
        assert!(matches!(
            e.handle(on(4, 60), t),
            Outcome::Fire { mods, .. } if mods == vec![Key::Shift, Key::Control]
        ));
    }

    #[test]
    fn same_modifier_from_two_notes_stays_until_both_released() {
        let mut e = engine(
            r#"{"mappings":{"1":{"hold":"shift"},"2":{"hold":"shift"},"3":"a"}}"#,
            0,
        );
        let t = Instant::now();
        e.handle(on(0, 1), t);
        e.handle(on(0, 2), t);
        e.handle(off(0, 1), t);
        assert!(matches!(
            e.handle(on(0, 3), t),
            Outcome::Fire { mods, .. } if mods == vec![Key::Shift]
        ));
    }

    #[test]
    fn debounce_is_per_channel_note_and_expires() {
        let mut e = engine(r#"{"mappings":{"60":"a"}}"#, 80);
        let t = Instant::now();
        assert!(matches!(e.handle(on(0, 60), t), Outcome::Fire { .. }));
        assert_eq!(
            e.handle(on(0, 60), t + Duration::from_millis(79)),
            Outcome::Ignored
        );
        // Different channel, same note: independent.
        assert!(matches!(
            e.handle(on(1, 60), t + Duration::from_millis(10)),
            Outcome::Fire { .. }
        ));
        assert!(matches!(
            e.handle(on(0, 60), t + Duration::from_millis(80)),
            Outcome::Fire { .. }
        ));
    }

    #[test]
    fn debounce_does_not_block_release() {
        let mut e = engine(r#"{"mappings":{"1":{"hold":"alt"}}}"#, 1000);
        let t = Instant::now();
        e.handle(on(0, 1), t);
        assert_eq!(e.handle(off(0, 1), t), Outcome::Released(Key::Alt));
    }
}
