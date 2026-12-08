# Handoff / Agent Notes

This file gives another coding agent the context needed to continue work on `midi-type`.

## Project summary

`midi-type` is a small Rust CLI that bridges a MIDI controller (AeroBand MIDI guitar) to keyboard input.

- Reads MIDI `note_on`/`note_off` events via `midir`
- Maps events to keyboard actions via JSON config
- Emits keyboard actions via `enigo`
- Intended to be free and usable on macOS and NixOS/Linux

Repo: https://github.com/benkio/midi-type

## Current status (important)

- Project compiles on macOS (`cargo check` passes).
- MIDI device detection and note learning were tested on macOS: `AeroBand Midi` was visible and produced `note_on` events.
- Actual key injection depends on OS permissions (macOS Accessibility/Input Monitoring for the terminal app).
- The dvorak mapping (`mapping.dvorak.json`) was adjusted from real user feedback, but the full layout has not been fully end-to-end validated for comfortable typing.
- Chord mapping (e.g. C major -> Ctrl+C) is **not implemented yet**; issue should track it.

## Local environment / known facts

- The AeroBand USB device appears as `AeroBand Midi`.
- Probed events showed multi-channel note messages (example channels seen: 0,3,4,5) and some noisy/chatter events (including `note=0` and quick duplicates).
- User-reported open strings (lowest reachable notes): `0:40`, `2:50`, `3:55`, `4:59`, `5:64`.
- Because the same pitch can appear on different guitar strings, mapping must support `channel:note`.

## What the tool supports now

### CLI

- `--list` : list MIDI input ports
- `--learn` : print incoming note on/off and mapping key (`"ch:note"`)
- `--config <file>` : load JSON config
- `--port <name-substring>` : select MIDI input port (overrides config)

### Config (JSON)

Top-level fields:
- `port` (string, optional): MIDI port name substring
- `min_velocity` (number, optional, default `1`): ignores note_on with `vel <= min_velocity`
- `debounce_ms` (number, optional, default `80`): debounce per `(channel,note)` for note_on actions
- `hold_timeout_ms` (default `30000`): sliding timeout for held modifiers
- `ignored_notes` (array, default none): notes dropped up front (AeroBand: `[0]`)
- `channel` (number 0-15, optional): global channel filter
- `mappings` (object): event key -> action

Mapping key formats:
- `"64"` => note 64 on any channel
- `"5:64"` => note 64 on channel 5 only (preferred for guitar)

Lookup precedence:
- exact `(channel,note)` mapping first
- then note-only mapping

### Action formats

- Text shorthand: `"4:60": "a"`
- Explicit text: `"4:60": { "text": "a" }`
- Named key: `"4:59": { "key": "enter" }`
- Hotkey combo: `"0:46": { "hotkey": ["meta", "c"] }`
- Modifier hold (new): `"2:50": { "hold": "ctrl" }`

Supported hold modifiers:
- `shift`, `ctrl`/`control`, `alt`/`option`, `meta`/`cmd`/`command`/`super`/`win`

Supported named keys include:
`enter/return`, `space`, `tab`, `backspace`, `delete`, `esc/escape`, arrows, `home/end`, `pageup/pagedown`, `shift/ctrl/alt/meta`, `capslock`, `f1`-`f12`.

## Hold-modifier behavior (implemented)

Implemented in `src/engine.rs` (wired up in `src/main.rs`):
- Handles `note_off` and `note_on vel=0` as release
- `hold` mappings are tracked in `held_mods` keyed by `(channel,note)`
- While held, non-hold actions are emitted with those modifiers pressed
- Single-character text/keys are emitted via `Key::Unicode(...)` so modifiers apply (e.g. Shift + `a` => `A`)

Caveats:
- No true "sticky"/toggle layer mode; only physical hold while note is down
- Depends on device sending note_off reliably
- Stuck modifiers are released by `hold_timeout_ms` (sliding) and on device disconnect
- Modifier behavior for symbols depends on OS/layout

## Live reload, permission check, disconnects

- `src/watch.rs` polls the config file; a valid change reloads **mappings only** (held modifiers survive); an invalid file keeps the previous mappings. Other settings need a restart.
- Typing mode refuses to start without OS key-injection permission; `--learn` skips the check.
- If the MIDI port disappears, held modifiers are released and the process exits with an error.

## Specs

`spec/midi-type-core.allium` (any controller) and `spec/midi-type-guitar.allium` (guitar layer) describe intended behaviour. Check with `allium check spec/*.allium`.

## Files to know

- `src/main.rs` - CLI args, port selection, wiring/I-O loop
- `src/config.rs` - config schema, mapping-key parsing, validation (key names resolved at load time; duplicates rejected)
- `src/midi.rs` - raw MIDI decoding + velocity/channel filter (pure)
- `src/engine.rs` - debounce + held-modifier state machine (pure; time injected)
- `src/keys.rs` - key-name -> `enigo::Key`
- `src/watch.rs` - mtime/len polling used for live config reload
- `src/emit.rs` - key injection (modifiers always released on error)

Run `cargo test` (unit tests cover all modules except `emit`, which needs a real keyboard).
- `mapping.example.json` - minimal example
- `mapping.dvorak.json` - user-customized dvorak/guitar mapping (real working draft)
- `shell.nix` - dev shell (macOS + Linux; adds `alsa-lib` on Linux)
- `README.md` - usage and config docs
- `.github/workflows/` - CI (`cargo test`) and tag-triggered release builds
- `Cargo.toml` / `Cargo.lock` - deps

## How to run / develop

Enter dev shell:

```bash
cd ~/playground/midi-type
nix-shell
```

Compile/check:

```bash
cargo check
cargo build
```

List ports:

```bash
cargo run -- --list
```

Learn mappings (recommended before editing config):

```bash
cargo run -- --learn --port "AeroBand Midi"
```

Run with config:

```bash
cargo run -- --config ./mapping.dvorak.json --port "AeroBand Midi"
```

## macOS testing notes

- Grant the terminal app permission in:
  - System Settings -> Privacy & Security -> Accessibility
  - Input Monitoring (if prompted)
- Without permission, MIDI events may be seen but keystrokes will not be injected.
- Focus a text editor/input field while testing typing mode.

## NixOS / Linux notes

- `shell.nix` includes `alsa-lib` on Linux.
- Use `--port` matching the ALSA/CoreMIDI-visible name.
- Wayland key injection may be unreliable with `enigo`; backend adaptation (`wtype`/`ydotool` or uinput) may be required.

## Suggested next tasks

1. **Chord mapping (feature request / issue):** map simultaneous note combinations (e.g. C major chord) to actions (e.g. `Ctrl+C`).
2. Add a `--dry-run` mode (print actions, no key injection).
3. Add layer/toggle modifiers (if desired) in addition to hold.
4. Add chord-matching tests once implemented (put the logic in `engine.rs`; it is already testable with an injected clock).

## Notes for chord implementation (future)

A chord feature should probably:
- collect note_on events in a short time window (30-80ms configurable)
- suppress single-note emissions until chord window resolves
- match by pitch class (C,E,G) instead of exact octave/channel, optionally also exact-note mode
- support per-chord action (`hotkey`, `text`, `key`)
- be opt-in/configurable so normal typing latency is not affected

See GitHub issue (to be created): chord mapping support.
