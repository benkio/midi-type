mod config;
mod emit;
mod engine;
mod keys;
mod midi;
mod watch;

use enigo::{Enigo, NewConError, Settings};
use midir::{Ignore, MidiInput, MidiInputPort};
use std::env;
use std::error::Error;
use std::io::{self, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use config::{build_mappings, load_config, load_mappings};
use engine::{Engine, Outcome};
use midi::{parse_message, Filter, NoteEvent};
use watch::FileWatcher;

#[derive(Debug, Default, PartialEq)]
struct Args {
    list: bool,
    learn: bool,
    help: bool,
    port: Option<String>,
    config: Option<String>,
}

fn usage() {
    eprintln!("midi-type - MIDI to keyboard bridge");
    eprintln!();
    eprintln!("Usage:");
    eprintln!("  midi-type [--config <file>] [--port <name-substring>] [--learn] [--list]");
    eprintln!();
    eprintln!("Options:");
    eprintln!("  --config <file>   JSON config file (mappings, port, filters)");
    eprintln!("  --port <name>     MIDI input port name substring (overrides config)");
    eprintln!("  --learn           Print incoming note events (no typing)");
    eprintln!("  --list            List MIDI input ports and exit");
    eprintln!("  --help            Show this help");
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, Box<dyn Error>> {
    let mut out = Args::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--list" => out.list = true,
            "--learn" => out.learn = true,
            "--help" | "-h" => out.help = true,
            "--port" => out.port = Some(it.next().ok_or("--port requires a value")?),
            "--config" => out.config = Some(it.next().ok_or("--config requires a value")?),
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    Ok(out)
}

/// Pick the port whose name contains `hint`, else a MIDI-looking one, else the first.
fn choose_port_index(names: &[String], hint: Option<&str>) -> Result<usize, Box<dyn Error>> {
    if names.is_empty() {
        return Err("No MIDI input ports found".into());
    }
    if let Some(hint) = hint {
        let needle = hint.to_lowercase();
        return names
            .iter()
            .position(|n| n.to_lowercase().contains(&needle))
            .ok_or_else(|| format!("No port matching {hint:?}. Available: {names:?}").into());
    }
    Ok(names
        .iter()
        .position(|n| {
            let n = n.to_lowercase();
            n.contains("aeroband") || n.contains("midi")
        })
        .unwrap_or(0))
}

fn pick_port(
    midi_in: &MidiInput,
    hint: Option<&str>,
) -> Result<(MidiInputPort, String), Box<dyn Error>> {
    let ports = midi_in.ports();
    let names: Vec<String> = ports
        .iter()
        .map(|p| midi_in.port_name(p).unwrap_or_default())
        .collect();
    let i = choose_port_index(&names, hint)?;
    Ok((ports[i].clone(), names[i].clone()))
}

fn describe(ev: &NoteEvent) -> String {
    format!(
        "note_on ch={} note={} vel={} (key \"{}:{}\")",
        ev.channel, ev.note, ev.vel, ev.channel, ev.note
    )
}

/// True while a port named `port_name` is still listed.
fn device_present(names: &[String], port_name: &str) -> bool {
    names.iter().any(|n| n == port_name)
}

fn port_names(midi_in: &MidiInput) -> Vec<String> {
    midi_in
        .ports()
        .iter()
        .map(|p| midi_in.port_name(p).unwrap_or_default())
        .collect()
}

/// Create the key injector, turning a missing OS permission into a clear message.
fn open_injector() -> Result<Enigo, Box<dyn Error>> {
    Enigo::new(&Settings::default()).map_err(|e| match e {
        NewConError::NoPermission => "key injection is not permitted. On macOS grant your \
             terminal Accessibility access (System Settings -> Privacy & Security -> \
             Accessibility) and try again. `--learn` works without it."
            .into(),
        other => format!("cannot initialise key injection: {other}").into(),
    })
}

const TICK: Duration = Duration::from_millis(200);
const DEVICE_CHECK_EVERY: Duration = Duration::from_secs(1);

fn main() -> Result<(), Box<dyn Error>> {
    let args = parse_args(env::args().skip(1))?;
    if args.help {
        usage();
        return Ok(());
    }
    let (cfg, config_path) = load_config(args.config.as_deref())?;

    let mut midi_in = MidiInput::new("midi-type")?;
    midi_in.ignore(Ignore::None);

    if args.list {
        for n in port_names(&midi_in) {
            println!("{n}");
        }
        return Ok(());
    }

    let port_hint = args.port.as_deref().or(cfg.port.as_deref());
    let (port, port_name) = pick_port(&midi_in, port_hint)?;

    let mappings = build_mappings(&cfg)?;
    let mapping_count = mappings.len();
    let mappings_empty = mappings.is_empty();
    let filter = Filter {
        min_velocity: cfg.min_velocity.unwrap_or(1),
        channel: cfg.channel,
        ignored_notes: cfg.ignored_notes.clone().unwrap_or_default(),
    };
    let mut engine = Engine::new(
        mappings,
        Duration::from_millis(cfg.debounce_ms.unwrap_or(80)),
        Duration::from_millis(cfg.hold_timeout_ms.unwrap_or(30_000)),
    );

    // Typing mode needs OS permission to inject keys; refuse early if missing.
    // Learn mode only prints, so it never needs it.
    let mut enigo = if args.learn {
        None
    } else {
        Some(open_injector()?)
    };

    println!("Listening on: {port_name}");
    match &config_path {
        Some(p) => println!("Config: {p} ({mapping_count} mapping(s), reloads on change)"),
        None => println!("Config: (none) - run with --learn, then create a config JSON"),
    }
    if args.learn {
        println!("LEARN mode: press controller keys/pads; Ctrl+C to quit.");
        println!("Tip: use \"channel:note\" keys in mappings (e.g. \"5:64\").");
    } else {
        println!("Typing mode: Ctrl+C to quit. Unmapped notes will be printed.");
        if mappings_empty {
            println!("WARNING: no mappings loaded. Run with --learn and/or pass --config <file>.");
        }
    }
    io::stdout().flush().ok();

    let (tx, rx) = mpsc::channel::<NoteEvent>();
    let _conn = midi_in.connect(
        &port,
        "midi-type-in",
        move |_stamp, msg, _| {
            if let Some(ev) = parse_message(msg, &filter) {
                let _ = tx.send(ev);
            }
        },
        (),
    )?;

    // `connect` consumed `midi_in`; a second handle lets us notice the port vanishing.
    let watcher_in = MidiInput::new("midi-type-watch")?;
    let mut config_watcher = config_path.as_deref().map(FileWatcher::new);
    let mut last_device_check = Instant::now();
    let stdout = io::stdout();

    loop {
        // Key injection happens on this thread (Enigo is not Send on macOS).
        match rx.recv_timeout(TICK) {
            Ok(ev) => {
                let mut out = stdout.lock();
                match engine.handle(ev, Instant::now()) {
                    Outcome::Ignored => continue,
                    Outcome::Released(_) => {
                        let _ = writeln!(
                            out,
                            "note_off ch={} note={} (key \"{}:{}\") -> modifier released",
                            ev.channel, ev.note, ev.channel, ev.note
                        );
                    }
                    Outcome::Held(k) => {
                        let _ = writeln!(out, "{} -> hold {k:?}", describe(&ev));
                    }
                    Outcome::Unmapped => {
                        let _ = writeln!(out, "{} -> unmapped", describe(&ev));
                    }
                    Outcome::Fire { action, mods } => {
                        let _ = writeln!(
                            out,
                            "{} -> {action:?}{}",
                            describe(&ev),
                            if mods.is_empty() {
                                ""
                            } else {
                                " (with held modifiers)"
                            }
                        );
                        let _ = out.flush();
                        if let Some(enigo) = enigo.as_mut() {
                            emit::emit(enigo, action, &mods);
                        }
                    }
                }
                let _ = out.flush();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        let now = Instant::now();

        for ((ch, note), modifier) in engine.expire(now) {
            println!(
                "hold ch={ch} note={note} (key \"{ch}:{note}\") -> modifier {modifier:?} released (timeout)"
            );
        }

        if let (Some(w), Some(path)) = (config_watcher.as_mut(), config_path.as_deref()) {
            if w.changed() {
                match load_mappings(path) {
                    Ok(m) => {
                        println!("Config reloaded: {path} ({} mapping(s))", m.len());
                        engine.replace_mappings(m);
                    }
                    Err(e) => eprintln!("Config reload failed, keeping previous mappings: {e}"),
                }
            }
        }

        if now.duration_since(last_device_check) >= DEVICE_CHECK_EVERY {
            last_device_check = now;
            if !device_present(&port_names(&watcher_in), &port_name) {
                let released = engine.release_all();
                eprintln!(
                    "MIDI device {port_name:?} disconnected; released {} held modifier(s). Exiting.",
                    released.len()
                );
                return Err(format!("device {port_name:?} disconnected").into());
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Result<Args, Box<dyn Error>> {
        parse_args(v.iter().map(|s| s.to_string()))
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_args() {
        assert_eq!(args(&[]).unwrap(), Args::default());
        let a = args(&["--learn", "--port", "Aero", "--config", "c.json", "--list"]).unwrap();
        assert!(a.learn && a.list && !a.help);
        assert_eq!(a.port.as_deref(), Some("Aero"));
        assert_eq!(a.config.as_deref(), Some("c.json"));
        assert!(args(&["-h"]).unwrap().help);
    }

    #[test]
    fn rejects_bad_args() {
        assert!(args(&["--port"]).is_err());
        assert!(args(&["--config"]).is_err());
        assert!(args(&["--nope"]).is_err());
    }

    #[test]
    fn device_presence() {
        let n = names(&["IAC Driver", "AeroBand Midi"]);
        assert!(device_present(&n, "AeroBand Midi"));
        assert!(!device_present(&n, "aeroband midi"));
        assert!(!device_present(&[], "AeroBand Midi"));
    }

    #[test]
    fn port_selection() {
        let n = names(&["IAC Driver", "AeroBand Midi", "Other"]);
        assert_eq!(choose_port_index(&n, Some("other")).unwrap(), 2);
        assert_eq!(choose_port_index(&n, None).unwrap(), 1);
        assert!(choose_port_index(&n, Some("zzz")).is_err());
        assert_eq!(choose_port_index(&names(&["foo", "bar"]), None).unwrap(), 0);
        assert!(choose_port_index(&[], None).is_err());
    }
}
