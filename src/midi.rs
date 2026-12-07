//! Raw MIDI message decoding and filtering (pure, testable).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteEventKind {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteEvent {
    pub kind: NoteEventKind,
    pub channel: u8,
    pub note: u8,
    pub vel: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Note-on events with `vel <= min_velocity` are dropped.
    pub min_velocity: u8,
    pub channel: Option<u8>,
    /// Notes dropped before anything else (controller-specific chatter).
    pub ignored_notes: Vec<u8>,
}

/// Decode a raw MIDI message into a note event, applying `filter`.
///
/// `note_on` with velocity 0 is treated as `note_off` (common running-status
/// convention). Notes listed in `filter.ignored_notes` are dropped.
pub fn parse_message(msg: &[u8], filter: &Filter) -> Option<NoteEvent> {
    let [status_byte, note, vel, ..] = *msg else {
        return None;
    };
    let status = status_byte & 0xF0;
    let channel = status_byte & 0x0F;

    if filter.ignored_notes.contains(&note) || filter.channel.is_some_and(|c| c != channel) {
        return None;
    }

    let kind = match status {
        0x90 if vel > 0 => NoteEventKind::On,
        0x80 | 0x90 => NoteEventKind::Off,
        _ => return None,
    };

    if kind == NoteEventKind::On && vel <= filter.min_velocity {
        return None;
    }
    Some(NoteEvent {
        kind,
        channel,
        note,
        vel,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn any() -> Filter {
        Filter {
            min_velocity: 1,
            ..Filter::default()
        }
    }

    fn ev(kind: NoteEventKind, channel: u8, note: u8, vel: u8) -> Option<NoteEvent> {
        Some(NoteEvent {
            kind,
            channel,
            note,
            vel,
        })
    }

    #[test]
    fn decodes_note_on_and_off() {
        assert_eq!(
            parse_message(&[0x95, 64, 100], &any()),
            ev(NoteEventKind::On, 5, 64, 100)
        );
        assert_eq!(
            parse_message(&[0x83, 55, 40], &any()),
            ev(NoteEventKind::Off, 3, 55, 40)
        );
    }

    #[test]
    fn note_on_with_zero_velocity_is_off() {
        assert_eq!(
            parse_message(&[0x90, 60, 0], &any()),
            ev(NoteEventKind::Off, 0, 60, 0)
        );
    }

    #[test]
    fn drops_short_and_unrelated_messages() {
        assert_eq!(parse_message(&[], &any()), None);
        assert_eq!(parse_message(&[0x90, 60], &any()), None);
        assert_eq!(parse_message(&[0xB0, 60, 100], &any()), None); // CC
        assert_eq!(parse_message(&[0xE0, 60, 100], &any()), None); // pitch bend
    }

    #[test]
    fn ignored_notes_are_configurable() {
        // Nothing is ignored by default, note 0 included.
        assert!(parse_message(&[0x90, 0, 100], &any()).is_some());
        let f = Filter {
            min_velocity: 1,
            ignored_notes: vec![0, 61],
            ..Filter::default()
        };
        assert_eq!(parse_message(&[0x90, 0, 100], &f), None);
        assert_eq!(parse_message(&[0x80, 61, 0], &f), None);
        assert!(parse_message(&[0x90, 62, 100], &f).is_some());
    }

    #[test]
    fn min_velocity_only_affects_note_on() {
        let f = Filter {
            min_velocity: 20,
            ..Filter::default()
        };
        assert_eq!(parse_message(&[0x90, 60, 20], &f), None);
        assert!(parse_message(&[0x90, 60, 21], &f).is_some());
        // Releases must always pass or held modifiers could get stuck.
        assert!(parse_message(&[0x80, 60, 5], &f).is_some());
    }

    #[test]
    fn channel_filter() {
        let f = Filter {
            min_velocity: 1,
            channel: Some(3),
            ..Filter::default()
        };
        assert!(parse_message(&[0x93, 60, 100], &f).is_some());
        assert_eq!(parse_message(&[0x94, 60, 100], &f), None);
        assert_eq!(parse_message(&[0x84, 60, 0], &f), None);
    }

    #[test]
    fn tolerates_trailing_bytes() {
        assert!(parse_message(&[0x90, 60, 100, 0], &any()).is_some());
    }
}
