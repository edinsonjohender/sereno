//! What is around the cells: the bar with the tabs, the buttons of the window, the line of status.
//! Where each thing is, and what is under the pointer, is decided here; an interface that draws
//! its own window paints these rectangles and reports the pointer in pixels.

use sereno_core::layout;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn has(&self, x: u32, y: u32) -> bool {
        x >= self.x && x - self.x < self.width && y >= self.y && y - self.y < self.height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// What a point of the window belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Edge(Edge),
    Tab(u32),
    CloseTab(u32),
    NewTab,
    Minimize,
    Maximize,
    Close,
    /// The bar where there is nothing else: the window is moved by it.
    Bar,
    Cells,
    Status,
    /// The line between the terminal and the panel beside it: the two are sized by it.
    Divider,
    /// The panel where a file is read.
    Reading,
    CloseReading,
}

/// What the window itself has to do; only the interface can.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    Minimize,
    ToggleMaximize,
    Drag,
    Resize(Edge),
}

/// The window as the interface measured it, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surface {
    pub width: u32,
    pub height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub maximized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBox {
    pub id: u32,
    pub rect: Rect,
    pub close: Rect,
    pub title: String,
    pub active: bool,
}

/// The panel where a file is read, beside the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// The column between the terminal and the panel.
    pub divider: Rect,
    pub head: Rect,
    pub close: Rect,
    /// Where the text is.
    pub text: Rect,
    pub title: String,
    /// The mark of the scroll bar, when the text is longer than the panel.
    pub thumb: Option<Rect>,
    /// The keys go to the panel.
    pub focused: bool,
}

/// Everything to draw around the cells, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chrome {
    pub bar: Rect,
    pub tabs: Vec<TabBox>,
    pub plus: Rect,
    pub minimize: Rect,
    pub maximize: Rect,
    pub close: Rect,
    pub cells: Rect,
    pub status: Rect,
    /// The status line: what goes at its left, and at its right.
    pub left: String,
    pub right: String,
    /// The left of the status line is a question the person has to see.
    pub alert: bool,
    pub reading: Option<Reading>,
    /// What the pointer is on.
    pub hover: Option<Part>,
    /// How near an edge of the window a point is the edge; 0 when the window fills the screen.
    border: u32,
    width: u32,
    height: u32,
}

/// The most the proved core takes as a measure in pixels.
const MOST: u32 = 100_000;

impl Surface {
    /// The room for cells: what is left between the bar and the status line, inside a margin.
    pub fn cells(&self) -> Rect {
        let (around, gap) = (self.around(), self.cell_height / 3);
        Rect { x: self.cell_width, y: self.bar() + gap, width: self.width.saturating_sub(around.0), height: self.height.saturating_sub(around.1) }
    }

    /// The pixels of the window that are not for cells: across, and down.
    fn around(&self) -> (u32, u32) {
        (2 * self.cell_width, self.bar() + self.status() + 2 * (self.cell_height / 3))
    }

    /// The size of a window that shows exactly `cols` by `rows` cells of this size.
    pub fn holding(cell_width: u32, cell_height: u32, cols: u16, rows: u16) -> (u32, u32) {
        let around = Surface { width: 0, height: 0, cell_width, cell_height, maximized: false }.around();
        let span = |count: u16, cell: u32, around: u32| layout::span(count.clamp(1, 1000), cell.clamp(1, 1000), around.min(MOST)).unwrap_or(around);
        (span(cols, cell_width, around.0), span(rows, cell_height, around.1))
    }

    fn bar(&self) -> u32 {
        self.cell_height * 7 / 4
    }

    fn status(&self) -> u32 {
        self.cell_height * 5 / 4
    }

