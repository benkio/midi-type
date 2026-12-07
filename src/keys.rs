//! Key-name resolution (config strings -> `enigo::Key`).

use enigo::Key;

/// Resolve a modifier name (`shift`, `ctrl`, `alt`, `meta` and aliases).
pub fn modifier_key(name: &str) -> Option<Key> {
    match name.to_lowercase().as_str() {
        "shift" => Some(Key::Shift),
        "ctrl" | "control" => Some(Key::Control),
        "alt" | "option" => Some(Key::Alt),
        "meta" | "cmd" | "command" | "super" | "win" | "windows" => Some(Key::Meta),
        _ => None,
    }
}

/// Resolve a named (non-character) key.
fn special_key(name: &str) -> Option<Key> {
    if let Some(k) = modifier_key(name) {
        return Some(k);
    }
    let lower = name.to_lowercase();
    Some(match lower.as_str() {
        "enter" | "return" => Key::Return,
        "space" => Key::Space,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "esc" | "escape" => Key::Escape,
        "up" | "uparrow" => Key::UpArrow,
        "down" | "downarrow" => Key::DownArrow,
        "left" | "leftarrow" => Key::LeftArrow,
        "right" | "rightarrow" => Key::RightArrow,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "capslock" => Key::CapsLock,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => return None,
    })
}

/// Resolve a key name: a named key, or a single character.
pub fn resolve_key(name: &str) -> Option<Key> {
    if let Some(k) = special_key(name) {
        return Some(k);
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(Key::Unicode(c)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_aliases_case_insensitively() {
        assert_eq!(resolve_key("Enter"), Some(Key::Return));
        assert_eq!(resolve_key("RETURN"), Some(Key::Return));
        assert_eq!(resolve_key("esc"), Some(Key::Escape));
        assert_eq!(resolve_key("cmd"), Some(Key::Meta));
        assert_eq!(resolve_key("F12"), Some(Key::F12));
    }

    #[test]
    fn single_char_falls_back_to_unicode() {
        assert_eq!(resolve_key("a"), Some(Key::Unicode('a')));
        assert_eq!(resolve_key("é"), Some(Key::Unicode('é')));
    }

    #[test]
    fn unknown_names_are_rejected() {
        assert_eq!(resolve_key("bogus"), None);
        assert_eq!(resolve_key(""), None);
        assert_eq!(resolve_key("f13"), None);
    }

    #[test]
    fn modifier_key_only_accepts_modifiers() {
        assert_eq!(modifier_key("Option"), Some(Key::Alt));
        assert_eq!(modifier_key("super"), Some(Key::Meta));
        assert_eq!(modifier_key("enter"), None);
        assert_eq!(modifier_key("a"), None);
    }
}
