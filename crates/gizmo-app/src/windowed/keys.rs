//! Keys by what they write, for a program whose keys are the letters in its menus
//! ([`App::with_keys_by_letter`](super::App::with_keys_by_letter)).

use std::collections::HashMap;

use winit::keyboard::{Key, KeyCode, PhysicalKey};

/// From `a` to `z`: the key each is on where it is printed on a US keyboard.
const LETTERS: [KeyCode; 26] = [
    KeyCode::KeyA,
    KeyCode::KeyB,
    KeyCode::KeyC,
    KeyCode::KeyD,
    KeyCode::KeyE,
    KeyCode::KeyF,
    KeyCode::KeyG,
    KeyCode::KeyH,
    KeyCode::KeyI,
    KeyCode::KeyJ,
    KeyCode::KeyK,
    KeyCode::KeyL,
    KeyCode::KeyM,
    KeyCode::KeyN,
    KeyCode::KeyO,
    KeyCode::KeyP,
    KeyCode::KeyQ,
    KeyCode::KeyR,
    KeyCode::KeyS,
    KeyCode::KeyT,
    KeyCode::KeyU,
    KeyCode::KeyV,
    KeyCode::KeyW,
    KeyCode::KeyX,
    KeyCode::KeyY,
    KeyCode::KeyZ,
];

/// The key that writes what `logical` is, if that is a letter of the alphabet, or a plus or a minus
/// (the number pad's, which are on no keyboard elsewhere).
fn writing(logical: &Key) -> Option<KeyCode> {
    let Key::Character(written) = logical else {
        return None;
    };
    let mut characters = written.chars();
    let (first, None) = (characters.next()?, characters.next()) else {
        return None;
    };
    match first.to_ascii_lowercase() {
        '+' => Some(KeyCode::NumpadAdd),
        '-' => Some(KeyCode::NumpadSubtract),
        letter @ 'a'..='z' => Some(LETTERS[letter as usize - 'a' as usize]),
        _ => None,
    }
}

/// The keys held down, and what each was passed on as: let go, it is that again, though Shift or the
/// layout may have changed what it writes since.
#[derive(Default)]
pub(super) struct ByLetter {
    held: HashMap<PhysicalKey, KeyCode>,
}

impl ByLetter {
    /// What a key is passed on as that went down, or `was_down` already and is repeated; none, for
    /// where it is to be what it is by its place, as on a keyboard of another alphabet.
    pub(super) fn pressed(
        &mut self,
        key: PhysicalKey,
        logical: &Key,
        was_down: bool,
    ) -> Option<KeyCode> {
        if let Some(&code) = self.held.get(&key).filter(|_| was_down) {
            return Some(code);
        }
        match writing(logical) {
            Some(code) => {
                self.held.insert(key, code);
                Some(code)
            }
            None => {
                self.held.remove(&key);
                None
            }
        }
    }

    /// What a key let go is passed on as.
    pub(super) fn released(&mut self, key: PhysicalKey) -> Option<KeyCode> {
        self.held.remove(&key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Key {
        Key::Character(text.into())
    }

    const fn at(code: KeyCode) -> PhysicalKey {
        PhysicalKey::Code(code)
    }

    #[test]
    fn a_key_is_the_letter_it_writes_and_by_its_place_where_it_writes_none() {
        let mut keys = ByLetter::default();
        let mut down = |code, text| keys.pressed(at(code), &of(text), false);
        // German: Z and Y change places. French: A is where Q is, and M beside L.
        assert_eq!(down(KeyCode::KeyY, "z"), Some(KeyCode::KeyZ));
        assert_eq!(down(KeyCode::KeyZ, "Y"), Some(KeyCode::KeyY));
        assert_eq!(down(KeyCode::KeyQ, "a"), Some(KeyCode::KeyA));
        assert_eq!(down(KeyCode::Semicolon, "m"), Some(KeyCode::KeyM));
        // Turkish has two keys for an i; French has an & where 1 is, and Russian no z at all.
        assert_eq!(down(KeyCode::Quote, "i"), Some(KeyCode::KeyI));
        assert_eq!(down(KeyCode::KeyI, "ı"), None);
        assert_eq!(down(KeyCode::Digit1, "&"), None);
        assert_eq!(down(KeyCode::KeyZ, "я"), None);
        // A plus has a key of its own in German, and is over the 4 in Turkish.
        assert_eq!(down(KeyCode::BracketRight, "+"), Some(KeyCode::NumpadAdd));
        assert_eq!(down(KeyCode::Digit4, "+"), Some(KeyCode::NumpadAdd));
        assert_eq!(down(KeyCode::Slash, "-"), Some(KeyCode::NumpadSubtract));
        let arrow = Key::Named(winit::keyboard::NamedKey::ArrowUp);
        assert_eq!(keys.pressed(at(KeyCode::ArrowUp), &arrow, false), None);
    }

    #[test]
    fn a_key_let_go_is_what_it_was_when_it_went_down() {
        let mut keys = ByLetter::default();
        let key = at(KeyCode::Equal);
        // Shift is let go first: it writes = now.
        assert_eq!(keys.pressed(key, &of("+"), false), Some(KeyCode::NumpadAdd));
        assert_eq!(keys.pressed(key, &of("="), true), Some(KeyCode::NumpadAdd));
        assert_eq!(keys.released(key), Some(KeyCode::NumpadAdd));
        assert_eq!(keys.released(key), None);
        // And pressed again, it is what it writes now.
        assert_eq!(keys.pressed(key, &of("="), false), None);
    }
}
