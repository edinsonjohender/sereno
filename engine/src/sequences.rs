//! The lookup tables: which final character means which operation. Nothing is computed here;
//! each entry hands the numbers the program sent to the proved core and applies its answer.

use crate::grid::{Color, BOLD, DIM, INVERSE, ITALIC, STRIKE, UNDERLINE};
use crate::term::Terminal;
use sereno_core::{cursor, edit};

impl Terminal {
    /// `ESC` followed by one character.
    pub(crate) fn escape(&mut self, c: u32) {
        if !self.marks.is_empty() {
            return; // character sets and the like: nothing to do in a UTF-8 terminal
        }
        match char::from_u32(c) {
            Some('D') => self.line_feed(),
            Some('E') => {
                self.go(cursor::carriage_return(self.screen));
                self.line_feed();
            }
            Some('M') => self.reverse_index(),
            Some('7') => self.save_cursor(),
            Some('8') => self.restore_cursor(),
            Some('c') => self.reset(),
            _ => {}
        }
    }

    /// `ESC [`, numbers, and a final character.
    pub(crate) fn control(&mut self, c: u32) {
        self.finish_params();
        let Some(last) = char::from_u32(c) else { return };
        match self.marks.first() {
            None => self.plain(last),
            Some(b'?') => self.private(last),
            Some(b'>') if last == 'c' => self.replies.extend_from_slice(b"\x1b[>0;10;1c"),
            _ => {}
        }
    }

    fn plain(&mut self, last: char) {
        let (screen, n, bg) = (self.screen, self.arg(0), self.pen.bg);
        match last {
            'A' => self.go(cursor::up(screen, n)),
            'B' | 'e' => self.go(cursor::down(screen, n)),
            'C' | 'a' => self.go(cursor::forward(screen, n)),
            'D' => self.go(cursor::back(screen, n)),
            'E' => self.go(cursor::down(screen, n).and_then(cursor::carriage_return)),
            'F' => self.go(cursor::up(screen, n).and_then(cursor::carriage_return)),
            'G' | '`' => self.go(cursor::to_column(screen, n)),
            'd' => self.go(cursor::to_line(screen, n)),
            'H' | 'f' => self.go(cursor::to(screen, n, self.arg(1))),
            'r' => self.go(cursor::region(screen, n, self.arg(1))),
            's' => self.save_cursor(),
            'u' => self.restore_cursor(),
            'm' => self.style(),
            'n' => self.report(n),
            'c' => self.replies.extend_from_slice(b"\x1b[?62;22c"),
            _ => self.edit(last, n, bg),
        }
    }

    /// Erasing, inserting, deleting and scrolling: the core says which cells, the grid moves them.
    fn edit(&mut self, last: char, n: u16, bg: Color) {
        let screen = self.screen;
        let (row, col, bottom) = (screen.row(), screen.col(), screen.bottom());
        match last {
            'J' => self.erase_display(n),
            'K' => {
                if let Ok((from, to)) = edit::line(screen, n) {
                    self.grid.erase(row, from, to, bg);
                }
            }
            'X' => {
                if let Ok((from, to)) = edit::characters(screen, n) {
                    self.grid.erase(row, from, to, bg);
                }
            }
            '@' => {
                if let Ok(count) = edit::shift(screen, n) {
                    self.grid.insert_cells(row, col, count, bg);
                }
            }
            'P' => {
                if let Ok(count) = edit::shift(screen, n) {
                    self.grid.delete_cells(row, col, count, bg);
                }
            }
            'L' | 'M' => {
                let Ok(count) = edit::lines(screen, n) else { return };
                if count > 0 && last == 'L' {
                    self.grid.scroll_down(row, bottom, count, bg);
                } else if count > 0 {
                    self.grid.scroll_up(row, bottom, count, bg);
                }
                self.go(cursor::carriage_return(screen));
            }
            'S' => {
                if let Ok(count) = edit::scrolled(screen, n) {
                    self.scroll_up(count);
                }
            }
            'T' => {
                if let Ok(count) = edit::scrolled(screen, n) {
                    self.grid.scroll_down(screen.top(), bottom, count, bg);
                }
            }
            _ => {}
        }
    }

