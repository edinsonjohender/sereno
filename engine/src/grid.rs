//! The cells of the screen. This file only moves cells: every row, column and count it is handed
//! comes from the proved core, which is why nothing here checks a bound before indexing.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

pub const BOLD: u8 = 1;
pub const DIM: u8 = 2;
pub const ITALIC: u8 = 4;
pub const UNDERLINE: u8 = 8;
pub const INVERSE: u8 = 16;
pub const STRIKE: u8 = 32;
/// The left half of a character two columns wide.
pub const WIDE: u8 = 64;
/// The right half: nothing is drawn for it.
pub const CONTINUATION: u8 = 128;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub flags: u8,
}

impl Cell {
    pub fn blank(bg: Color) -> Cell {
        Cell { ch: ' ', fg: Color::Default, bg, flags: 0 }
    }
}

pub type Line = Vec<Cell>;

pub struct Grid {
    pub lines: Vec<Line>,
    /// For each line, whether it goes on in the next: the text ran past the last column.
    pub wrapped: Vec<bool>,
    cols: usize,
}

impl Grid {
    pub fn new(rows: u16, cols: u16) -> Grid {
        let cols = cols as usize;
        Grid { lines: vec![vec![Cell::blank(Color::Default); cols]; rows as usize], wrapped: vec![false; rows as usize], cols }
    }

    fn blank_line(&self, bg: Color) -> Line {
        vec![Cell::blank(bg); self.cols]
    }

    /// Writes a character of `width` columns. Half of a wide character left behind is erased.
    pub fn put(&mut self, row: u16, col: u16, mut cell: Cell, width: u16) {
        let (line, col) = (&mut self.lines[row as usize], col as usize);
        if line[col].flags & CONTINUATION != 0 && col > 0 {
            line[col - 1] = Cell::blank(line[col - 1].bg);
        }
        let last = col + width as usize - 1;
        if line[last].flags & WIDE != 0 && last + 1 < line.len() {
            line[last + 1] = Cell::blank(line[last + 1].bg);
        }
        if width == 2 {
            cell.flags |= WIDE;
            line[col + 1] = Cell { ch: ' ', flags: CONTINUATION, ..cell };
        }
        line[col] = cell;
    }

    pub fn erase(&mut self, row: u16, from: u16, to: u16, bg: Color) {
        if usize::from(to) >= self.cols {
            // Erased to its end, a line does not go on in the next any more.
            self.wrapped[row as usize] = false;
        }
        self.lines[row as usize][from as usize..to as usize].fill(Cell::blank(bg));
    }

    /// Opens `count` blank cells at `col`; what was there moves right and falls off the end.
    pub fn insert_cells(&mut self, row: u16, col: u16, count: u16, bg: Color) {
        let tail = &mut self.lines[row as usize][col as usize..];
        tail.rotate_right(count as usize);
        tail[..count as usize].fill(Cell::blank(bg));
    }

    /// Removes `count` cells at `col`; what follows moves left and blanks enter at the end.
    pub fn delete_cells(&mut self, row: u16, col: u16, count: u16, bg: Color) {
        let tail = &mut self.lines[row as usize][col as usize..];
        tail.rotate_left(count as usize);
        let kept = tail.len() - count as usize;
        tail[kept..].fill(Cell::blank(bg));
    }

    /// Scrolls the rows `top..=bottom` up by `count` and returns the lines that left by the top.
    /// Each comes with whether it went on in the next.
    pub fn scroll_up(&mut self, top: u16, bottom: u16, count: u16, bg: Color) -> Vec<(Line, bool)> {
        let (top, bottom, count) = (top as usize, bottom as usize, count as usize);
        let gone: Vec<(Line, bool)> = self.lines.drain(top..top + count).zip(self.wrapped.drain(top..top + count)).collect();
        for _ in 0..count {
            let blank = self.blank_line(bg);
            self.lines.insert(bottom + 1 - count, blank);
            self.wrapped.insert(bottom + 1 - count, false);
        }
        gone
    }

    /// Scrolls the rows `top..=bottom` down by `count`; the lines that leave by the bottom are lost.
    pub fn scroll_down(&mut self, top: u16, bottom: u16, count: u16, bg: Color) {
        let (top, bottom, count) = (top as usize, bottom as usize, count as usize);
        self.lines.drain(bottom + 1 - count..=bottom);
        self.wrapped.drain(bottom + 1 - count..=bottom);
        for _ in 0..count {
            let blank = self.blank_line(bg);
            self.lines.insert(top, blank);
            self.wrapped.insert(top, false);
        }
    }

    /// A new size: rows are cut or added at the bottom, columns at the right. Nothing is reflowed:
    /// this is for the screen of a full-screen program, which draws itself again.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.cols = cols as usize;
        for line in &mut self.lines {
            line.resize(self.cols, Cell::blank(Color::Default));
        }
        let blank = self.blank_line(Color::Default);
        self.lines.resize(rows as usize, blank);
        self.wrapped.resize(rows as usize, false);
    }
}
