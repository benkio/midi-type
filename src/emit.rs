//! Keyboard injection via enigo.

use enigo::{Direction, Enigo, InputError, Key, Keyboard};

use crate::config::Action;

/// Press `keys` in order, run `body`, then release in reverse order.
/// Keys that were pressed are always released, even if a later press or
/// `body` fails, so a modifier can never be left stuck down.
fn with_pressed(
    enigo: &mut Enigo,
    keys: &[Key],
    body: impl FnOnce(&mut Enigo) -> Result<(), InputError>,
) -> Result<(), InputError> {
    let mut pressed = 0;
    let mut result = Ok(());
    for k in keys {
        match enigo.key(*k, Direction::Press) {
            Ok(()) => pressed += 1,
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    if result.is_ok() {
        result = body(enigo);
    }
    for k in keys[..pressed].iter().rev() {
        let released = enigo.key(*k, Direction::Release);
        if result.is_ok() {
            result = released;
        }
    }
    result
}

fn emit_action(enigo: &mut Enigo, action: &Action) -> Result<(), InputError> {
    match action {
        // Single chars go through `key` so held modifiers (Shift/Ctrl/Meta) apply.
        Action::Text(s) => {
            let mut chars = s.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => enigo.key(Key::Unicode(c), Direction::Click),
                _ => enigo.text(s),
            }
        }
        Action::Key(k) => enigo.key(*k, Direction::Click),
        Action::Hotkey(keys) => with_pressed(enigo, keys, |_| Ok(())),
        Action::Hold(_) => Ok(()), // handled by the engine
    }
}

/// Emit `action` with `mods` held around it. Errors are reported, not fatal.
pub fn emit(enigo: &mut Enigo, action: &Action, mods: &[Key]) {
    if let Err(e) = with_pressed(enigo, mods, |en| emit_action(en, action)) {
        eprintln!("key emit error: {e:?}");
    }
}
