//! What the person set: the font, the size of the letters, the colours. The application reads
//! the file; what a line of it means, and whether it is accepted, is decided here.
//!
//! A line is `name = value`. Text after `#` at the start of a line or after a space is a comment.
//! Colours are `"#rrggbb"`.

/// What a file of settings asks for. What it does not mention stays as it is.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Config {
    /// A font file: a name in the fonts of the system, or a whole path.
    pub font: Option<String>,
    /// The size of the letters, in pixels before the scale of the screen.
    pub size: Option<u16>,
    pub background: Option<u32>,
    pub foreground: Option<u32>,
    /// The sixteen colours programs name by number.
    pub colours: [Option<u32>; 16],
    /// The program a new terminal starts, and what it is started with.
    pub shell: Option<Vec<String>>,
}

/// The words of a line as a shell would take them: blanks part them, except between quotes.
fn words(text: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted) = (Vec::new(), String::new(), false);
    for ch in text.chars() {
        match ch {
            '"' => quoted = !quoted,
            ch if ch.is_whitespace() && !quoted => words.extend(Some(std::mem::take(&mut word)).filter(|word| !word.is_empty())),
            ch => word.push(ch),
        }
    }
    words.extend(Some(word).filter(|word| !word.is_empty()));
    words
}

fn colour(value: &str) -> Option<u32> {
    let digits = value.strip_prefix('#').filter(|digits| digits.len() == 6 && digits.chars().all(|digit| digit.is_ascii_hexdigit()))?;
    u32::from_str_radix(digits, 16).ok()
}

/// The settings a text asks for, and a line for each thing in it that was not understood.
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let (mut config, mut problems) = (Config::default(), Vec::new());
    for (number, line) in text.lines().enumerate() {
        let line = line.split(" #").next().unwrap_or(line).trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut refuse = |why: &str| problems.push(format!("line {}: {why}", number + 1));
        let Some((name, value)) = line.split_once('=').map(|(name, value)| (name.trim(), value.trim().trim_matches('"'))) else {
            refuse("not `name = value`");
            continue;
        };
        let numbered = name.strip_prefix("color").or(name.strip_prefix("colour")).and_then(|index| index.parse::<usize>().ok()).filter(|index| *index < 16);
        match (name, numbered) {
            // The quotes of this one say where a word ends: they are read, not taken off.
            ("shell", _) => match words(line.split_once('=').map_or("", |(_, raw)| raw)) {
                shell if shell.is_empty() => refuse("the shell is a program, and what it is started with"),
                shell => config.shell = Some(shell),
            },
            ("font", _) if !value.is_empty() => config.font = Some(value.to_string()),
            // The same limits the zoom keeps.
            ("size", _) => match value.parse::<u16>().ok().filter(|size| (8..=40).contains(size)) {
                Some(size) => config.size = Some(size),
                None => refuse("the size is a whole number from 8 to 40"),
            },
            ("background" | "foreground", _) | (_, Some(_)) => match (colour(value), numbered) {
                (None, _) => refuse("a colour is \"#rrggbb\""),
                (Some(colour), Some(index)) => config.colours[index] = Some(colour),
                (Some(colour), None) if name == "background" => config.background = Some(colour),
                (Some(colour), None) => config.foreground = Some(colour),
            },
            _ => refuse("not a setting this terminal has"),
        }
    }
    (config, problems)
}