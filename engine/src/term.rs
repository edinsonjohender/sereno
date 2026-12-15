//! The terminal: bytes from the program in, a grid of cells out.
//!
//! Every decision about where something goes is taken by the proved core: which bytes form a
//! character, what is text and what is a control sequence, where the cursor is, which cells an
//! erase touches, where a line of history lives. This file holds the cells and the lookup tables.

use crate::grid::{Cell, Color, Grid, Line};
use sereno_core::cursor::{self, Screen};
use sereno_core::errors::Error;
use sereno_core::{history, params, parser, utf8};
use unicode_width::UnicodeWidthChar;

const HISTORY: u32 = 10_000;
const COMMAND_LIMIT: usize = 4096;

#[derive(Default)]
pub struct Modes {
    pub cursor_hidden: bool,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    /// What the program wants to hear of the mouse: 0 nothing, 1000 buttons, 1002 also drags, 1003 every move.
    pub mouse: u16,
    /// Whether it wants it in the only form this terminal speaks (ESC [ < button ; column ; row M).
    pub mouse_sgr: bool,
}

pub struct Terminal {
    pub screen: Screen,
    pub grid: Grid,
    /// The primary screen and its cursor, while the alternate one is shown.
    primary: Option<(Grid, Screen)>,
    pub(crate) pen: Cell,
    saved: (u16, u16, Cell),
    decoder: utf8::Decoder,
    state: u8,
    pub(crate) args: [u32; 16],
    pub(crate) count: u8,
    current: u32,
    typed: bool,
    pub(crate) marks: Vec<u8>,
    command: String,
    ring: history::Ring,
    old: Vec<Line>,
    /// For each line of the history, whether it goes on in the next.
    old_wrapped: Vec<bool>,
    /// How many lines have left by the top since the terminal started: the number of the line
    /// the first row of the screen is on.
    pub pushed: u64,
    /// How many lines back the window looks.
    pub offset: u32,
    pub modes: Modes,
    pub title: Option<String>,
    /// A file the program asked to have shown beside the terminal, until it is taken.
    pub wanted: Option<String>,
    /// What the terminal answers to the program: cursor position reports and the like.
    pub replies: Vec<u8>,
}

