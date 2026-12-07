mod config;
mod emit;
mod engine;
mod keys;
mod midi;

use enigo::{Enigo, Settings};
use midir::{Ignore, MidiInput, MidiInputPort};
use std::env;
use std::error::Error;
use std::io::{self, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use config::{build_mappings, load_config};
use engine::{Engine, Outcome};
use midi::{parse_message, Filter, NoteEvent};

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
        for p in midi_in.ports() {
            println!("{}", midi_in.port_name(&p).unwrap_or_default());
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
    };
    let mut engine = Engine::new(
        mappings,
        Duration::from_millis(cfg.debounce_ms.unwrap_or(80)),
    );

    println!("Listening on: {port_name}");
    match &config_path {
        Some(p) => println!("Config: {p} ({mapping_count} mapping(s))"),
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

    // Key injection happens on the main thread (Enigo is not Send on macOS).
    let mut enigo = Enigo::new(&Settings::default())?;
    let stdout = io::stdout();

    for ev in rx {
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
                if !args.learn {
                    emit::emit(&mut enigo, action, &mods);
                }
            }
        }
        let _ = out.flush();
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
    fn port_selection() {
        let n = names(&["IAC Driver", "AeroBand Midi", "Other"]);
        assert_eq!(choose_port_index(&n, Some("other")).unwrap(), 2);
        assert_eq!(choose_port_index(&n, None).unwrap(), 1);
        assert!(choose_port_index(&n, Some("zzz")).is_err());
        assert_eq!(choose_port_index(&names(&["foo", "bar"]), None).unwrap(), 0);
        assert!(choose_port_index(&[], None).is_err());
    }
}