    fn erase_display(&mut self, mode: u16) {
        let (screen, bg) = (self.screen, self.pen.bg);
        let Ok((first, last, from, to)) = edit::display(screen, mode) else { return };
        for row in first..last {
            self.grid.erase(row, 0, screen.cols(), bg);
        }
        self.grid.erase(screen.row(), from, to, bg);
        if mode == 3 {
            self.forget_history();
        }
    }

    fn report(&mut self, what: u16) {
        match what {
            5 => self.replies.extend_from_slice(b"\x1b[0n"),
            6 => {
                let answer = format!("\x1b[{};{}R", self.screen.row() + 1, self.screen.col() + 1);
                self.replies.extend_from_slice(answer.as_bytes());
            }
            _ => {}
        }
    }

    /// `ESC [ ?` numbers `h` or `l`: switches.
    fn private(&mut self, last: char) {
        let on = match last {
            'h' => true,
            'l' => false,
            _ => return,
        };
        for index in 0..usize::from(self.count) {
            match self.arg(index) {
                1 => self.modes.application_cursor = on,
                mode @ (1000 | 1002 | 1003) => self.modes.mouse = if on { mode } else { 0 },
                1006 => self.modes.mouse_sgr = on,
                25 => self.modes.cursor_hidden = !on,
                47 | 1047 => self.alternate(on),
                1049 => {
                    if on {
                        self.save_cursor();
                    }
                    self.alternate(on);
                    if !on {
                        self.restore_cursor();
                    }
                }
                1004 => self.modes.focus_events = on,
                2004 => self.modes.bracketed_paste = on,
                _ => {}
            }
        }
    }

    /// `ESC [ ... m`: colours and attributes of what is written next.
    fn style(&mut self) {
        let count = usize::from(self.count).max(1);
        let mut index = 0;
        while index < count {
            let code = self.arg(index);
            match code {
                0 => (self.pen.fg, self.pen.bg, self.pen.flags) = (Color::Default, Color::Default, 0),
                1 => self.pen.flags |= BOLD,
                2 => self.pen.flags |= DIM,
                3 => self.pen.flags |= ITALIC,
                4 => self.pen.flags |= UNDERLINE,
                7 => self.pen.flags |= INVERSE,
                9 => self.pen.flags |= STRIKE,
                22 => self.pen.flags &= !(BOLD | DIM),
                23 => self.pen.flags &= !ITALIC,
                24 => self.pen.flags &= !UNDERLINE,
                27 => self.pen.flags &= !INVERSE,
                29 => self.pen.flags &= !STRIKE,
                30..=37 => self.pen.fg = Color::Indexed((code - 30) as u8),
                39 => self.pen.fg = Color::Default,
                40..=47 => self.pen.bg = Color::Indexed((code - 40) as u8),
                49 => self.pen.bg = Color::Default,
                90..=97 => self.pen.fg = Color::Indexed((code - 90 + 8) as u8),
                100..=107 => self.pen.bg = Color::Indexed((code - 100 + 8) as u8),
                38 | 48 => {
                    let (color, used) = self.extended(index);
                    if let (Some(color), true) = (color, code == 38) {
                        self.pen.fg = color;
                    } else if let Some(color) = color {
                        self.pen.bg = color;
                    }
                    index += used;
                }
                _ => {}
            }
            index += 1;
        }
    }

    /// `38;5;n` or `38;2;r;g;b`: the colour and how many numbers it took after the 38.
    fn extended(&self, index: usize) -> (Option<Color>, usize) {
        let byte = |at: usize| u8::try_from(self.arg(at)).unwrap_or(u8::MAX);
        match self.arg(index + 1) {
            5 => (Some(Color::Indexed(byte(index + 2))), 2),
            2 => (Some(Color::Rgb(byte(index + 2), byte(index + 3), byte(index + 4))), 4),
            _ => (None, 0),
        }
    }
}
