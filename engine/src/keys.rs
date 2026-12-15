//! Keys to the bytes a program expects, as xterm sends them. A key is named as a browser names it
//! (`Enter`, `ArrowUp`, `F5`), or is the character it types.

#[derive(Debug, Clone, Copy, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// `ESC [ 1 ; m X` with modifiers, `ESC [ X` without; `ESC O X` when the program asked for it.
fn lettered(letter: char, modifier: u8, application: bool) -> String {
    match (modifier, application) {
        (1, true) => format!("\x1bO{letter}"),
        (1, false) => format!("\x1b[{letter}"),
        _ => format!("\x1b[1;{modifier}{letter}"),
    }
}

/// `ESC [ n ~`, with the modifier when there is one.
fn numbered(number: u8, modifier: u8) -> String {
    match modifier {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{modifier}~"),
    }
}

fn function(key: &str, modifier: u8) -> Option<String> {
    let letter = |letter| Some(lettered(letter, modifier, true));
    let number = |number| Some(numbered(number, modifier));
    match key {
        "F1" => letter('P'),
        "F2" => letter('Q'),
        "F3" => letter('R'),
        "F4" => letter('S'),
        "F5" => number(15),
        "F6" => number(17),
        "F7" => number(18),
        "F8" => number(19),
        "F9" => number(20),
        "F10" => number(21),
        "F11" => number(23),
        "F12" => number(24),
        _ => None,
    }
}

fn named(key: &str, mods: Mods, application: bool) -> Option<String> {
    let Mods { ctrl, alt, shift } = mods;
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let plain = |text: &str| Some(if alt { format!("\x1b{text}") } else { text.to_string() });
    match key {
        // Shift+Enter is a line break inside the program's own editor, not the end of the input.
        "Enter" if shift => Some("\x1b\r".to_string()),
        "Enter" => plain("\r"),
        "Backspace" if ctrl => plain("\x08"),
        "Backspace" => plain("\x7f"),
        "Tab" if shift => Some("\x1b[Z".to_string()),
        "Tab" => plain("\t"),
        "Escape" => plain("\x1b"),
        " " | "Space" if ctrl => plain("\0"),
        " " | "Space" => plain(" "),
        "ArrowUp" => Some(lettered('A', modifier, application)),
        "ArrowDown" => Some(lettered('B', modifier, application)),
        "ArrowRight" => Some(lettered('C', modifier, application)),
        "ArrowLeft" => Some(lettered('D', modifier, application)),
        "Home" => Some(lettered('H', modifier, application)),
        "End" => Some(lettered('F', modifier, application)),
        "Insert" => Some(numbered(2, modifier)),
        "Delete" => Some(numbered(3, modifier)),
        "PageUp" => Some(numbered(5, modifier)),
        "PageDown" => Some(numbered(6, modifier)),
        other => function(other, modifier),
    }
}

/// Ctrl with a character: the control code of that character, when it has one.
fn control(typed: char) -> Option<u8> {
    let upper = typed.to_ascii_uppercase();
    ('@'..='_').contains(&upper).then_some(upper as u8 & 0x1f)
}

/// The bytes for a key press, or nothing for a key that sends none (a modifier alone, for one).
pub fn encode(key: &str, mods: Mods, application: bool) -> Vec<u8> {
    if let Some(sent) = named(key, mods, application) {
        return sent.into_bytes();
    }
    let mut chars = key.chars();
    let (Some(typed), None) = (chars.next(), chars.next()) else {
        return Vec::new(); // `Shift`, `Control`, `Dead`: a name that is not a character types nothing
    };
    match (mods.ctrl, mods.alt) {
        // Ctrl and Alt together is how AltGr arrives on Windows: the character is what was meant.
        (true, false) => control(typed).map_or_else(|| key.as_bytes().to_vec(), |code| vec![code]),
        (false, true) => format!("\x1b{typed}").into_bytes(),
        _ => key.as_bytes().to_vec(),
    }
}
