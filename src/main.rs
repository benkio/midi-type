use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use midir::{Ignore, MidiInput};
use serde::Deserialize;
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
enum Action {
    Text(String),
    Key(String),
    Hotkey(Vec<String>),
    Hold(String), // modifier hold: "shift", "ctrl", "alt", "meta"
}

#[derive(Clone, Copy, Debug)]
struct NoteEvent {
    kind: NoteEventKind,
    channel: u8,
    note: u8,
    vel: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoteEventKind {
    On,
    Off,
}

#[derive(Debug, Deserialize, Default)]
struct Config {
    /// MIDI input port name (substring match). CLI --port overrides this.
    port: Option<String>,
    /// Minimum velocity to accept (default: 1).
    min_velocity: Option<u8>,
    /// Only accept events from this MIDI channel (0-15). Default: any.
    /// Note: per-mapping "channel:note" keys also filter by channel.
    channel: Option<u8>,
    /// Debounce same-note events within this window (default: 80).
    debounce_ms: Option<u64>,
    /// Mapping key -> action.
    /// Keys: "note" (any channel) or "channel:note" (specific channel), e.g. "64" or "5:64".
    #[serde(default)]
    mappings: HashMap<String, MappingValue>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum MappingValue {
    /// Shorthand: "a" means type text "a".
    Text(String),
    /// Detailed form: { "text": "..." } | { "key": "enter" } | { "hotkey": ["ctrl","c"] }
    Detailed(DetailedMapping),
}

#[derive(Debug, Deserialize)]
struct DetailedMapping {
    text: Option<String>,
    key: Option<String>,
    hotkey: Option<Vec<String>>,
    /// Hold a modifier while the note is held down: "shift", "ctrl", "alt", "meta"
    hold: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct MappingKey {
    channel: Option<u8>, // None = match any channel
    note: u8,
}

fn usage() {
    eprintln!("midi-type - MIDI to keyboard bridge");
    eprintln!();
    eprintln!("Usage:");
    eprintln!("  midi-type [--config <file>] [--port <name-substring>] [--learn] [--list]");
    eprintln!();
    eprintln!("Options:");
    eprintln!("  --config <file>   JSON config file (mappings, port, filters)");
    eprintln!("  --port <name>    MIDI input port name substring (overrides config)");
    eprintln!("  --learn           Print incoming note events (no typing)");
    eprintln!("  --list            List MIDI input ports and exit");
    eprintln!("  --help            Show this help");
}

fn parse_args() -> Result<(bool, bool, Option<String>, Option<String>), Box<dyn Error>> {
    let mut list = false;
    let mut learn = false;
    let mut port: Option<String> = None;
    let mut config: Option<String> = None;

    let mut it = env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--list" => list = true,
            "--learn" => learn = true,
            "--help" | "-h" => {
                usage();
                std::process::exit(0);
            }
            "--port" => {
                port = Some(it.next().ok_or("--port requires a value")?);
            }
            "--config" => {
                config = Some(it.next().ok_or("--config requires a value")?);
            }
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    Ok((list, learn, port, config))
}

fn load_config(path: Option<&str>) -> Result<(Config, Option<String>), Box<dyn Error>> {
    if let Some(path) = path {
        let content =
            fs::read_to_string(path).map_err(|e| format!("failed to read config {path}: {e}"))?;
        let cfg: Config = serde_json::from_str(&content)
            .map_err(|e| format!("failed to parse config {path}: {e}"))?;
        return Ok((cfg, Some(path.to_string())));
    }

    // Default locations (first found wins).
    let candidates = ["mapping.json", "midi-type.json", "midi-type.config.json"];
    for c in candidates {
        if Path::new(c).exists() {
            let content = fs::read_to_string(c)?;
            let cfg: Config = serde_json::from_str(&content)
                .map_err(|e| format!("failed to parse config {c}: {e}"))?;
            return Ok((cfg, Some(c.to_string())));
        }
    }
    Ok((Config::default(), None))
}

fn parse_mapping_key(raw: &str) -> Result<MappingKey, Box<dyn Error>> {
    let s = raw.trim();
    if let Some((ch, note)) = s.split_once(':') {
        let channel: u8 = ch
            .trim()
            .parse()
            .map_err(|_| format!("invalid channel in mapping key {raw:?}"))?;
        let note: u8 = note
            .trim()
            .parse()
            .map_err(|_| format!("invalid note in mapping key {raw:?}"))?;
        if channel > 15 {
            return Err(format!("channel out of range in {raw:?} (expected 0-15)").into());
        }
        if note > 127 {
            return Err(format!("note out of range in {raw:?} (expected 0-127)").into());
        }
        return Ok(MappingKey {
            channel: Some(channel),
            note,
        });
    }

    let note: u8 = s.parse().map_err(|_| {
        format!("mapping key {raw:?} is not a valid note or channel:note (e.g. \"64\" or \"5:64\")")
    })?;
    if note > 127 {
        return Err(format!("note out of range in {raw:?} (expected 0-127)").into());
    }
    Ok(MappingKey {
        channel: None,
        note,
    })
}

fn mapping_to_action(v: &MappingValue) -> Result<Action, Box<dyn Error>> {
    match v {
        MappingValue::Text(s) => Ok(Action::Text(s.clone())),
        MappingValue::Detailed(d) => match (&d.text, &d.key, &d.hotkey, &d.hold) {
            (Some(t), None, None, None) => Ok(Action::Text(t.clone())),
            (None, Some(k), None, None) => Ok(Action::Key(k.clone())),
            (None, None, Some(keys), None) => {
                if keys.is_empty() {
                    return Err("hotkey must not be empty".into());
                }
                Ok(Action::Hotkey(keys.clone()))
            }
            (None, None, None, Some(h)) => {
                let name = h.to_lowercase();
                match name.as_str() {
                    "shift" | "ctrl" | "control" | "alt" | "option" | "meta" | "cmd"
                    | "command" | "super" | "win" | "windows" => Ok(Action::Hold(name)),
                    _ => Err(format!(
                        "unsupported hold modifier {h:?} (supported: shift, ctrl, alt, meta)"
                    )
                    .into()),
                }
            }
            _ => Err("mapping must have exactly one of: text, key, hotkey, hold".into()),
        },
    }
}

fn build_mappings(
    cfg: &Config,
) -> Result<(HashMap<(u8, u8), Action>, HashMap<u8, Action>), Box<dyn Error>> {
    let mut by_channel: HashMap<(u8, u8), Action> = HashMap::new();
    let mut any_channel: HashMap<u8, Action> = HashMap::new();
    for (k, v) in &cfg.mappings {
        let mk = parse_mapping_key(k)?;
        let action =
            mapping_to_action(v).map_err(|e| format!("invalid mapping for key {k:?}: {e}"))?;
        match mk.channel {
            Some(ch) => {
                by_channel.insert((ch, mk.note), action);
            }
            None => {
                any_channel.insert(mk.note, action);
            }
        }
    }
    Ok((by_channel, any_channel))
}

fn special_key(name: &str) -> Option<Key> {
    match name.to_lowercase().as_str() {
        "enter" | "return" => Some(Key::Return),
        "space" => Some(Key::Space),
        "tab" => Some(Key::Tab),
        "backspace" => Some(Key::Backspace),
        "delete" => Some(Key::Delete),
        "esc" | "escape" => Some(Key::Escape),
        "up" | "uparrow" => Some(Key::UpArrow),
        "down" | "downarrow" => Some(Key::DownArrow),
        "left" | "leftarrow" => Some(Key::LeftArrow),
        "right" | "rightarrow" => Some(Key::RightArrow),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" => Some(Key::PageUp),
        "pagedown" => Some(Key::PageDown),
        "shift" => Some(Key::Shift),
        "ctrl" | "control" => Some(Key::Control),
        "alt" | "option" => Some(Key::Alt),
        "meta" | "cmd" | "command" | "super" | "win" | "windows" => Some(Key::Meta),
        "capslock" => Some(Key::CapsLock),
        "f1" => Some(Key::F1),
        "f2" => Some(Key::F2),
        "f3" => Some(Key::F3),
        "f4" => Some(Key::F4),
        "f5" => Some(Key::F5),
        "f6" => Some(Key::F6),
        "f7" => Some(Key::F7),
        "f8" => Some(Key::F8),
        "f9" => Some(Key::F9),
        "f10" => Some(Key::F10),
        "f11" => Some(Key::F11),
        "f12" => Some(Key::F12),
        _ => None,
    }
}

fn emit(enigo: &mut Enigo, action: &Action) {
    let res = match action {
        Action::Text(s) => {
            if s.chars().count() == 1 {
                // Single-char: emit as key so held modifiers (Shift/Ctrl/Meta) apply.
                let c = s.chars().next().unwrap();
                enigo.key(Key::Unicode(c), Direction::Click)
            } else {
                enigo.text(s)
            }
        }
        Action::Key(name) => {
            if let Some(k) = special_key(name) {
                enigo.key(k, Direction::Click)
            } else if name.chars().count() == 1 {
                // Fall back to typing a single character.
                let c = name.chars().next().unwrap();
                enigo.key(Key::Unicode(c), Direction::Click)
            } else {
                eprintln!("unknown key name: {name}");
                Ok(())
            }
        }
        Action::Hotkey(keys) => {
            let mut resolved: Vec<Key> = Vec::new();
            for k in keys {
                if let Some(sk) = special_key(k) {
                    resolved.push(sk);
                } else if k.chars().count() == 1 {
                    resolved.push(Key::Unicode(k.chars().next().unwrap()));
                } else {
                    eprintln!("unknown hotkey key name: {k}");
                    return;
                }
            }
            // Press in order, release in reverse.
            for k in &resolved {
                if let Err(e) = enigo.key(*k, Direction::Press) {
                    eprintln!("key press error: {e:?}");
                    return;
                }
            }
            for k in resolved.iter().rev() {
                if let Err(e) = enigo.key(*k, Direction::Release) {
                    eprintln!("key release error: {e:?}");
                    return;
                }
            }
            Ok(())
        }
        Action::Hold(_) => {
            // Handled by hold state machine in main loop.
            Ok(())
        }
    };
    if let Err(e) = res {
        eprintln!("key emit error: {e:?}");
    }
}

fn modifier_key(name: &str) -> Option<Key> {
    match name.to_lowercase().as_str() {
        "shift" => Some(Key::Shift),
        "ctrl" | "control" => Some(Key::Control),
        "alt" | "option" => Some(Key::Alt),
        "meta" | "cmd" | "command" | "super" | "win" | "windows" => Some(Key::Meta),
        _ => None,
    }
}

fn active_modifiers(held: &HashMap<(u8, u8), Key>) -> Vec<Key> {
    let mut mods = Vec::new();
    for k in [Key::Shift, Key::Control, Key::Alt, Key::Meta] {
        if held.values().any(|v| *v == k) {
            mods.push(k);
        }
    }
    mods
}

fn emit_with_modifiers(enigo: &mut Enigo, action: &Action, mods: &[Key]) {
    if mods.is_empty() {
        emit(enigo, action);
        return;
    }

    // Hold active modifiers, emit action, then release modifiers.
    for k in mods {
        if let Err(e) = enigo.key(*k, Direction::Press) {
            eprintln!("modifier press error: {e:?}");
            return;
        }
    }
    emit(enigo, action);
    for k in mods.iter().rev() {
        if let Err(e) = enigo.key(*k, Direction::Release) {
            eprintln!("modifier release error: {e:?}");
            return;
        }
    }
}

fn pick_port(
    midi_in: &MidiInput,
    hint: Option<&str>,
) -> Result<midir::MidiInputPort, Box<dyn Error>> {
    let ports = midi_in.ports();
    if ports.is_empty() {
        return Err("No MIDI input ports found".into());
    }
    if let Some(hint) = hint {
        let needle = hint.to_lowercase();
        for p in &ports {
            let name = midi_in.port_name(p).unwrap_or_default();
            if name.to_lowercase().contains(&needle) {
                return Ok(p.clone());
            }
        }
        let names: Vec<String> = ports
            .iter()
            .map(|p| midi_in.port_name(p).unwrap_or_default())
            .collect();
        return Err(format!("No port matching {hint:?}. Available: {names:?}").into());
    }
    for p in &ports {
        let name = midi_in.port_name(p).unwrap_or_default().to_lowercase();
        if name.contains("aeroband") || name.contains("midi") {
            return Ok(p.clone());
        }
    }
    Ok(ports[0].clone())
}

fn main() -> Result<(), Box<dyn Error>> {
    let (list, learn, port_arg, config_arg) = parse_args()?;
    let (cfg, config_path) = load_config(config_arg.as_deref())?;

    let mut midi_in = MidiInput::new("midi-type")?;
    midi_in.ignore(Ignore::None);

    if list {
        for p in midi_in.ports() {
            println!("{}", midi_in.port_name(&p).unwrap_or_default());
        }
        return Ok(());
    }

    let port_hint = port_arg.as_deref().or(cfg.port.as_deref());
    let port = pick_port(&midi_in, port_hint)?;
    let port_name = midi_in
        .port_name(&port)
        .unwrap_or_else(|_| "(unknown)".into());

    let (by_channel, any_channel) = build_mappings(&cfg)?;
    let min_velocity: u8 = cfg.min_velocity.unwrap_or(1);
    let only_channel: Option<u8> = cfg.channel;
    let debounce = Duration::from_millis(cfg.debounce_ms.unwrap_or(80));
    let mapping_count = by_channel.len() + any_channel.len();

    println!("Listening on: {port_name}");
    match &config_path {
        Some(p) => println!("Config: {p} ({mapping_count} mapping(s))"),
        None => println!("Config: (none) - run with --learn, then create a config JSON"),
    }
    if learn {
        println!("LEARN mode: press controller keys/pads; Ctrl+C to quit.");
        println!("Tip: use \"channel:note\" keys in mappings (e.g. \"5:64\").");
    } else {
        println!("Typing mode: Ctrl+C to quit. Unmapped notes will be printed.");
        if mapping_count == 0 {
            println!("WARNING: no mappings loaded. Run with --learn and/or pass --config <file>.");
        }
    }
    io::stdout().flush().ok();

    let (tx, rx) = mpsc::channel::<NoteEvent>();
    let _conn = midi_in.connect(
        &port,
        "midi-type-in",
        move |_stamp, msg, _| {
            // MIDI note_on: [0x9n, note, velocity], note_off: [0x8n, note, vel]
            // Some devices send note_on with velocity 0 as note_off.
            if msg.len() < 3 {
                return;
            }
            let status = msg[0] & 0xF0;
            let channel = msg[0] & 0x0F;
            let note = msg[1];
            let vel = msg[2];

            if note == 0 {
                return; // noisy chatter seen on this device
            }
            if let Some(ch) = only_channel {
                if channel != ch {
                    return;
                }
            }

            let kind = match status {
                0x90 if vel > 0 => NoteEventKind::On,
                0x80 => NoteEventKind::Off,
                0x90 => NoteEventKind::Off, // note_on with vel 0
                _ => return,
            };

            if kind == NoteEventKind::On && vel <= min_velocity {
                return;
            }

            let _ = tx.send(NoteEvent {
                kind,
                channel,
                note,
                vel,
            });
        },
        (),
    )?;

    // Key injection happens on the main thread (Enigo is not Send on macOS).
    let mut enigo = Enigo::new(&Settings::default())?;
    let mut last_hit: HashMap<(u8, u8), Instant> = HashMap::new();
    let mut held_mods: HashMap<(u8, u8), Key> = HashMap::new(); // held modifier notes

    for ev in rx {
        let key = (ev.channel, ev.note);
        let action = by_channel
            .get(&key)
            .or_else(|| any_channel.get(&ev.note))
            .cloned();

        if ev.kind == NoteEventKind::Off {
            if held_mods.remove(&key).is_some() {
                println!(
                    "note_off ch={} note={} (key \"{}:{}\") -> modifier released",
                    ev.channel, ev.note, ev.channel, ev.note
                );
                io::stdout().flush().ok();
            }
            continue;
        }

        let now = Instant::now();
        if let Some(prev) = last_hit.get(&key) {
            if now.duration_since(*prev) < debounce {
                continue;
            }
        }
        last_hit.insert(key, now);

        match action {
            Some(Action::Hold(ref name)) => {
                if let Some(k) = modifier_key(name) {
                    held_mods.insert(key, k);
                    println!(
                        "note_on ch={} note={} vel={} (key \"{}:{}\") -> hold {:?}",
                        ev.channel, ev.note, ev.vel, ev.channel, ev.note, name
                    );
                } else {
                    println!(
                        "note_on ch={} note={} vel={} (key \"{}:{}\") -> unknown hold {:?}",
                        ev.channel, ev.note, ev.vel, ev.channel, ev.note, name
                    );
                }
                io::stdout().flush().ok();
            }
            Some(action) => {
                let mods = active_modifiers(&held_mods);
                println!(
                    "note_on ch={} note={} vel={} (key \"{}:{}\") -> {:?}{}",
                    ev.channel,
                    ev.note,
                    ev.vel,
                    ev.channel,
                    ev.note,
                    action,
                    if mods.is_empty() {
                        ""
                    } else {
                        " (with held modifiers)"
                    }
                );
                io::stdout().flush().ok();
                if !learn {
                    emit_with_modifiers(&mut enigo, &action, &mods);
                }
            }
            None => {
                println!(
                    "note_on ch={} note={} vel={} (key \"{}:{}\") -> unmapped",
                    ev.channel, ev.note, ev.vel, ev.channel, ev.note
                );
                io::stdout().flush().ok();
            }
        }
    }

    Ok(())
}
