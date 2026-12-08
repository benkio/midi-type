# midi-type

A small Rust CLI that turns MIDI `note_on` events into keyboard typing.

It is meant as a simple, free bridge for using a MIDI controller (e.g. AeroBand MIDI guitar) to type text/keys on a computer.

- MIDI input: [`midir`](https://crates.io/crates/midir) (CoreMIDI on macOS, ALSA on Linux)
- Key injection: [`enigo`](https://crates.io/crates/enigo)
- Mapping/config: external JSON file

## What it does

- Listens to a MIDI input port.
- On `note_on` (velocity > threshold), looks up the event in a JSON mapping.
- Emits either typed text, a named key, a hotkey combo, or holds a modifier while a note is down.
- Runs in `--learn` mode to print incoming notes so you can build a mapping.

> Note: The AeroBand device probed during setup emitted some noisy `note=0` / multi-channel chatter. Add `"ignored_notes": [0]` to your config to drop it; debounce/velocity/channel filters are also supported.

## Requirements

### macOS
- Nix (for the dev shell) or a Rust toolchain.
- **Accessibility permission** for the terminal app running `midi-type`:
  - System Settings -> Privacy & Security -> Accessibility
  - Also allow Input Monitoring if prompted
  Without this, MIDI can be read but keystrokes will not be injected.
- The MIDI device must be visible to macOS (Audio MIDI Setup -> Window -> Show MIDI Studio).

### NixOS / Linux
- ALSA dev libraries for build (`alsa-lib`, provided by `shell.nix`).
- A visible MIDI input port (check with `aconnect -l` / `aseqdump -l`).
- Key injection:
  - **X11:** `enigo` works in typical setups.
  - **Wayland:** `enigo` key injection is often unreliable; this project currently uses `enigo` directly, so Wayland may require adapting the emit backend to `wtype`/`ydotool` (or a uinput approach).

## Project layout

- `src/main.rs` - CLI args, port selection, main I/O loop
- `src/config.rs` - config schema, mapping-key parsing, validation
- `src/midi.rs` - raw MIDI decoding and velocity/channel/ignored-note filter
- `src/engine.rs` - debounce and held-modifier state machine
- `src/keys.rs` - key names -> `enigo` keys
- `src/emit.rs` - key injection
- `src/watch.rs` - config file change detection (live reload)
- `spec/` - Allium behavioural specs (`midi-type-core.allium`, `midi-type-guitar.allium`)
- `shell.nix` - dev shell (Rust toolchain + pkg-config + Linux ALSA deps)
- `mapping.example.json` - small example config
- `mapping.dvorak.json` - a fuller dvorak-style guitar layout using modifier holds (a working draft; adapt to your learned notes)
- `HANDOFF.md` - notes for continuing development
- `Cargo.toml` - Rust dependencies

Run the unit tests with `cargo test`. CI runs them on pushes to `main` and on pull requests; pushing a `v*` tag builds Linux/macOS release binaries.

## Development shell

Enter the Nix dev shell:

```bash
cd ~/playground/midi-type
nix-shell
```

The shell provides: `rustc`, `cargo`, `rustfmt`, `clippy`, `pkg-config`, `rust-analyzer` (and `alsa-lib` on Linux).

## Build / compile

Inside `nix-shell`:

```bash
cargo check
cargo build
cargo build --release
```

The release binary will be at:

```bash
./target/release/midi-type
```

## Run

### List MIDI input ports

```bash
nix-shell --run "cargo run -- --list"
# or after build:
./target/debug/midi-type --list
```

### Learn mode (discover mapping keys)

Use this to see what your controller sends. Press the controls you want to map, then copy the printed mapping keys into your config.

```bash
nix-shell --run "cargo run -- --learn --port \"AeroBand Midi\""
```

Example output:

```text
Listening on: AeroBand Midi
Config: (none) - run with --learn, then create a config JSON
LEARN mode: press controller keys/pads; Ctrl+C to quit.
Tip: use "channel:note" keys in mappings (e.g. "5:64").
...
note_on ch=5 note=64 vel=16 (key "5:64") -> unmapped
```

Use the printed `key "ch:note"` value directly in your JSON mapping.

### Run with a mapping config

```bash
nix-shell --run "cargo run -- --config ./mapping.json"
```

Override port from CLI (takes precedence over config):

```bash
nix-shell --run "cargo run -- --config ./mapping.json --port \"AeroBand Midi\""
```

## Mapping / config file (JSON)

Pass a config with `--config <file>`. If `--config` is not given, the app looks for (in the current directory):
1. `mapping.json`
2. `midi-type.json`
3. `midi-type.config.json`

### Example

```json
{
  "port": "AeroBand Midi",
  "min_velocity": 1,
  "debounce_ms": 80,
  "hold_timeout_ms": 30000,
  "ignored_notes": [0],
  "mappings": {
    "5:64": { "key": "space" },
    "4:59": { "text": "a" },
    "3:55": { "text": "b" },
    "0:40": { "key": "enter" },
    "0:41": { "hold": "shift" },
    "5:65": { "hotkey": ["meta", "c"] }
  }
}
```

### Fields

- `port` (string, optional): MIDI input port name substring to select (e.g. `"AeroBand Midi"`). CLI `--port` overrides this.
- `min_velocity` (number, optional, default `1`): ignore `note_on` events with velocity <= this value.
- `debounce_ms` (number, optional, default `80`): ignore repeated hits of the same note within this window (helps noisy/chordy controllers).
- `hold_timeout_ms` (number, optional, default `30000`): a held modifier (`hold` mapping) with no activity for this long is released, in case its `note_off` was lost. Playing any key while it is held restarts the timer.
- `ignored_notes` (array of 0-127, optional, default none): notes dropped before anything else, e.g. `[0]` for the AeroBand's note-0 chatter.
- `channel` (number 0-15, optional): global filter; only accept events from this MIDI channel. Omit for any channel.
- `mappings` (object, required for typing mode): map of MIDI event key -> action.

### Mapping keys

Mapping keys support both formats:

- `"64"` - match note `64` on **any** channel
- `"5:64"` - match note `64` only on channel `5` (**recommended for MIDI guitar**)

A channel-specific mapping (`"5:64"`) takes precedence over a note-only mapping (`"64"`).

For a 6-string MIDI guitar this matters because the same pitch can appear on different strings; strings are usually reported as different MIDI channels.

### Mapping action formats

Each mapping value can be:

- Text (shorthand):
  ```json
  "4:59": "a"
  ```
- Text (explicit):
  ```json
  "4:59": { "text": "hello" }
  ```
- Named key:
  ```json
  "0:40": { "key": "enter" }
  ```
- Hotkey combo (pressed in order, released in reverse):
  ```json
  "5:65": { "hotkey": ["meta", "c"] }
  ```
- Modifier hold (held while the note is down; applies to other notes played meanwhile):
  ```json
  "0:41": { "hold": "shift" }
  ```
  Supported: `shift`, `ctrl/control`, `alt/option`, `meta/cmd/command/super/win`. Released on `note_off` (or `note_on` with velocity 0), after `hold_timeout_ms` of inactivity, or on device disconnect. A mapping must have exactly one of `text`, `key`, `hotkey`, `hold`; unknown fields and duplicate mappings are rejected at load.

Supported key names (case-insensitive) include:
`enter/return`, `space`, `tab`, `backspace`, `delete`, `esc/escape`, `up/down/left/right`, `home`, `end`, `pageup`, `pagedown`, `shift`, `ctrl/control`, `alt/option`, `meta/cmd/command/super/win`, `capslock`, `f1`-`f12`.

## Suggested config for a MIDI guitar (6 strings, 21 frets)

If the goal is to "substitute the keyboard entirely", don't try to make it behave like a piano-keyboard. Use the guitar layout as a **grid**:

- **6 strings = 6 rows/layers** (by MIDI channel)
- **frets = columns/actions**
- start with frets 0-12 for the main layout, keep high frets for extras/macros

A practical full-keyboard-style layout:

| String (MIDI channel) | Role | Suggested frets mapping |
|---|---|---|
| String 1 / low E | Modifiers & common shortcuts | `Esc`, `Tab`, `Shift`, `Ctrl`, `Alt`, `Meta`, `Cmd/Ctrl+C`, `V`, `Z`, `Shift+Z`, `A`, `S`, ... |
| String 2 / A | Navigation & editing | arrows, `Home/End`, `PgUp/PgDn`, `Delete`, `Backspace`, `Enter`, `Space` |
| String 3 / D | Numbers / symbols | `1..0 - =` and punctuation |
| String 4 / G | QWERTY top row | `q w e r t y u i o p [ ] \\` |
| String 5 / B | QWERTY home row | `a s d f g h j k l ; '` (+ `Enter`) |
| String 6 / high e | QWERTY bottom row | `z x c v b n m , . /` (+ `Space`) |

This gives full text entry plus navigation and shortcuts, while keeping the mental model "one string = one row".

### Important caveats

- **You must learn real `channel:note` values first.** Do not assume channel 0 is low E; devices/firmware vary. Use `--learn` and press frets per string.
- The included `mapping.dvorak.json` is a **working draft** for one specific guitar. Copy it and replace keys with your learned values.
- Keys are emitted on `note_on`; there is no key repeat or key-up behavior. Modifiers can be held with `{ "hold": "shift" }` (physical hold only: no sticky/toggle layers, and it relies on the device sending `note_off`; stuck modifiers are released by `hold_timeout_ms`). Modifier effect on symbols depends on OS/keyboard layout.
- "Full keyboard replacement" is realistic for macro/text entry, but for heavy typing a normal keyboard is still better ergonomically.

### Recommended workflow

1. Run `--learn`.
2. For each string, pluck open + frets you plan to use and record `channel:note`.
3. Copy `mapping.dvorak.json` (or `mapping.example.json`) to `mapping.json`.
4. Replace template keys with your real `channel:note` keys, keeping the action layout you like.
5. Start with 2-3 strings only, then expand.

## Live reload, safety and disconnects

- The config file is watched; saving it reloads the **mappings** without restarting. An invalid file is reported and the previous mappings stay active. Other settings (`port`, filters, timeouts) need a restart. Held modifiers survive a reload.
- Typing mode checks at startup that the OS allows key injection (macOS Accessibility) and refuses to start with a clear message if not. `--learn` never needs it.
- If the MIDI device disappears, held modifiers are released, a message is printed and the tool exits.

## Initial testing checklist (recommended)

1. Confirm the device is visible as a MIDI port (`--list`).
2. Run `--learn` and press each control you want to use; record the `ch:note` keys.
3. Copy `mapping.example.json` to `mapping.json` (or start from `mapping.dvorak.json`) and replace keys/actions.
4. Focus a text editor / input field.
5. Run with `--config ./mapping.json` and verify mapped notes type as expected.
6. If nothing types on macOS, re-check Accessibility/Input Monitoring permissions for the terminal app.

## Troubleshooting

- **No MIDI input ports found**: device not connected/exposed as MIDI. Check cable/power and Audio MIDI Setup (macOS) or `aconnect -l` (Linux).
- **Port found but no events in learn mode**: make sure you selected the correct port; press the actual MIDI-sending controls; some devices have modes.
- **Events show but nothing types (macOS)**: grant Accessibility/Input Monitoring to the terminal app running the command.
- **Too many duplicate/noisy events**: increase `debounce_ms`, set `min_velocity`, or set a global/per-mapping channel.
- **Same note appears on different strings**: use `"channel:note"` mapping keys.
- **Wayland typing doesn't work**: expected limitation with `enigo` in some environments; adapt output backend to `wtype`/`ydotool`.

## Notes / future improvements

- Add a `--dry-run` mode (show actions without typing).
- Add support for CC messages / velocity-based actions.
- Add a Wayland backend (`wtype`/`ydotool`) behind a config/feature flag.
- Add chord mapping (simultaneous notes -> action) and sticky/toggle layers.
- Package as a Nix flake app.