impl Terminal {
    /// `None` when the size is one the core does not accept.
    pub fn new(rows: u16, cols: u16) -> Option<Terminal> {
        Some(Terminal {
            screen: cursor::fresh(rows, cols).ok()?,
            grid: Grid::new(rows, cols),
            primary: None,
            pen: Cell::blank(Color::Default),
            saved: (1, 1, Cell::blank(Color::Default)),
            decoder: utf8::Decoder::new(0, 0, 128, 191)?,
            state: 0,
            args: [0; 16],
            count: 0,
            current: 0,
            typed: false,
            marks: Vec::new(),
            command: String::new(),
            ring: history::empty(HISTORY).ok()?,
            old: Vec::new(),
            old_wrapped: Vec::new(),
            pushed: 0,
            offset: 0,
            modes: Modes::default(),
            title: None,
            wanted: None,
            replies: Vec::new(),
        })
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.byte(byte);
        }
    }

    fn byte(&mut self, byte: u8) {
        // An invalid sequence is answered with kind 3: decode the same byte again. The contract of
        // `utf8.step` says the decoder is idle after that and an idle decoder never answers 3.
        for _ in 0..2 {
            let Ok((after, kind, scalar)) = utf8::step(self.decoder, byte) else { return };
            self.decoder = after;
            match kind {
                1 => self.scalar(scalar),
                2 => self.scalar(0xFFFD),
                3 => {
                    self.scalar(0xFFFD);
                    continue;
                }
                _ => {}
            }
            return;
        }
    }

    fn scalar(&mut self, c: u32) {
        let Ok((next, action)) = parser::advance(self.state, c) else { return };
        self.state = next;
        match action {
            1 => self.print(c),
            2 => self.execute(c),
            3 => self.clear(),
            4 if self.marks.len() < 4 => self.marks.push(c as u8),
            5 => self.param(c),
            6 => self.escape(c),
            7 => self.control(c),
            8 => self.command.clear(),
            9 if self.command.len() < COMMAND_LIMIT => self.command.extend(char::from_u32(c)),
            10 => self.command_end(),
            _ => {}
        }
    }

    pub(crate) fn go(&mut self, moved: Result<Screen, Error>) {
        if let Ok(screen) = moved {
            self.screen = screen;
        }
    }

    fn print(&mut self, c: u32) {
        let ch = char::from_u32(c).unwrap_or('\u{FFFD}');
        let width = ch.width().unwrap_or(0) as u16;
        let Ok((after, wrapped, scroll, row, col)) = cursor::place(self.screen, width) else { return };
        if scroll {
            self.scroll_up(1);
        }
        if let (true, Some(above)) = (wrapped, row.checked_sub(1)) {
            // The text ran past the last column: the row it left goes on in this one.
            self.grid.wrapped[usize::from(above)] = true;
        }
        self.screen = after;
        self.grid.put(row, col, Cell { ch, ..self.pen }, width);
    }

    fn execute(&mut self, c: u32) {
        match c {
            8 => self.go(cursor::back(self.screen, 1)),
            9 => self.go(cursor::tab(self.screen)),
            10..=12 => self.line_feed(),
            13 => self.go(cursor::carriage_return(self.screen)),
            _ => {}
        }
    }

    pub(crate) fn line_feed(&mut self) {
        let Ok((after, scroll)) = cursor::line_feed(self.screen) else { return };
        if scroll {
            self.scroll_up(1);
        }
        self.screen = after;
    }

    pub(crate) fn reverse_index(&mut self) {
        let Ok((after, scroll)) = cursor::reverse_index(self.screen) else { return };
        if scroll {
            self.grid.scroll_down(after.top(), after.bottom(), 1, self.pen.bg);
        }
        self.screen = after;
    }

    /// Scrolls the region up. Lines that leave the top of the primary screen become history.
    pub(crate) fn scroll_up(&mut self, count: u16) {
        let gone = self.grid.scroll_up(self.screen.top(), self.screen.bottom(), count, self.pen.bg);
        if self.screen.top() == 0 && self.primary.is_none() {
            gone.into_iter().for_each(|(line, wrapped)| self.remember(line, wrapped));
        }
    }

    fn remember(&mut self, line: Line, wrapped: bool) {
        let Ok((after, slot)) = history::push(self.ring) else { return };
        self.ring = after;
        self.pushed += 1;
        match (self.old.get_mut(slot as usize), self.old_wrapped.get_mut(slot as usize)) {
            (Some(place), Some(goes_on)) => (*place, *goes_on) = (line, wrapped),
            _ => {
                self.old.push(line);
                self.old_wrapped.push(wrapped);
            }
        }
    }

    fn clear(&mut self) {
        (self.args, self.count, self.current, self.typed) = ([0; 16], 0, 0, false);
        self.marks.clear();
    }

    fn param(&mut self, c: u32) {
        match c {
            48..=57 => {
                self.current = params::digit(self.current, (c - 48) as u8).unwrap_or(self.current);
                self.typed = true;
            }
            _ => self.store(),
        }
    }

    /// Closes the number being read. Where it goes, and whether it still fits, is the core's answer.
    pub(crate) fn store(&mut self) {
        let Ok((index, stored, after)) = params::slot(self.count) else { return };
        if stored {
            self.args[index as usize] = self.current;
        }
        (self.count, self.current, self.typed) = (after, 0, false);
    }

    pub(crate) fn finish_params(&mut self) {
        if self.typed || self.count > 0 {
            self.store();
        }
    }

    /// The number at `index`, 0 when the program sent none.
    pub(crate) fn arg(&self, index: usize) -> u16 {
        self.args.get(index).map_or(0, |&value| u16::try_from(value).unwrap_or(u16::MAX))
    }

    fn command_end(&mut self) {
        let command = std::mem::take(&mut self.command);
        if let Some((kind, text)) = command.split_once(';') {
            if kind == "0" || kind == "2" {
                self.title = Some(text.to_string());
            }
            // This terminal's own: `7770;read;` and a file, to read it beside the terminal.
            if kind == "7770" {
                self.wanted = text.strip_prefix("read;").filter(|file| !file.is_empty()).map(str::to_string);
            }
        }
        self.clear();
    }

    pub(crate) fn save_cursor(&mut self) {
        self.saved = (self.screen.row() + 1, self.screen.col() + 1, self.pen);
    }

    pub(crate) fn restore_cursor(&mut self) {
        let (line, column, pen) = self.saved;
        self.go(cursor::to(self.screen, line, column));
        self.pen = pen;
    }

    pub(crate) fn alternate(&mut self, on: bool) {
        match (on, self.primary.take()) {
            (true, None) => {
                let blank = Grid::new(self.screen.rows(), self.screen.cols());
                self.primary = Some((std::mem::replace(&mut self.grid, blank), self.screen));
                self.go(cursor::region(self.screen, 0, 0));
            }
            (false, Some((grid, screen))) => (self.grid, self.screen) = (grid, screen),
            (_, kept) => self.primary = kept,
        }
    }

    /// Whether the alternate screen is shown: a full-screen program, with no history of its own.
    pub fn is_alternate(&self) -> bool {
        self.primary.is_some()
    }

    pub(crate) fn forget_history(&mut self) {
        if let Ok(ring) = history::empty(HISTORY) {
            (self.ring, self.offset) = (ring, 0);
            self.old.clear();
            self.old_wrapped.clear();
        }
    }

    pub(crate) fn reset(&mut self) {
        if let Some(fresh) = Terminal::new(self.screen.rows(), self.screen.cols()) {
            *self = fresh;
        }
    }

    /// The lines of the history, the oldest first, each with whether it goes on in the next.
    fn remembered(&self) -> Vec<(Line, bool)> {
        let rows = u32::from(self.screen.rows());
        let mut kept = 0u32;
        while history::visible(self.ring, kept + 1, rows, 0).is_ok_and(|(old, _)| old) {
            kept += 1;
        }
        let slot = |back: u32| history::visible(self.ring, back, rows, 0).and_then(|(_, index)| history::at(self.ring, index)).ok();
        let line = |slot: u32| Some((self.old.get(slot as usize)?.clone(), *self.old_wrapped.get(slot as usize)?));
        (1..=kept).rev().filter_map(|back| line(slot(back)?)).collect()
    }

    /// A new size for the screen with a history: lines too long for the new width go on in the
    /// rows below, and lines that were cut come back together when there is room.
    fn reflow(&mut self, rows: u16, cols: u16) {
        let mut lines = self.remembered();
        let (above, row) = (lines.len(), usize::from(self.screen.row()));
        // The blank rows under the cursor are not text: they do not push anything into the history.
        let blank = Cell::blank(Color::Default);
        let written = |line: &Line| line.iter().any(|cell| *cell != blank);
        let last = (0..self.grid.lines.len()).rev().find(|&at| at <= row || written(&self.grid.lines[at])).unwrap_or(row);
        lines.extend(self.grid.lines.iter().cloned().zip(self.grid.wrapped.iter().copied()).take(last + 1));
        let (flowed, at) = crate::flow::flow(&lines, (above + row, self.screen.col()), cols);
        let total = u32::try_from(flowed.len().max(1)).unwrap_or(u32::MAX);
        let start = sereno_core::reflow::window(total, rows, u32::try_from(at.0).unwrap_or(0)).unwrap_or(0) as usize;
        let Ok(ring) = history::empty(HISTORY) else { return };
        self.ring = ring;
        self.old.clear();
        self.old_wrapped.clear();
        // The lines keep their numbers as far as they can: the oldest one kept has the number it had.
        self.pushed = self.pushed.saturating_sub(above as u64);
        let mut flowed = flowed.into_iter();
        flowed.by_ref().take(start).for_each(|(line, wrapped)| self.remember(line, wrapped));
        self.grid = Grid::new(rows, cols);
        for (row, (line, wrapped)) in flowed.take(usize::from(rows)).enumerate() {
            (self.grid.lines[row], self.grid.wrapped[row]) = (line, wrapped);
        }
        self.go(cursor::resize(self.screen, rows, cols));
        self.go(cursor::to(self.screen, (at.0.saturating_sub(start)) as u16 + 1, at.1 + 1));
        self.offset = 0;
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if cursor::fresh(rows, cols).is_err() {
            return;
        }
        if self.primary.is_none() {
            return self.reflow(rows, cols);
        }
        // The line the cursor is on stays visible: the lines above it leave by the top.
        let excess = (self.screen.row() + 1).saturating_sub(rows);
        if excess > 0 {
            let gone = self.grid.scroll_up(0, self.screen.rows() - 1, excess, Color::Default);
            if self.primary.is_none() {
                gone.into_iter().for_each(|(line, wrapped)| self.remember(line, wrapped));
            }
            self.go(cursor::to(self.screen, self.screen.row() - excess + 1, self.screen.col() + 1));
        }
        self.go(cursor::resize(self.screen, rows, cols));
        self.grid.resize(rows, cols);
        if let Some((grid, screen)) = &mut self.primary {
            grid.resize(rows, cols);
            *screen = cursor::resize(*screen, rows, cols).unwrap_or(self.screen);
        }
        self.offset = 0;
    }

    /// Moves the window over the history. `back` is towards older lines.
    pub fn scroll_view(&mut self, lines: u32, back: bool) {
        self.offset = history::scroll(self.ring, self.offset, lines.min(1_000_000), back).unwrap_or(0);
    }

    /// The line a row of the window shows: a line of history when the window looks back.
    pub fn view(&self, row: u16) -> Option<&Line> {
        let (old, index) = history::visible(self.ring, self.offset, u32::from(self.screen.rows()), u32::from(row)).ok()?;
        if old {
            self.old.get(history::at(self.ring, index).ok()? as usize)
        } else {
            self.grid.lines.get(index as usize)
        }
    }

    /// A line by its number, counted from the first the terminal showed: one of the screen, or
    /// one of the history while the history still has it.
    pub fn line(&self, line: u64) -> Option<&Line> {
        match line.checked_sub(self.pushed) {
            Some(row) => self.grid.lines.get(usize::try_from(row).ok()?),
            None => {
                let back = u32::try_from(self.pushed - line).ok()?;
                let (old, index) = history::visible(self.ring, back, u32::from(self.screen.rows()), 0).ok()?;
                old.then(|| self.old.get(history::at(self.ring, index).ok()? as usize)).flatten()
            }
        }
    }

    /// What is on the window, as text.
    pub fn text(&self) -> Vec<String> {
        let rows = (0..self.screen.rows()).filter_map(|row| self.view(row));
        rows.map(|line| line.iter().filter(|cell| cell.flags & crate::grid::CONTINUATION == 0).map(|cell| cell.ch).collect::<String>())
            .map(|text| text.trim_end().to_string())
            .collect()
    }
}
