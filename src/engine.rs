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

#[derive(Clone, Copy, Debug)]
struct Held {
    modifier: Key,
    last_activity: Instant,
}

pub struct Engine {
    mappings: Mappings,
    debounce: Duration,
    hold_timeout: Duration,
    last_hit: HashMap<(u8, u8), Instant>,
    held: HashMap<(u8, u8), Held>,
}

impl Engine {
    pub fn new(mappings: Mappings, debounce: Duration, hold_timeout: Duration) -> Self {
        Self {
            mappings,
            debounce,
            hold_timeout,
            last_hit: HashMap::new(),
            held: HashMap::new(),
        }
    }

    /// Swap in new mappings. Held modifiers are untouched, so a held note's
    /// release still works even if its mapping vanished from the new set.
    pub fn replace_mappings(&mut self, mappings: Mappings) {
        self.mappings = mappings;
    }

    /// Release every held modifier whose timeout has elapsed.
    /// Returns `((channel, note), modifier)` for each one released.
    pub fn expire(&mut self, now: Instant) -> Vec<((u8, u8), Key)> {
        let timeout = self.hold_timeout;
        let mut released: Vec<_> = self
            .held
            .iter()
            .filter(|(_, h)| now.saturating_duration_since(h.last_activity) >= timeout)
            .map(|(k, h)| (*k, h.modifier))
            .collect();
        released.sort_by_key(|(k, _)| *k);
        for (k, _) in &released {
            self.held.remove(k);
        }
        released
    }

    /// Release all held modifiers (e.g. device disconnected).
    pub fn release_all(&mut self) -> Vec<Key> {
        let mut all: Vec<_> = self.held.drain().collect();
        all.sort_by_key(|(k, _)| *k);
        all.into_iter().map(|(_, h)| h.modifier).collect()
    }

    /// Currently held modifiers in a stable order, without duplicates.
    fn active_modifiers(&self) -> Vec<Key> {
        MODIFIER_ORDER
            .into_iter()
            .filter(|k| self.held.values().any(|h| h.modifier == *k))
            .collect()
    }

    pub fn handle(&mut self, ev: NoteEvent, now: Instant) -> Outcome<'_> {
        let key = (ev.channel, ev.note);

        if ev.kind == NoteEventKind::Off {
            return match self.held.remove(&key) {
                Some(h) => Outcome::Released(h.modifier),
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
                self.held.insert(
                    key,
                    Held {
                        modifier: k,
                        last_activity: now,
                    },
                );
                Outcome::Held(k)
            }
            Some(action) => {
                // Firing a key counts as activity for every held modifier.
                for h in self.held.values_mut() {
                    h.last_activity = now;
                }
                Outcome::Fire {
                    action,
                    mods: self.active_modifiers(),
                }
            }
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
        Engine::new(
            m,
            Duration::from_millis(debounce_ms),
            Duration::from_secs(30),
        )
    }

    fn engine_with_timeout(json: &str, timeout_ms: u64) -> Engine {
        let m = build_mappings(&parse_config(json).unwrap()).unwrap();
        Engine::new(m, Duration::ZERO, Duration::from_millis(timeout_ms))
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

    const HOLD_CFG: &str = r#"{"mappings":{"1":{"hold":"shift"},"2":{"hold":"ctrl"},"3":"a"}}"#;

    #[test]
    fn hold_times_out_after_inactivity() {
        let mut e = engine_with_timeout(HOLD_CFG, 1000);
        let t = Instant::now();
        e.handle(on(0, 1), t);
        assert!(e.expire(t + Duration::from_millis(999)).is_empty());
        assert_eq!(
            e.expire(t + Duration::from_millis(1000)),
            vec![((0, 1), Key::Shift)]
        );
        // Once expired the modifier no longer applies, and a late note_off is a no-op.
        assert!(matches!(
            e.handle(on(0, 3), t + Duration::from_millis(1001)),
            Outcome::Fire { mods, .. } if mods.is_empty()
        ));
        assert_eq!(
            e.handle(off(0, 1), t + Duration::from_millis(1002)),
            Outcome::Ignored
        );
    }

    #[test]
    fn firing_a_key_restarts_every_hold_timer() {
        let mut e = engine_with_timeout(HOLD_CFG, 1000);
        let t = Instant::now();
        e.handle(on(0, 1), t);
        e.handle(on(0, 2), t);
        // Activity at 900ms restarts both timers.
        e.handle(on(0, 3), t + Duration::from_millis(900));
        assert!(e.expire(t + Duration::from_millis(1800)).is_empty());
        let released = e.expire(t + Duration::from_millis(1900));
        assert_eq!(released.len(), 2);
    }

    #[test]
    fn unmapped_and_debounced_notes_do_not_restart_timers() {
        let mut e = engine_with_timeout(HOLD_CFG, 1000);
        let t = Instant::now();
        e.handle(on(0, 1), t);
        e.handle(on(0, 99), t + Duration::from_millis(900)); // unmapped
        assert_eq!(e.expire(t + Duration::from_millis(1000)).len(), 1);
    }

    #[test]
    fn expiry_only_releases_expired_holds() {
        let mut e = engine_with_timeout(HOLD_CFG, 1000);
        let t = Instant::now();
        e.handle(on(0, 1), t);
        e.handle(on(0, 2), t + Duration::from_millis(500));
        assert_eq!(
            e.expire(t + Duration::from_millis(1000)),
            vec![((0, 1), Key::Shift)]
        );
        assert!(matches!(
            e.handle(on(0, 3), t + Duration::from_millis(1001)),
            Outcome::Fire { mods, .. } if mods == vec![Key::Control]
        ));
    }

    #[test]
    fn release_all_clears_every_modifier() {
        let mut e = engine(HOLD_CFG, 0);
        let t = Instant::now();
        e.handle(on(0, 1), t);
        e.handle(on(0, 2), t);
        assert_eq!(e.release_all(), vec![Key::Shift, Key::Control]);
        assert!(e.release_all().is_empty());
        assert!(matches!(
            e.handle(on(0, 3), t),
            Outcome::Fire { mods, .. } if mods.is_empty()
        ));
    }

    #[test]
    fn replace_mappings_keeps_held_modifiers() {
        let mut e = engine(HOLD_CFG, 0);
        let t = Instant::now();
        e.handle(on(0, 1), t);
        let new = build_mappings(&parse_config(r#"{"mappings":{"3":"b"}}"#).unwrap()).unwrap();
        e.replace_mappings(new);
        // New mapping applies, old held modifier still applies...
        assert_eq!(
            e.handle(on(0, 3), t),
            Outcome::Fire {
                action: &Action::Text("b".into()),
                mods: vec![Key::Shift]
            }
        );
        // ...and its release still works though note 1 is no longer mapped.
        assert_eq!(e.handle(off(0, 1), t), Outcome::Released(Key::Shift));
        assert_eq!(e.handle(on(0, 1), t), Outcome::Unmapped);
    }
}
