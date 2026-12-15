//! The main window: every terminal that is open and what it costs. This lays it out as boxes and
//! labels; an interface paints them without knowing what any of them is.

use crate::chrome::{edge, Edge, Rect, Surface};

/// What a box or a label is, for the interface to give it a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Raised,
    Line,
    Ink,
    Muted,
    Accent,
    Warn,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub x: u32,
    /// The text is in the middle of this, from top to bottom.
    pub within: Rect,
    /// The pixels it may take; what does not fit is cut.
    pub room: u32,
    pub text: String,
    pub tone: Tone,
}

/// What a point of the main window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Edge(Edge),
    New,
    Minimize,
    Close,
    Row { window: u32, tab: u32 },
    /// The name on a card: a click there changes it.
    Name { window: u32, tab: u32 },
    CloseRow { window: u32, tab: u32 },
    Bar,
    /// The answers to "close everything?": yes, and no.
    Confirm,
    Cancel,
}

/// One terminal, as the main window lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub window: u32,
    pub tab: u32,
    pub title: String,
    /// The folder its shell is in, when the application could tell.
    pub folder: Option<String>,
    /// Of the whole machine, in parts of a thousand.
    pub load: u32,
    pub memory: u64,
    pub processes: u32,
    pub state: State,
    /// It is the terminal the person is on.
    pub front: bool,
    /// The card is being dragged to another place.
    pub held: bool,
    /// Its name is being changed: what has been typed so far.
    pub editing: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Calm,
    /// Over its limit now.
    Busy,
    /// Over its limit for as long as the guard waits.
    Stuck,
}

/// What this program itself costs, apart from the programs in its terminals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Own {
    pub load: u32,
    pub memory: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Panel {
    pub boxes: Vec<(Rect, Tone)>,
    pub labels: Vec<Label>,
    pub hover: Option<Hit>,
    /// Where the cards are: the top of the first, the pixels from one to the next, how many.
    pub cards: (u32, u32, u16),
    hits: Vec<(Rect, Hit)>,
    bar: Rect,
    border: u32,
    size: (u32, u32),
}

pub fn percent(load: u32) -> String {
    format!("{}.{}%", load / 10, load % 10)
}

pub fn bytes(bytes: u64) -> String {
    let megabytes = bytes / (1 << 20);
    match megabytes {
        0..=999 => format!("{megabytes} MB"),
        _ => format!("{}.{} GB", megabytes / 1024, megabytes % 1024 * 10 / 1024),
    }
}

impl State {
    fn tone(self) -> Tone {
        match self {
            State::Calm => Tone::Accent,
            State::Busy => Tone::Warn,
            State::Stuck => Tone::Danger,
        }
    }
}

impl Panel {
    fn label(&mut self, x: u32, within: Rect, room: u32, text: impl Into<String>, tone: Tone) {
        self.labels.push(Label { x, within, room, text: text.into(), tone });
    }

    /// A button: a box that lights up under the pointer, with one label in the middle.
    fn button(&mut self, rect: Rect, hit: Hit, text: &str, cell: u32, tones: (Tone, Tone)) {
        if self.hover == Some(hit) {
            self.boxes.push((rect, tones.0));
        }
        let wide = text.chars().count() as u32 * cell;
        self.label(rect.x + rect.width.saturating_sub(wide) / 2, rect, wide, text, tones.1);
        self.hits.push((rect, hit));
    }

