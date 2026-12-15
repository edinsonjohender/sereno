//! One terminal as the application sees it: intentions in, bytes and frames out.
//!
//! The interface reports what happened, in its own terms (this key, this many pixels, the pointer
//! here), and never what it means. What it means is decided here, with the proved core.

use crate::grid::{Cell, Color, Line, CONTINUATION};
use crate::keys::{self, Mods};
use crate::term::Terminal;
use serde::{Deserialize, Serialize};
use sereno_core::{color, finding, layout, roster, selection};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PointerAction {
    Press,
    /// The button went down again at once, on the same place: a double click.
    Twice,
    Release,
    Move,
}

/// Something the person did, as the interface saw it.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Intent {
    /// A key went down. `key` is its name (`Enter`, `ArrowUp`) or the character it types.
    Key {
        key: String,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        shift: bool,
    },
    /// Text from the clipboard, answering a `Reaction` that asked for it.
    Paste { text: String },
    /// The wheel turned by that many lines; positive is away from the person.
    Wheel { lines: i32 },
    /// A mouse button (0 left, 1 middle, 2 right) or a move, in pixels from the corner of the cells.
    Pointer { action: PointerAction, button: u8, x: u32, y: u32 },
    /// The room there is for cells, and the size of one, in pixels.
    Viewport { width: u32, height: u32, cell_width: u32, cell_height: u32 },
    Focus { focused: bool },
    /// The Shift or the Control key went down or came up. With Shift down the pointer picks text
    /// even in a program that asked for the mouse; with Control down it opens the file it is on.
    Held {
        shift: bool,
        #[serde(default)]
        ctrl: bool,
    },
    /// From an interface that draws its own window: the whole window and the size of a cell, in
    /// pixels, and the pointer anywhere on it. The workspace turns these into the two above.
    Surface { width: u32, height: u32, cell_width: u32, cell_height: u32, maximized: bool },
    Mouse { action: PointerAction, button: u8, x: u32, y: u32 },
    /// The window is being closed.
    Quit,
    /// The tabs: these are for the workspace, a session does nothing with them.
    NewTab,
    CloseTab { id: u32 },
    ActivateTab { id: u32 },
}

/// What the application has to do after an intention. It decides none of it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reaction {
    /// Bytes for the program.
    pub send: Vec<u8>,
    /// The new size of the screen, for the pseudo-terminal.
    pub resize: Option<(u16, u16)>,
    /// Read the clipboard and come back with `Intent::Paste`.
    pub paste: bool,
    /// Put this text on the clipboard.
    pub copy: Option<String>,
}

/// What the interface shows around the cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub title: Option<String>,
    pub rows: u16,
    pub cols: u16,
    /// How many lines back the window looks; 0 is the present.
    pub scrolled: u32,
    /// A full-screen program is running.
    pub alternate: bool,
    /// What is being looked for, and which match of how many is in front, while a search is open.
    pub finding: Option<String>,
}

/// A search through everything the terminal still has. A match is a line and the columns it
/// takes, both counted; they are in the order of the text, the oldest first.
#[derive(Default)]
struct Search {
    query: String,
    hits: Vec<(u64, u16, u16)>,
    current: u32,
}

pub struct Session {
    pub terminal: Terminal,
    /// What the interface was last sent, to send only what changed.
    shown: Vec<Line>,
    shown_cursor: Option<(u16, u16)>,
    cell: (u32, u32),
    pointer: (u16, u16),
    held: Option<u8>,
    /// Where the button went down on the cells, while it is held: a line and a column.
    anchor: Option<(u64, u16)>,
    /// The text that is picked: where it began and where the pointer took it.
    picked: Option<((u64, u16), (u64, u16))>,
    search: Option<Search>,
    shift: bool,
}

/// The most lines one selection is copied from.
const MOST_COPIED: u64 = 20_000;
/// The most the proved core takes as a count of lines.
const MOST_LINES: u64 = 1_000_000_000_000_000;

