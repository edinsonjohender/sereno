//! Paints what is around the cells: the bar with the tabs, the buttons of the window, the status
//! line. Every rectangle and every text comes from the engine; here they only get a colour.

use crate::render::{background, look, Fonts, Frame};
use sereno_engine::grid::CONTINUATION;
use sereno_engine::{Chrome, Panel, Part, Reader, Reading, Rect, Tone};


fn colour(tone: Tone) -> u32 {
    match tone {
        Tone::Raised => look().raised,
        Tone::Line => look().line,
        Tone::Ink => look().ink,
        Tone::Muted => look().muted,
        Tone::Accent => look().accent,
        Tone::Warn => look().warn,
        Tone::Danger => look().danger,
    }
}

impl Frame<'_> {
    fn rect(&mut self, rect: Rect, color: u32) {
        self.fill(rect.x as usize, rect.y as usize, rect.width as usize, rect.height as usize, color);
    }

    /// Text on one line from `x`, in the middle of `within` from top to bottom, cut to `room` pixels.
    fn text(&mut self, fonts: &mut Fonts, text: &str, x: usize, within: Rect, room: usize, color: u32) {
        let fits = room / fonts.cell_width;
        let count = text.chars().count();
        let baseline = within.y as i32 + (within.height as i32 - fonts.cell_height as i32) / 2 + fonts.baseline;
        let shown = text.chars().take(if count > fits { fits.saturating_sub(1) } else { count });
        let cut = (count > fits && fits > 0).then_some('…');
        for (index, ch) in shown.chain(cut).enumerate() {
            let (width, at) = (fonts.cell_width, x + index * fonts.cell_width);
            self.glyph(fonts.glyph(ch), at, baseline, width, color);
        }
    }

    /// One character in the middle of a rectangle.
    fn sign(&mut self, fonts: &mut Fonts, sign: char, rect: Rect, color: u32) {
        let x = rect.x as usize + (rect.width as usize).saturating_sub(fonts.cell_width) / 2;
        self.text(fonts, sign.encode_utf8(&mut [0; 4]), x, rect, fonts.cell_width, color);
    }

    /// The panel where a file is read: its head, its rows of text, the mark of its scroll bar,
    /// and the line between it and the terminal.
    pub fn reading(&mut self, reading: &Reading, reader: &Reader, hover: Option<Part>, fonts: &mut Fonts) {
        let (cw, ch) = (fonts.cell_width, fonts.cell_height);
        let (divider, head) = (reading.divider, reading.head);
        self.rect(Rect { x: divider.x + divider.width / 2, width: 1, ..divider }, if hover == Some(Part::Divider) { look().accent } else { look().line });
        self.rect(head, look().raised);
        if reading.focused {
            self.rect(Rect { y: head.y + head.height.saturating_sub(2), height: 2, ..head }, look().accent);
        }
        let room = (reading.close.x.saturating_sub(head.x) as usize).saturating_sub(2 * cw);
        self.text(fonts, &reading.title, head.x as usize + cw, head, room, if reading.focused { look().ink } else { look().muted });
        self.sign(fonts, '\u{d7}', reading.close, if hover == Some(Part::CloseReading) { look().ink } else { look().muted });
        let (left, top) = (reading.text.x as usize, reading.text.y as usize);
        for row in 0..reader.rows() {
            let Some(cells) = reader.line(row) else { break };
            let marked = reader.marks(row);
            for (col, cell) in cells.iter().enumerate().filter(|(_, cell)| cell.flags & CONTINUATION == 0) {
                let on = marked.iter().filter(|(from, to, _)| (usize::from(*from)..=usize::from(*to)).contains(&col)).map(|(.., how)| *how);
                self.cell(fonts, cell, left + col * cw, top + usize::from(row) * ch, false, on.min().unwrap_or(0));
            }
        }
        if let Some(thumb) = reading.thumb {
            self.rect(thumb, look().line);
        }
    }

    fn tabs(&mut self, chrome: &Chrome, fonts: &mut Fonts) {
        for tab in &chrome.tabs {
            let pointed = matches!(chrome.hover, Some(Part::Tab(id) | Part::CloseTab(id)) if id == tab.id);
            if tab.active {
                self.rect(tab.rect, look().raised);
                self.rect(Rect { height: 1, ..tab.rect }, look().line);
                self.rect(Rect { width: 1, ..tab.rect }, look().line);
                self.rect(Rect { x: tab.rect.x + tab.rect.width.saturating_sub(1), width: 1, ..tab.rect }, look().line);
            }
            let room = (tab.close.x.saturating_sub(tab.rect.x) as usize).saturating_sub(2 * fonts.cell_width);
            let ink = if tab.active || pointed { look().ink } else { look().muted };
            self.text(fonts, &tab.title, tab.rect.x as usize + fonts.cell_width, tab.rect, room, ink);
            if chrome.hover == Some(Part::CloseTab(tab.id)) {
                self.rect(tab.close, look().line);
            }
            if tab.active || pointed {
                self.sign(fonts, '×', tab.close, ink);
            }
        }
    }

    /// The three buttons of the window, drawn as lines: a font's own are never the same size.
    fn controls(&mut self, chrome: &Chrome, fonts: &Fonts) {
        let lit = |part: Part, over: u32| if chrome.hover == Some(part) { over } else { background() };
        // One pixel short: the line under the bar runs on beneath them.
        let above = |rect: Rect| Rect { height: rect.height.saturating_sub(1), ..rect };
        self.rect(above(chrome.minimize), lit(Part::Minimize, look().raised));
        self.rect(above(chrome.maximize), lit(Part::Maximize, look().raised));
        self.rect(above(chrome.close), lit(Part::Close, look().danger));
        let size = (fonts.cell_height / 2).max(6);
        let corner = |rect: Rect| (rect.x as usize + (rect.width as usize).saturating_sub(size) / 2, rect.y as usize + (rect.height as usize).saturating_sub(size) / 2);
        let (x, y) = corner(chrome.minimize);
        self.fill(x, y + size / 2, size, 1, look().ink);
        let (x, y) = corner(chrome.maximize);
        self.fill(x, y, size, 1, look().ink);
        self.fill(x, y + size - 1, size, 1, look().ink);
        self.fill(x, y, 1, size, look().ink);
        self.fill(x + size - 1, y, 1, size, look().ink);
        let (x, y) = corner(chrome.close);
        for step in 0..size {
            self.fill(x + step, y + step, 1, 1, look().ink);
            self.fill(x + size - 1 - step, y + step, 1, 1, look().ink);
        }
    }

    /// The main window: boxes and labels, as the engine laid them out.
    pub fn panel(&mut self, panel: &Panel, fonts: &mut Fonts) {
        for (rect, tone) in &panel.boxes {
            self.rect(*rect, colour(*tone));
        }
        for label in &panel.labels {
            self.text(fonts, &label.text, label.x as usize, label.within, label.room as usize, colour(label.tone));
        }
    }

    pub fn chrome(&mut self, chrome: &Chrome, fonts: &mut Fonts) {
        let bar = chrome.bar;
        self.rect(bar, background());
        self.rect(Rect { y: bar.height.saturating_sub(1), height: 1, ..bar }, look().line);
        self.text(fonts, ">_", fonts.cell_width, bar, 3 * fonts.cell_width, look().accent);
        self.tabs(chrome, fonts);
        if chrome.hover == Some(Part::NewTab) {
            self.rect(chrome.plus, look().raised);
        }
        self.sign(fonts, '+', chrome.plus, if chrome.hover == Some(Part::NewTab) { look().ink } else { look().muted });
        self.controls(chrome, fonts);
        let status = chrome.status;
        self.rect(status, background());
        self.rect(Rect { height: 1, ..status }, look().line);
        let (edge, width) = (fonts.cell_width * 3 / 2, status.width as usize);
        let left = chrome.left.chars().count() * fonts.cell_width;
        self.text(fonts, &chrome.left, edge, status, width.saturating_sub(2 * edge), if chrome.alert { look().warn } else { look().muted });
        // The title takes what the left leaves, against the right edge.
        let room = width.saturating_sub(left + 4 * edge);
        let taken = (chrome.right.chars().count() * fonts.cell_width).min(room);
        self.text(fonts, &chrome.right, width.saturating_sub(edge + taken), status, taken, look().muted);
    }
}