    /// Lays the window out. `tabs` are (id, title, in front), in order.
    pub fn chrome(&self, tabs: Vec<(u32, String, bool)>, left: String, right: String, hover: Option<Part>) -> Chrome {
        let (bar, button) = (self.bar(), self.bar() * 5 / 4);
        let control = |nth: u32| Rect { x: self.width.saturating_sub(button * nth), y: 0, width: button.min(self.width), height: bar };
        let mark = self.cell_width * 5;
        // Room is kept for the button that adds a tab and for a stretch of bar to move the window by.
        let room = self.width.saturating_sub(mark + bar + 3 * button + 4 * self.cell_width).min(MOST);
        let each = layout::share(room, tabs.len() as u16, self.cell_width * 26).unwrap_or(0);
        let lift = bar / 6;
        let side = self.cell_height.min(each);
        let boxed = |(index, (id, title, active)): (usize, (u32, String, bool))| {
            let rect = Rect { x: mark + index as u32 * each, y: lift, width: each, height: bar - lift };
            let close = Rect { x: rect.x + each - side - self.cell_width / 2, y: lift + (bar - lift - side) / 2, width: side, height: side };
            TabBox { id, rect, close, title, active }
        };
        let tabs: Vec<TabBox> = tabs.into_iter().enumerate().map(boxed).collect();
        let after = mark + tabs.len() as u32 * each;
        Chrome {
            bar: Rect { x: 0, y: 0, width: self.width, height: bar },
            plus: Rect { x: after + self.cell_width / 2, y: lift, width: bar - lift, height: bar - lift },
            tabs,
            minimize: control(3),
            maximize: control(2),
            close: control(1),
            cells: self.cells(),
            status: Rect { x: 0, y: self.height.saturating_sub(self.status()), width: self.width, height: self.status() },
            left,
            right,
            alert: false,
            reading: None,
            hover,
            border: if self.maximized { 0 } else { (self.cell_width / 2).max(4) },
            width: self.width,
            height: self.height,
        }
    }
}

/// The edge of a window of that size a point is on, when it is within order pixels of one.
pub fn edge(width: u32, height: u32, border: u32, x: u32, y: u32) -> Option<Edge> {
    let near = |from: u32| from < border;
    let (west, east) = (near(x), near(width.saturating_sub(x.saturating_add(1))));
    let (north, south) = (near(y), near(height.saturating_sub(y.saturating_add(1))));
    Some(match (north, south, west, east) {
        (true, _, true, _) => Edge::NorthWest,
        (true, _, _, true) => Edge::NorthEast,
        (_, true, true, _) => Edge::SouthWest,
        (_, true, _, true) => Edge::SouthEast,
        (true, ..) => Edge::North,
        (_, true, ..) => Edge::South,
        (_, _, true, _) => Edge::West,
        (_, _, _, true) => Edge::East,
        _ => return None,
    })
}

impl Chrome {
    /// What is at that point of the window.
    pub fn part(&self, x: u32, y: u32) -> Option<Part> {
        if let Some(edge) = edge(self.width, self.height, self.border, x, y) {
            return Some(Part::Edge(edge));
        }
        let buttons = [(self.close, Part::Close), (self.maximize, Part::Maximize), (self.minimize, Part::Minimize), (self.plus, Part::NewTab)];
        if let Some((_, part)) = buttons.iter().find(|(rect, _)| rect.has(x, y)) {
            return Some(*part);
        }
        if let Some(tab) = self.tabs.iter().find(|tab| tab.rect.has(x, y)) {
            return Some(if tab.close.has(x, y) { Part::CloseTab(tab.id) } else { Part::Tab(tab.id) });
        }
        if let Some(reading) = self.reading.as_ref().filter(|reading| y >= reading.head.y && y < self.status.y) {
            let panel = [(reading.close, Part::CloseReading), (reading.divider, Part::Divider)].iter().find(|(rect, _)| rect.has(x, y)).map(|(_, part)| *part);
            if panel.is_some() || x >= reading.head.x {
                return panel.or(Some(Part::Reading));
            }
        }
        [(self.bar, Part::Bar), (self.status, Part::Status)].iter().find(|(rect, _)| rect.has(x, y)).map(|(_, part)| *part).or(Some(Part::Cells))
    }
}