    /// One terminal as a card of two lines: what it is, and what it costs.
    fn card(&mut self, row: &Row, rect: Rect, cell: (u32, u32)) {
        let (cw, ch) = cell;
        let (here, cross, title) = (Hit::Row { window: row.window, tab: row.tab }, Hit::CloseRow { window: row.window, tab: row.tab }, Hit::Name { window: row.window, tab: row.tab });
        let pointed = row.held || [here, cross, title].iter().any(|hit| self.hover == Some(*hit));
        self.boxes.push((rect, if pointed { Tone::Line } else { Tone::Raised }));
        if row.held {
            self.boxes.push((Rect { height: 1, ..rect }, Tone::Accent));
            self.boxes.push((Rect { y: rect.y + rect.height.saturating_sub(1), height: 1, ..rect }, Tone::Accent));
        }
        self.boxes.push((Rect { width: 3, ..rect }, row.state.tone()));
        let (left, inner) = (rect.x + cw * 2, rect.width.saturating_sub(cw * 3));
        let first = Rect { y: rect.y + ch / 4, height: ch, ..rect };
        let second = Rect { y: first.y + ch * 5 / 4, ..first };
        // The last part of the folder tells apart two terminals that run the same program.
        let place = row.folder.as_deref().map(|folder| folder.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().filter(|last| !last.is_empty()).unwrap_or(folder));
        let named = place.map_or_else(|| row.title.clone(), |place| format!("{} · {place}", row.title));
        let name = match row.state {
            State::Stuck => format!("{named}  (busy, slowed)"),
            _ => named,
        };
        let room = inner.saturating_sub(cw * 3);
        let under = first.y + ch + ch / 8;
        if let Some(typed) = &row.editing {
            // Nothing typed yet: the name it has shows what is being replaced.
            let (shown, tone) = if typed.is_empty() { (row.title.clone(), Tone::Muted) } else { (typed.clone(), Tone::Ink) };
            self.label(left, first, room, shown, tone);
            let caret = left + (typed.chars().count() as u32 * cw).min(room);
            self.boxes.push((Rect { x: caret, y: first.y + ch / 8, width: 2, height: ch * 3 / 4 }, Tone::Ink));
            self.boxes.push((Rect { x: left, y: under, width: room, height: 1 }, Tone::Accent));
        } else {
            let wide = (row.title.chars().count() as u32 * cw).min(room);
            if self.hover == Some(title) {
                self.boxes.push((Rect { x: left, y: under, width: wide, height: 1 }, Tone::Muted));
            }
            self.label(left, first, room, name, if row.front { Tone::Ink } else { Tone::Muted });
            self.hits.push((Rect { x: left, y: first.y, width: wide, height: ch }, title));
        }
        let track = Rect { x: left, y: second.y + ch.saturating_sub(ch / 4) / 2, width: (cw * 8).min(inner), height: ch / 4 };
        self.boxes.push((track, Tone::Line));
        self.boxes.push((Rect { width: (track.width * row.load.min(1000)).div_ceil(1000), ..track }, row.state.tone()));
        let cost = format!("{} · {} · {} proc", percent(row.load), bytes(row.memory), row.processes);
        self.label(left + cw * 9, second, inner.saturating_sub(cw * 9), cost, Tone::Muted);
        if pointed {
            let close = Rect { x: rect.x + rect.width.saturating_sub(cw * 3), y: first.y, width: cw * 2, height: ch };
            self.button(close, cross, "×", cw, (Tone::Raised, Tone::Ink));
        }
        self.hits.push((rect, here));
    }
    /// What is at that point of the window.
    pub fn hit(&self, x: u32, y: u32) -> Option<Hit> {
        if let Some(edge) = edge(self.size.0, self.size.1, self.border, x, y) {
            return Some(Hit::Edge(edge));
        }
        let found = self.hits.iter().find(|(rect, _)| rect.has(x, y)).map(|(_, hit)| *hit);
        found.or(self.bar.has(x, y).then_some(Hit::Bar))
    }
}

