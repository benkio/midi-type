use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use midir::{Ignore, MidiInput};
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::io::{self, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
enum Action {
    Text(String),
    Special(&'static str),
    // Hotkey(Vec<&'static str>), // extend as needed
}

#[derive(Clone, Copy, Debug)]
struct NoteEvent {
    channel: u8,
    note: u8,
    vel: u8,
}

fn usage() {
    eprintln!("Usage: midi-type [--list] [--learn] [--port <name-substring>]");
}

fn special_key(name: &str) -> Option<Key> {
    match name.to_lowercase().as_str() {
        "enter" | "return" => Some(Key::Return),
        "space" => Some(Key::Space),
        "tab" => Some(Key::Tab),
        "backspace" => Some(Key::Backspace),
        "delete" => Some(Key::Delete),
        "esc" | "escape" => Some(Key::Escape),
        "up" => Some(Key::UpArrow),
        "down" => Some(Key::DownArrow),
        "left" => Some(Key::LeftArrow),
        "right" => Some(Key::RightArrow),
        _ => None,
    }
}

fn emit(enigo: &mut Enigo, action: &Action) {
    let res = match action {
        Action::Text(s) => enigo.text(s),
        Action::Special(name) => {
            if let Some(k) = special_key(name) {
                enigo.key(k, Direction::Click)
            } else {
                eprintln!("unknown special key: {name}");
                Ok(())
            }
        }
    };
    if let Err(e) = res {
        eprintln!("key emit error: {e:?}");
    }
}

fn pick_port(midi_in: &MidiInput, hint: Option<&str>) -> Result<midir::MidiInputPort, Box<dyn Error>> {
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
    let args: Vec<String> = env::args().skip(1).collect();
    let list = args.iter().any(|a| a == "--list");
    let learn = args.iter().any(|a| a == "--learn");
    let port_hint = args
        .windows(2)
        .find(|w| w[0] == "--port")
        .map(|w| w[1].as_str());
    if args.iter().any(|a| a == "--help" || a == "-h") {
        usage();
        return Ok(());
    }

    let mut midi_in = MidiInput::new("midi-type")?;
    midi_in.ignore(Ignore::None);

    if list {
        for p in midi_in.ports() {
            println!("{}", midi_in.port_name(&p).unwrap_or_default());
        }
        return Ok(());
    }

    let port = pick_port(&midi_in, port_hint)?;
    let port_name = midi_in.port_name(&port).unwrap_or_else(|_| "(unknown)".into());

    // --- CONFIG: fill this in using --learn ---
    // Map MIDI note number -> action.
    let mut map: HashMap<u8, Action> = HashMap::new();
    // Examples (replace with your real mappings):
    // map.insert(64, Action::Text("a".into()));
    // map.insert(59, Action::Text("b".into()));
    // map.insert(55, Action::Special("space"));
    // map.insert(40, Action::Special("enter"));

    // Optional filters
    let min_velocity: u8 = 1;
    let only_channel: Option<u8> = None; // Some(0) for channel 0 only
    let debounce = Duration::from_millis(80);

    println!("Listening on: {port_name}");
    if learn {
        println!("LEARN mode: press controller keys/pads; Ctrl+C to quit.");
    } else {
        println!("Typing mode: Ctrl+C to quit. Unmapped notes will be printed.");
        if map.is_empty() {
            println!("WARNING: mapping is empty. Run with --learn, then edit src/main.rs.");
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

            if status != 0x90 || vel <= min_velocity {
                return;
            }
            if note == 0 {
                return; // noisy chatter seen on this device
            }
            if let Some(ch) = only_channel {
                if channel != ch {
                    return;
                }
            }
            let _ = tx.send(NoteEvent { channel, note, vel });
        },
        (),
    )?;

    // Key injection happens on the main thread (Enigo is not Send on macOS).
    let mut enigo = Enigo::new(&Settings::default())?;
    let mut last_hit: HashMap<u8, Instant> = HashMap::new();

    for ev in rx {
        let now = Instant::now();
        if let Some(prev) = last_hit.get(&ev.note) {
            if now.duration_since(*prev) < debounce {
                continue;
            }
        }
        last_hit.insert(ev.note, now);

        match map.get(&ev.note) {
            Some(action) => {
                println!(
                    "note_on ch={} note={} vel={} -> {:?}",
                    ev.channel, ev.note, ev.vel, action
                );
                io::stdout().flush().ok();
                if !learn {
                    emit(&mut enigo, action);
                }
            }
            None => {
                println!(
                    "note_on ch={} note={} vel={} -> unmapped",
                    ev.channel, ev.note, ev.vel
                );
                io::stdout().flush().ok();
            }
        }
    }

    Ok(())
}
