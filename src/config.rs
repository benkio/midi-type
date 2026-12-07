//! Config file parsing and mapping construction.
//!
//! Everything user-supplied (key names, modifiers, note ranges) is validated
//! here, once, so a typo fails at startup instead of when the note is played.

use enigo::Key;
use serde::Deserialize;
use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::Path;

use crate::keys::{modifier_key, resolve_key};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Text(String),
    Key(Key),
    Hotkey(Vec<Key>),
    /// Hold a modifier for as long as the note is down.
    Hold(Key),
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// MIDI input port name (substring match). CLI --port overrides this.
    pub port: Option<String>,
    /// Note-on events with velocity <= this value are ignored (default: 1).
    pub min_velocity: Option<u8>,
    /// Only accept events from this MIDI channel (0-15). Default: any.
    /// Note: per-mapping "channel:note" keys also filter by channel.
    pub channel: Option<u8>,
    /// Debounce same-note events within this window (default: 80).
    pub debounce_ms: Option<u64>,
    /// A held modifier with no activity for this long is released (default: 30000).
    /// Firing any key while it is held restarts the timer.
    pub hold_timeout_ms: Option<u64>,
    /// Notes dropped before anything else, e.g. controller chatter (default: none).
    pub ignored_notes: Option<Vec<u8>>,
    /// Mapping key -> action.
    /// Keys: "note" (any channel) or "channel:note" (specific channel), e.g. "64" or "5:64".
    #[serde(default)]
    pub mappings: HashMap<String, MappingValue>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum MappingValue {
    /// Shorthand: "a" means type text "a".
    Text(String),
    /// Detailed form: { "text": "..." } | { "key": "enter" } | { "hotkey": ["ctrl","c"] }
    Detailed(DetailedMapping),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailedMapping {
    text: Option<String>,
    key: Option<String>,
    hotkey: Option<Vec<String>>,
    /// Hold a modifier while the note is held down: "shift", "ctrl", "alt", "meta"
    hold: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct MappingKey {
    pub channel: Option<u8>, // None = match any channel
    pub note: u8,
}

/// Resolved note -> action lookup tables.
#[derive(Debug, Default)]
pub struct Mappings {
    by_channel: HashMap<(u8, u8), Action>,
    any_channel: HashMap<u8, Action>,
}

impl Mappings {
    /// Exact `(channel, note)` mapping wins over a note-only mapping.
    pub fn get(&self, channel: u8, note: u8) -> Option<&Action> {
        self.by_channel
            .get(&(channel, note))
            .or_else(|| self.any_channel.get(&note))
    }

    pub fn len(&self) -> usize {
        self.by_channel.len() + self.any_channel.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub fn parse_config(content: &str) -> Result<Config, serde_json::Error> {
    serde_json::from_str(content)
}

/// Load the config from `path`, or from the first default location that exists.
pub fn load_config(path: Option<&str>) -> Result<(Config, Option<String>), Box<dyn Error>> {
    let path = match path {
        Some(p) => Some(p),
        None => ["mapping.json", "midi-type.json", "midi-type.config.json"]
            .into_iter()
            .find(|c| Path::new(c).exists()),
    };
    let Some(path) = path else {
        return Ok((Config::default(), None));
    };
    let content =
        fs::read_to_string(path).map_err(|e| format!("failed to read config {path}: {e}"))?;
    let cfg = parse_config(&content).map_err(|e| format!("failed to parse config {path}: {e}"))?;
    validate_config(&cfg)?;
    Ok((cfg, Some(path.to_string())))
}

fn validate_channel(channel: Option<u8>) -> Result<(), Box<dyn Error>> {
    match channel {
        Some(c) if c > 15 => Err(format!("config channel {c} out of range (expected 0-15)").into()),
        _ => Ok(()),
    }
}

/// Check the non-mapping settings.
pub fn validate_config(cfg: &Config) -> Result<(), Box<dyn Error>> {
    validate_channel(cfg.channel)?;
    if let Some(n) = cfg.ignored_notes.iter().flatten().find(|n| **n > 127) {
        return Err(format!("ignored_notes entry {n} out of range (expected 0-127)").into());
    }
    Ok(())
}

/// Read, parse and fully validate a config file, returning its mappings.
/// Used for live reload: any error leaves the caller's current mappings in place.
pub fn load_mappings(path: &str) -> Result<Mappings, Box<dyn Error>> {
    let content =
        fs::read_to_string(path).map_err(|e| format!("failed to read config {path}: {e}"))?;
    let cfg = parse_config(&content).map_err(|e| format!("failed to parse config {path}: {e}"))?;
    validate_config(&cfg)?;
    build_mappings(&cfg)
}

pub fn parse_mapping_key(raw: &str) -> Result<MappingKey, Box<dyn Error>> {
    let s = raw.trim();
    let parse_note = |n: &str| -> Result<u8, Box<dyn Error>> {
        let note: u8 = n.trim().parse().map_err(|_| {
            format!(
                "mapping key {raw:?} is not a valid note or channel:note (e.g. \"64\" or \"5:64\")"
            )
        })?;
        if note > 127 {
            return Err(format!("note out of range in {raw:?} (expected 0-127)").into());
        }
        Ok(note)
    };

    if let Some((ch, note)) = s.split_once(':') {
        let channel: u8 = ch
            .trim()
            .parse()
            .map_err(|_| format!("invalid channel in mapping key {raw:?}"))?;
        if channel > 15 {
            return Err(format!("channel out of range in {raw:?} (expected 0-15)").into());
        }
        return Ok(MappingKey {
            channel: Some(channel),
            note: parse_note(note)?,
        });
    }
    Ok(MappingKey {
        channel: None,
        note: parse_note(s)?,
    })
}

pub fn mapping_to_action(v: &MappingValue) -> Result<Action, Box<dyn Error>> {
    match v {
        MappingValue::Text(s) => Ok(Action::Text(s.clone())),
        MappingValue::Detailed(d) => match (&d.text, &d.key, &d.hotkey, &d.hold) {
            (Some(t), None, None, None) => Ok(Action::Text(t.clone())),
            (None, Some(k), None, None) => resolve_key(k)
                .map(Action::Key)
                .ok_or_else(|| format!("unknown key name {k:?}").into()),
            (None, None, Some(keys), None) => {
                if keys.is_empty() {
                    return Err("hotkey must not be empty".into());
                }
                keys.iter()
                    .map(|k| resolve_key(k).ok_or_else(|| format!("unknown hotkey key {k:?}")))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Action::Hotkey)
                    .map_err(Into::into)
            }
            (None, None, None, Some(h)) => modifier_key(h).map(Action::Hold).ok_or_else(|| {
                format!("unsupported hold modifier {h:?} (supported: shift, ctrl, alt, meta)")
                    .into()
            }),
            _ => Err("mapping must have exactly one of: text, key, hotkey, hold".into()),
        },
    }
}

pub fn build_mappings(cfg: &Config) -> Result<Mappings, Box<dyn Error>> {
    let mut out = Mappings::default();
    for (k, v) in &cfg.mappings {
        let mk = parse_mapping_key(k)?;
        let action =
            mapping_to_action(v).map_err(|e| format!("invalid mapping for key {k:?}: {e}"))?;
        let previous = match mk.channel {
            Some(ch) => out.by_channel.insert((ch, mk.note), action),
            None => out.any_channel.insert(mk.note, action),
        };
        if previous.is_some() {
            return Err(
                format!("duplicate mapping for {k:?} (same channel/note defined twice)").into(),
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(channel: Option<u8>, note: u8) -> MappingKey {
        MappingKey { channel, note }
    }

    fn cfg(json: &str) -> Config {
        parse_config(json).expect("valid json")
    }

    #[test]
    fn parses_plain_and_channel_keys() {
        assert_eq!(parse_mapping_key("64").unwrap(), key(None, 64));
        assert_eq!(parse_mapping_key(" 5:64 ").unwrap(), key(Some(5), 64));
        assert_eq!(parse_mapping_key("0 : 0").unwrap(), key(Some(0), 0));
        assert_eq!(parse_mapping_key("15:127").unwrap(), key(Some(15), 127));
    }

    #[test]
    fn rejects_bad_mapping_keys() {
        for bad in [
            "", "abc", "128", "16:60", "5:128", "5:", ":5", "1:2:3", "-1", "256",
        ] {
            assert!(parse_mapping_key(bad).is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn action_forms() {
        let m = build_mappings(&cfg(r#"{"mappings":{
                "1":"a",
                "2":{"text":"hello"},
                "3":{"key":"Enter"},
                "4":{"hotkey":["ctrl","c"]},
                "5":{"hold":"Shift"}
            }}"#))
        .unwrap();
        assert_eq!(m.get(0, 1), Some(&Action::Text("a".into())));
        assert_eq!(m.get(0, 2), Some(&Action::Text("hello".into())));
        assert_eq!(m.get(0, 3), Some(&Action::Key(Key::Return)));
        assert_eq!(
            m.get(0, 4),
            Some(&Action::Hotkey(vec![Key::Control, Key::Unicode('c')]))
        );
        assert_eq!(m.get(0, 5), Some(&Action::Hold(Key::Shift)));
        assert_eq!(m.len(), 5);
    }

    #[test]
    fn channel_mapping_beats_any_channel() {
        let m = build_mappings(&cfg(r#"{"mappings":{"64":"any","5:64":"five"}}"#)).unwrap();
        assert_eq!(m.get(5, 64), Some(&Action::Text("five".into())));
        assert_eq!(m.get(4, 64), Some(&Action::Text("any".into())));
        assert_eq!(m.get(4, 65), None);
    }

    #[test]
    fn invalid_actions_fail_at_load_time() {
        for bad in [
            r#"{"mappings":{"1":{}}}"#,
            r#"{"mappings":{"1":{"text":"a","key":"b"}}}"#,
            r#"{"mappings":{"1":{"key":"nonsense"}}}"#,
            r#"{"mappings":{"1":{"hotkey":[]}}}"#,
            r#"{"mappings":{"1":{"hotkey":["ctrl","nonsense"]}}}"#,
            r#"{"mappings":{"1":{"hold":"enter"}}}"#,
            r#"{"mappings":{"999":"a"}}"#,
        ] {
            assert!(build_mappings(&cfg(bad)).is_err(), "{bad} should fail");
        }
    }

    #[test]
    fn duplicate_keys_after_normalisation_are_rejected() {
        let err = build_mappings(&cfg(r#"{"mappings":{"64":"a"," 64":"b"}}"#)).unwrap_err();
        assert!(err.to_string().contains("duplicate"));
    }

    #[test]
    fn unknown_top_level_fields_are_rejected() {
        assert!(parse_config(r#"{"debounce":10}"#).is_err());
        assert!(parse_config(r#"{"mappings":{"1":{"txt":"a"}}}"#).is_err());
    }

    #[test]
    fn defaults_and_channel_validation() {
        let c = cfg("{}");
        assert!(c.mappings.is_empty() && c.port.is_none());
        assert!(validate_channel(Some(15)).is_ok());
        assert!(validate_channel(Some(16)).is_err());
    }

    #[test]
    fn validates_ignored_notes_and_new_settings() {
        let c = cfg(r#"{"hold_timeout_ms":5000,"ignored_notes":[0,1]}"#);
        assert_eq!(c.hold_timeout_ms, Some(5000));
        assert!(validate_config(&c).is_ok());
        assert!(validate_config(&cfg(r#"{"ignored_notes":[128]}"#)).is_err());
        assert!(validate_config(&cfg(r#"{"channel":16}"#)).is_err());
    }

    #[test]
    fn load_mappings_reports_errors_without_panicking() {
        let dir = std::env::temp_dir().join(format!("midi-type-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ok = dir.join("ok.json");
        let bad = dir.join("bad.json");
        std::fs::write(&ok, r#"{"mappings":{"1":"a"}}"#).unwrap();
        std::fs::write(&bad, r#"{"mappings":{"1":{"key":"nope"}}}"#).unwrap();
        assert_eq!(load_mappings(ok.to_str().unwrap()).unwrap().len(), 1);
        assert!(load_mappings(bad.to_str().unwrap()).is_err());
        assert!(load_mappings(dir.join("missing.json").to_str().unwrap()).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn shipped_example_configs_are_valid() {
        for file in ["mapping.example.json", "mapping.dvorak.json"] {
            let path = format!("{}/{file}", env!("CARGO_MANIFEST_DIR"));
            let content = std::fs::read_to_string(&path).unwrap();
            let c = parse_config(&content).unwrap_or_else(|e| panic!("{file}: {e}"));
            let m = build_mappings(&c).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert!(!m.is_empty(), "{file} has no mappings");
        }
    }
}