/// Lays the main window out: a narrow column, one small card for each terminal.
/// `asking` is what the person is asked before something with a program running is closed, and
/// what the button that says yes is called.
pub fn lay(surface: Surface, rows: &[Row], own: Own, hover: Option<Hit>, asking: Option<(String, &'static str)>) -> Panel {
    let (cw, ch, width, height) = (surface.cell_width, surface.cell_height, surface.width, surface.height);
    let bar = Rect { x: 0, y: 0, width, height: ch * 7 / 4 };
    let border = if surface.maximized { 0 } else { (cw / 2).max(4) };
    let mut panel = Panel { hover, bar, border, size: (width, height), ..Panel::default() };
    let button = bar.height * 5 / 4;
    let above = Rect { height: bar.height.saturating_sub(1), ..bar };
    panel.button(Rect { x: width.saturating_sub(button), width: button.min(width), ..above }, Hit::Close, "×", cw, (Tone::Danger, Tone::Ink));
    panel.button(Rect { x: width.saturating_sub(2 * button), width: button.min(width), ..above }, Hit::Minimize, "─", cw, (Tone::Raised, Tone::Ink));
    panel.boxes.push((Rect { y: bar.height.saturating_sub(1), height: 1, ..bar }, Tone::Line));
    panel.label(cw, bar, cw * 2, ">_", Tone::Accent);
    panel.label(cw * 4, bar, cw * 8, "sereno", Tone::Ink);

    let heading = Rect { x: 0, y: bar.height + ch / 2, width, height: ch * 3 / 2 };
    panel.label(cw * 2, heading, width.saturating_sub(cw * 13), format!("Terminals ({})", rows.len()), Tone::Ink);
    let new = Rect { x: width.saturating_sub(cw * 9), width: (cw * 8).min(width), ..heading };
    panel.boxes.push((new, Tone::Raised));
    panel.button(new, Hit::New, "+ New", cw, (Tone::Line, Tone::Accent));

    let foot = Rect { x: 0, y: height.saturating_sub(ch * 3), width, height: ch * 3 };
    let (tall, gap) = (ch * 11 / 4, ch / 3);
    let first = heading.y + heading.height + ch / 2;
    // Only the cards that fit above the foot.
    // The question takes its room from the cards, above the foot.
    let ask = Rect { x: cw, y: foot.y.saturating_sub(ch * 4), width: width.saturating_sub(2 * cw), height: if asking.is_some() { ch * 7 / 2 } else { 0 } };
    let asks = asking.is_some();
    if let Some((what, yes)) = asking {
        panel.boxes.push((ask, Tone::Raised));
        panel.boxes.push((Rect { width: 3, ..ask }, Tone::Warn));
        let line = Rect { y: ask.y + ch / 4, height: ch, ..ask };
        panel.label(ask.x + cw * 2, line, ask.width.saturating_sub(cw * 3), what, Tone::Ink);
        let button = Rect { x: ask.x + cw * 2, y: line.y + ch * 3 / 2, width: cw * 11, height: ch * 3 / 2 };
        panel.boxes.push((button, Tone::Line));
        panel.button(button, Hit::Confirm, yes, cw, (Tone::Danger, Tone::Ink));
        let cancel = Rect { x: button.x + button.width + cw, width: cw * 8, ..button };
        panel.boxes.push((cancel, Tone::Line));
        panel.button(cancel, Hit::Cancel, "Cancel", cw, (Tone::Muted, Tone::Ink));
    }
    let limit = if asks { ask.y } else { foot.y };
    let fit = (limit.saturating_sub(first) / (tall + gap).max(1)) as usize;
    panel.cards = (first, tall + gap, rows.len().min(fit).min(1000) as u16);
    for (index, row) in rows.iter().take(fit).enumerate() {
        let y = first + index as u32 * (tall + gap);
        panel.card(row, Rect { x: cw, y, width: width.saturating_sub(2 * cw), height: tall }, (cw, ch));
    }

    panel.boxes.push((Rect { height: 1, ..foot }, Tone::Line));
    let (load, memory, processes) = rows.iter().fold((0, 0, 0), |sum, row| (sum.0 + row.load, sum.1 + row.memory, sum.2 + row.processes));
    let lines = [
        format!("terminals  {} · {} · {processes} proc", percent(load.min(1000)), bytes(memory)),
        format!("this app   {} · {}", percent(own.load), bytes(own.memory)),
    ];
    for (index, line) in lines.into_iter().enumerate() {
        let within = Rect { y: foot.y + ch / 3 + index as u32 * ch * 5 / 4, height: ch, ..foot };
        panel.label(cw * 2, within, width.saturating_sub(cw * 4), line, Tone::Muted);
    }
    panel
}