/// Bytes per cell in a frame: character (4), foreground (4), background (4), flags (1), padding (3).
pub const CELL_BYTES: usize = 16;
/// Bytes before the rows: version, flags, rows, columns, cursor row, cursor column, rows that follow.
pub const HEADER_BYTES: usize = 12;

const THEME: u32 = 0x0100_0000;
const EXACT: u32 = 0x0200_0000;

/// A colour as the interface receives it: 0 for the theme's default, `THEME | n` for one of the
/// theme's sixteen, `EXACT | rgb` for a colour that is the same in every theme.
fn colour(color: Color) -> u32 {
    let exact = |red: u8, green: u8, blue: u8| EXACT | (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
    match color {
        Color::Default => 0,
        Color::Rgb(red, green, blue) => exact(red, green, blue),
        // The core refuses the first sixteen: they are the theme's, not arithmetic.
        Color::Indexed(index) => color::indexed(index).map_or(THEME | u32::from(index), |(red, green, blue)| exact(red, green, blue)),
    }
}

fn encode(cell: &Cell, out: &mut Vec<u8>) {
    out.extend_from_slice(&(cell.ch as u32).to_le_bytes());
    out.extend_from_slice(&colour(cell.fg).to_le_bytes());
    out.extend_from_slice(&colour(cell.bg).to_le_bytes());
    out.extend_from_slice(&[cell.flags, 0, 0, 0]);
}

impl Session {
    pub fn new(rows: u16, cols: u16) -> Option<Session> {
        Some(Session { terminal: Terminal::new(rows, cols)?, shown: Vec::new(), shown_cursor: None, cell: (0, 0), pointer: (1, 1), held: None, anchor: None, picked: None, search: None, shift: false })
    }

    /// What the program wrote. Returns what the terminal answers to it.
    pub fn output(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.terminal.feed(bytes);
        std::mem::take(&mut self.terminal.replies)
    }

    pub fn status(&self) -> Status {
        let screen = self.terminal.screen;
        Status {
            title: self.terminal.title.clone(),
            rows: screen.rows(),
            cols: screen.cols(),
            scrolled: self.terminal.offset,
            alternate: self.terminal.is_alternate(),
            finding: self.search.as_ref().map(|search| match (search.query.is_empty(), search.hits.len()) {
                (true, _) => "find: _".to_string(),
                (false, 0) => format!("find: {}_   no matches", search.query),
                (false, count) => format!("find: {}_   {} of {count}", search.query, search.current + 1),
            }),
        }
    }

    pub fn intent(&mut self, intent: Intent) -> Reaction {
        let mut reaction = Reaction::default();
        match intent {
            Intent::Key { key, ctrl, alt, shift } => self.key(&key, Mods { ctrl, alt, shift }, &mut reaction),
            Intent::Paste { text } => {
                reaction.send = self.pasted(&text);
                self.terminal.scroll_view(u32::MAX, false);
            }
            Intent::Wheel { lines } => reaction.send = self.wheel(lines),
            Intent::Pointer { action, button, x, y } => self.pointed(action, button, (x, y), &mut reaction),
            Intent::Viewport { width, height, cell_width, cell_height } => {
                self.cell = (cell_width, cell_height);
                reaction.resize = self.fitted(width, height);
            }
            Intent::Focus { focused } if self.terminal.modes.focus_events => {
                reaction.send = if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() };
            }
            Intent::Held { shift, .. } => self.shift = shift,
            Intent::Focus { .. } | Intent::Surface { .. } | Intent::Mouse { .. } | Intent::Quit | Intent::NewTab | Intent::CloseTab { .. } | Intent::ActivateTab { .. } => {}
        }
        reaction
    }

    /// The screen that fits in that many pixels, when it is not the one there is.
    fn fitted(&mut self, width: u32, height: u32) -> Option<(u16, u16)> {
        let (cell_width, cell_height) = self.cell;
        let rows = layout::fit(height, cell_height, 1).ok()?;
        let cols = layout::fit(width, cell_width, 2).ok()?;
        let screen = self.terminal.screen;
        ((rows, cols) != (screen.rows(), screen.cols())).then(|| {
            // The text moves when the screen changes size: what was picked is let go.
            (self.anchor, self.picked, self.search) = (None, None, None);
            self.terminal.resize(rows, cols);
            (rows, cols)
        })
    }

    /// Every match of `query` in the lines the terminal still has, whatever the case of the letters.
    fn hits(&self, query: &str) -> Vec<(u64, u16, u16)> {
        let lower = |ch: char| ch.to_lowercase().next().unwrap_or(ch);
        let needle: Vec<char> = query.chars().map(lower).collect();
        let mut hits = Vec::new();
        let mut first = self.terminal.pushed;
        while first > 0 && self.terminal.line(first - 1).is_some() {
            first -= 1;
        }
        for line in first..self.terminal.pushed + u64::from(self.terminal.screen.rows()) {
            let Some(cells) = self.terminal.line(line) else { continue };
            let text: Vec<(char, u16)> = cells.iter().zip(0u16..).filter(|(cell, _)| cell.flags & CONTINUATION == 0).map(|(cell, col)| (lower(cell.ch), col)).collect();
            for found in text.windows(needle.len().max(1)).filter(|found| !needle.is_empty() && found.iter().map(|(ch, _)| ch).eq(needle.iter())) {
                hits.push((line, found[0].1, found[found.len() - 1].1));
            }
        }
        hits
    }

    /// Moves the window so that the match in front is in the middle of it.
    fn show(&mut self) {
        let Some((line, ..)) = self.search.as_ref().and_then(|search| search.hits.get(search.current as usize).copied()) else { return };
        let back = finding::centred(line, self.terminal.pushed.min(MOST_LINES), self.terminal.screen.rows()).unwrap_or(0);
        self.terminal.scroll_view(u32::MAX, false);
        self.terminal.scroll_view(u32::try_from(back).unwrap_or(u32::MAX), true);
    }

    /// A key while a search is open: it writes what is looked for, or goes from match to match.
    /// Nothing reaches the program.
    fn find(&mut self, key: &str, mods: Mods) {
        let Some(search) = self.search.as_mut() else { return };
        let count = search.hits.len() as u32;
        match key {
            "Escape" => return self.search = None,
            "f" | "F" if mods.ctrl && mods.shift => return self.search = None,
            // Enter goes back in time, to the match before; with Shift, forwards.
            "Enter" => search.current = finding::step(search.current, count, mods.shift).unwrap_or(0),
            _ => {
                let mut chars = key.chars();
                let typed = if key == "Space" { Some(' ') } else { chars.next().filter(|_| chars.next().is_none() && !mods.ctrl) };
                let length = search.query.chars().count().min(32) as u16;
                match typed {
                    _ if key == "Backspace" => drop(search.query.pop()),
                    Some(typed) if matches!(roster::accepts(length, u32::from(typed)), Ok(true)) => search.query.push(typed),
                    _ => return,
                }
                let query = search.query.clone();
                let hits = self.hits(&query);
                // The match nearest to the present is the first one shown.
                let current = hits.len().saturating_sub(1) as u32;
                self.search = Some(Search { query, hits, current });
            }
        }
        self.show();
    }

    /// The columns of a row of the window that are marked, both counted, and how: 1 for text
    /// that is picked, 2 for a match of the search, 3 for the match in front.
    pub fn marks(&self, row: u16) -> Vec<(u16, u16, u8)> {
        let mut marks: Vec<(u16, u16, u8)> = self.selected(row).map(|(from, to)| (from, to, 1)).into_iter().collect();
        let (Some(search), Ok(line)) = (&self.search, selection::line_of(self.terminal.pushed.min(MOST_LINES), self.terminal.offset, row)) else { return marks };
        let from = search.hits.partition_point(|hit| hit.0 < line);
        let on_line = search.hits.iter().enumerate().skip(from).take_while(|(_, hit)| hit.0 == line);
        marks.extend(on_line.map(|(index, hit)| (hit.1, hit.2, if index as u32 == search.current { 3 } else { 2 })));
        marks
    }

    fn key(&mut self, key: &str, mods: Mods, reaction: &mut Reaction) {
        if self.search.is_some() {
            return self.find(key, mods);
        }
        let page = u32::from(self.terminal.screen.rows());
        match key {
            "f" | "F" if mods.ctrl && mods.shift => self.search = Some(Search::default()),
            "PageUp" if mods.shift => self.terminal.scroll_view(page, true),
            "PageDown" if mods.shift => self.terminal.scroll_view(page, false),
            "Insert" if mods.shift => reaction.paste = true,
            "v" | "V" if mods.ctrl && mods.shift => reaction.paste = true,
            // With text picked, Ctrl+C copies it; without, it is the program's, to interrupt.
            "c" | "C" if mods.ctrl && (mods.shift || self.picked.is_some()) => reaction.copy = self.take_copy(),
            _ => {
                reaction.send = keys::encode(key, mods, self.terminal.modes.application_cursor);
                if !reaction.send.is_empty() {
                    self.picked = None;
                    // Typing brings the window back to the present.
                    self.terminal.scroll_view(u32::MAX, false);
                }
            }
        }
    }

    fn pasted(&self, text: &str) -> Vec<u8> {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        match self.terminal.modes.bracketed_paste {
            true => format!("\x1b[200~{text}\x1b[201~").into_bytes(),
            false => text.into_bytes(),
        }
    }

    /// Whether the program asked to be told about the mouse, in the form this terminal speaks.
    fn reports_mouse(&self) -> bool {
        self.terminal.modes.mouse != 0 && self.terminal.modes.mouse_sgr
    }

    fn report(&self, button: u8, pressed: bool) -> Vec<u8> {
        let (column, row) = self.pointer;
        format!("\x1b[<{button};{column};{row}{}", if pressed { 'M' } else { 'm' }).into_bytes()
    }

    /// The wheel belongs to the program when it asked for the mouse; on the alternate screen it
    /// is the arrow keys; otherwise it moves the window over the history.
    fn wheel(&mut self, lines: i32) -> Vec<u8> {
        let (count, up) = (lines.unsigned_abs().min(20), lines > 0);
        let repeated = |bytes: Vec<u8>| bytes.repeat(count as usize);
        if self.reports_mouse() {
            repeated(self.report(if up { 64 } else { 65 }, true))
        } else if self.terminal.is_alternate() {
            let key = if up { "ArrowUp" } else { "ArrowDown" };
            repeated(keys::encode(key, Mods::default(), self.terminal.modes.application_cursor))
        } else {
            self.terminal.scroll_view(count, up);
            Vec::new()
        }
    }

    fn pointed(&mut self, action: PointerAction, button: u8, at: (u32, u32), reaction: &mut Reaction) {
        let screen = self.terminal.screen;
        // Before the interface has said how big a cell is, the core refuses: there is no cell to name.
        let (Ok(column), Ok(row)) = (layout::cell_at(at.0, self.cell.0, screen.cols()), layout::cell_at(at.1, self.cell.1, screen.rows())) else {
            return;
        };
        let moved = std::mem::replace(&mut self.pointer, (column, row)) != (column, row);
        // With Shift down the pointer is the terminal's, whatever the program asked for.
        let reports = self.reports_mouse() && !self.shift;
        // To a program a double click is two presses.
        let (twice, action) = (action == PointerAction::Twice, if action == PointerAction::Twice { PointerAction::Press } else { action });
        match (action, self.terminal.modes.mouse, self.held) {
            (PointerAction::Press, _, _) if reports && button <= 2 => {
                self.held = Some(button);
                // The press is the program's: what was picked is let go.
                self.picked = None;
                reaction.send = self.report(button, true);
            }
            (PointerAction::Release, _, _) if reports && button <= 2 => {
                self.held = None;
                reaction.send = self.report(button, false);
            }
            // The right button copies what is picked, and pastes when nothing is.
            (PointerAction::Press, _, _) if button == 2 => match self.take_copy() {
                Some(text) => reaction.copy = Some(text),
                None => reaction.paste = true,
            },
            (PointerAction::Press, _, _) if button == 0 && twice => (self.anchor, self.picked) = (None, self.place().and_then(|at| self.word(at))),
            (PointerAction::Press, _, _) if button == 0 => (self.anchor, self.picked) = (self.place(), None),
            (PointerAction::Release, _, _) if button == 0 => self.anchor = None,
            (PointerAction::Move, _, _) if !reports => {
                if let (Some(anchor), Some(head)) = (self.anchor, self.place()) {
                    // A press that does not leave its cell picks nothing.
                    self.picked = (head != anchor || self.picked.is_some()).then_some((anchor, head));
                }
            }
            (PointerAction::Move, 1002 | 1003, Some(held)) if reports && moved => reaction.send = self.report(32 + held, true),
            (PointerAction::Move, 1003, None) if reports && moved => reaction.send = self.report(35, true),
            _ => {}
        }
    }

    /// The line and the column the pointer is on.
    fn place(&self) -> Option<(u64, u16)> {
        let (column, row) = self.pointer;
        let line = selection::line_of(self.terminal.pushed.min(MOST_LINES), self.terminal.offset, row.checked_sub(1)?).ok()?;
        Some((line, column.checked_sub(1)?))
    }

    /// The word at a place: the run of characters of the same kind around it, on its line.
    fn word(&self, at: (u64, u16)) -> Option<((u64, u16), (u64, u16))> {
        let cells = self.terminal.line(at.0)?;
        // The second half of a wide character is the character it belongs to.
        let shown = |col: u16| cells.get(usize::from(col)).map(|cell| if cell.flags & CONTINUATION != 0 && col > 0 { cells[usize::from(col) - 1].ch } else { cell.ch });
        let kind = |col: u16| shown(col).and_then(|ch| selection::kind(u32::from(ch)).ok());
        let mine = kind(at.1)?;
        let (mut from, mut to) = (at.1, at.1);
        while from > 0 && kind(from - 1) == Some(mine) {
            from -= 1;
        }
        while to < u16::MAX && kind(to + 1) == Some(mine) {
            to += 1;
        }
        Some(((at.0, from), (at.0, to)))
    }

    /// The word under a point of the cells, in pixels from their corner, as text.
    pub fn word_at(&self, at: (u32, u32)) -> Option<String> {
        let screen = self.terminal.screen;
        let (column, row) = (layout::cell_at(at.0, self.cell.0, screen.cols()).ok()?, layout::cell_at(at.1, self.cell.1, screen.rows()).ok()?);
        let line = selection::line_of(self.terminal.pushed.min(MOST_LINES), self.terminal.offset, row.checked_sub(1)?).ok()?;
        let ((_, from), (_, to)) = self.word((line, column.checked_sub(1)?))?;
        let cells = self.terminal.line(line)?;
        Some(cells.iter().take(usize::from(to) + 1).skip(usize::from(from)).filter(|cell| cell.flags & CONTINUATION == 0).map(|cell| cell.ch).collect())
    }

    /// The two ends of what is picked, the earlier first, on columns the screen has.
    fn ends(&self) -> Option<(u64, u16, u64, u16)> {
        let (from, to) = self.picked?;
        let last = self.terminal.screen.cols().checked_sub(1)?;
        selection::ordered(from.0, from.1.min(last), to.0, to.1.min(last)).ok()
    }

    /// The columns picked on a row of the window, both counted, when any are.
    pub fn selected(&self, row: u16) -> Option<(u16, u16)> {
        let (first_line, first_col, last_line, last_col) = self.ends()?;
        let line = selection::line_of(self.terminal.pushed.min(MOST_LINES), self.terminal.offset, row).ok()?;
        let (any, from, to) = selection::columns(line, first_line, first_col, last_line, last_col, self.terminal.screen.cols()).ok()?;
        any.then_some((from, to))
    }

    /// What is picked, as text: a line of text for each line, without the blanks at its end.
    pub fn copied(&self) -> Option<String> {
        let (first_line, first_col, last_line, last_col) = self.ends()?;
        let mut lines = Vec::new();
        for line in first_line..=last_line.min(first_line + MOST_COPIED) {
            let (_, from, to) = selection::columns(line, first_line, first_col, last_line, last_col, self.terminal.screen.cols()).ok()?;
            let cells = self.terminal.line(line).map(|cells| cells.iter().take(usize::from(to) + 1).skip(usize::from(from)));
            let text: String = cells.into_iter().flatten().filter(|cell| cell.flags & CONTINUATION == 0).map(|cell| cell.ch).collect();
            lines.push(text.trim_end().to_string());
        }
        Some(lines.join("\r\n")).filter(|text| !text.is_empty())
    }

    /// The text to copy, letting go of what was picked.
    fn take_copy(&mut self) -> Option<String> {
        let text = self.copied();
        self.picked = None;
        text
    }

    /// The row the window shows at `row`, cut or filled to the width of the screen.
    fn line(&self, row: u16) -> Line {
        let cols = usize::from(self.terminal.screen.cols());
        let mut line: Line = self.terminal.view(row).map(|line| line.iter().copied().take(cols).collect()).unwrap_or_default();
        line.resize(cols, Cell::blank(Color::Default));
        line
    }

    /// What changed on the window since the last frame, or everything when `whole`.
    /// `None` when there is nothing to send.
    pub fn frame(&mut self, whole: bool) -> Option<Vec<u8>> {
        let screen = self.terminal.screen;
        let visible = self.terminal.offset == 0 && !self.terminal.modes.cursor_hidden;
        let cursor = visible.then_some((screen.row(), screen.col()));
        let lines: Vec<Line> = (0..screen.rows()).map(|row| self.line(row)).collect();
        let resized = lines.len() != self.shown.len() || lines.first().map(Vec::len) != self.shown.first().map(Vec::len);
        let moved = cursor != self.shown_cursor;
        // The interface draws the cursor over a cell: the row it left and the row it is on are sent again.
        let touched = |row: u16| moved && [cursor, self.shown_cursor].iter().flatten().any(|(at, _)| *at == row);
        let dirty: Vec<u16> =
            (0..screen.rows()).filter(|&row| whole || resized || touched(row) || self.shown.get(usize::from(row)) != lines.get(usize::from(row))).collect();
        if dirty.is_empty() && !moved {
            return None;
        }
        let mut out = Vec::with_capacity(HEADER_BYTES + dirty.len() * (2 + lines.first().map_or(0, Vec::len) * CELL_BYTES));
        let (cursor_row, cursor_col) = cursor.unwrap_or((0, 0));
        out.extend_from_slice(&[1, u8::from(visible) | (u8::from(whole || resized) << 1)]);
        for number in [screen.rows(), screen.cols(), cursor_row, cursor_col, dirty.len() as u16] {
            out.extend_from_slice(&number.to_le_bytes());
        }
        for row in dirty {
            out.extend_from_slice(&row.to_le_bytes());
            lines[usize::from(row)].iter().for_each(|cell| encode(cell, &mut out));
        }
        (self.shown, self.shown_cursor) = (lines, cursor);
        Some(out)
    }
}
