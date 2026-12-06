# midi-type

A small Rust CLI that turns MIDI `note_on` events into keyboard typing.

It is meant as a simple, free bridge for using a MIDI controller (e.g. AeroBand) to type text/keys on a computer.

- MIDI input: [`midir`](https://crates.io/crates/midir) (CoreMIDI on macOS, ALSA on Linux)
- Key injection: [`enigo`](https://crates.io/crates/enigo)
- Mapping/config: external JSON file

## What it does

- Listens to a MIDI input port.
- On `note_on` (velocity > threshold), looks up the note number in a JSON mapping.
- Emits either typed text, a named key, or a hotkey combo.
- Runs in `--learn` mode to print incoming notes so you can build a mapping.

> Note: The AeroBand device probed during setup emitted some noisy `note=0` / multi-channel chatter. The app ignores `note=0` and supports debounce/velocity/channel filters.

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

- `src/main.rs` - CLI + MIDI listener + key injection
- `shell.nix` - dev shell (Rust toolchain + pkg-config + Linux ALSA deps)
- `mapping.example.json` - example config/mapping
- `Cargo.toml` - Rust dependencies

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

### Learn mode (discover note mappings)

Use this to see what your controller sends. Press the controls you want to map, then copy the note numbers into your config.

```bash
nix-shell --run "cargo run -- --learn --port \"AeroBand Midi\""
```

Example output:

```text
Listening on: AeroBand Midi
Config: (none) - run with --learn, then create a config JSON
LEARN mode: press controller keys/pads; Ctrl+C to quit.
...
note_on ch=5 note=64 vel=16 -> unmapped
```

### Run with a mapping config

```bash
nix-shell --run "cargo run -- --config ./mapping.example.json"
```

Override port from CLI (takes precedence over config):

```bash
nix-shell --run "cargo run -- --config ./mapping.example.json --port \"AeroBand Midi\""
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
  "channel": null,
  "mappings": {
    "40": { "key": "enter" },
    "55": { "text": " " },
    "59": { "text": "a" },
    "63": { "text": "b" },
    "64": { "key": "space" },
    "65": { "hotkey": ["meta", "c"] }
  }
}
```

### Fields

- `port` (string, optional): MIDI input port name substring to select (e.g. `"AeroBand Midi"`). CLI `--port` overrides this.
- `min_velocity` (number, optional, default `1`): ignore `note_on` events with velocity <= this value.
- `debounce_ms` (number, optional, default `80`): ignore repeated hits of the same note within this window (helps noisy/chordy controllers).
- `channel` (number 0-15, optional): only accept events from this MIDI channel. Omit for any channel.
- `mappings` (object, required for typing mode): map of MIDI note number (string key) -> action.

### Mapping action formats

Each mapping value can be:

- Text (shorthand):
  ```json
  "59": "a"
  ```
- Text (explicit):
  ```json
  "59": { "text": "hello" }
  ```
- Named key:
  ```json
  "40": { "key": "enter" }
  ```
- Hotkey combo (pressed in order, released in reverse):
  ```json
  "65": { "hotkey": ["meta", "c"] }
  ```

Supported key names (case-insensitive) include:
`enter/return`, `space`, `tab`, `backspace`, `delete`, `esc/escape`, `up/down/left/right`, `home`, `end`, `pageup`, `pagedown`, `shift`, `ctrl/control`, `alt/option`, `meta/cmd/command/super/win`, `capslock`, `f1`-`f12`.

## Initial testing checklist (recommended)

1. Confirm the device is visible as a MIDI port (`--list`).
2. Run `--learn` and press each control you want to use; record the note numbers.
3. Copy `mapping.example.json` to `mapping.json` and replace note numbers/actions.
4. Focus a text editor / input field.
5. Run with `--config ./mapping.json` and verify mapped notes type as expected.
6. If nothing types on macOS, re-check Accessibility/Input Monitoring permissions for the terminal app.

## Troubleshooting

- **No MIDI input ports found**: device not connected/exposed as MIDI. Check cable/power and Audio MIDI Setup (macOS) or `aconnect -l` (Linux).
- **Port found but no events in learn mode**: make sure you selected the correct port; press the actual MIDI-sending controls; some devices have modes.
- **Events show but nothing types (macOS)**: grant Accessibility/Input Monitoring to the terminal app running the command.
- **Too many duplicate/noisy events**: increase `debounce_ms`, set `min_velocity`, or set `channel`.
- **Wayland typing doesn't work**: expected limitation with `enigo` in some environments; adapt output backend to `wtype`/`ydotool`.

## Notes / future improvements

- Add a `--dry-run` mode (show actions without typing).
- Add support for CC messages / velocity-based actions.
- Add a Wayland backend (`wtype`/`ydotool`) behind a config/feature flag.
- Package as a Nix flake app.
