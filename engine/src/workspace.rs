//! The tabs: which terminals there are, which one is in front, and what the interface shows
//! around it. The application starts and stops programs when told to; it does not choose.

use crate::chrome::{Chrome, Part, Reading, Rect, Surface, WindowAction};
use crate::reader::{self, Answer, Reader};
use crate::session::{Intent, PointerAction, Session, Status};
use crate::term::Terminal;
use serde::Serialize;
use sereno_core::{reading, usage};

struct Tab {
    id: u32,
    session: Session,
    /// The name the person gave it, when they did: it stands in for the title of its program.
    named: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabView {
    pub id: u32,
    pub title: String,
    pub active: bool,
}

/// Everything the interface shows that is not a cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub tabs: Vec<TabView>,
    pub status: Option<Status>,
}

/// What the application has to do. Tabs are named by their id.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// Bytes for the program of a tab.
    pub send: Vec<(u32, Vec<u8>)>,
    /// The new size of a tab's screen, for its pseudo-terminal.
    pub resize: Vec<(u32, u16, u16)>,
    /// Start a program for a new tab, with a screen of that size.
    pub open: Option<(u32, u16, u16)>,
    /// Stop the program of a tab that is gone.
    pub close: Vec<u32>,
    /// Read the clipboard and come back with `Intent::Paste`.
    pub paste: bool,
    /// Put this text on the clipboard.
    pub copy: Option<String>,
    /// Read this file and come back with `Workspace::show`.
    pub read: Option<Read>,
    /// The last tab is gone.
    pub quit: bool,
    /// Something only the window can do.
    pub window: Option<WindowAction>,
}

/// A file to read beside the terminal, as it was named: the application finds and reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub path: String,
    /// The folder a path that does not say where it starts is counted from.
    pub base: Option<String>,
    /// The tab it was named in: without `base`, the folder its shell is in is the one.
    pub tab: Option<u32>,
    /// The line of the file to show.
    pub line: Option<u32>,
}

/// The least columns the terminal and the panel each keep when the window is divided.
const LEAST: u32 = 20;

/// The parts of the panel: its head, and where its text is.
fn parts(panel: Rect, surface: Surface) -> (Rect, Rect) {
    let (cw, ch) = (surface.cell_width, surface.cell_height);
    let head = Rect { height: (ch * 4 / 3).min(panel.height), ..panel };
    let above = head.height + ch / 4;
    (head, Rect { x: panel.x + cw, y: panel.y + above, width: panel.width.saturating_sub(2 * cw), height: panel.height.saturating_sub(above) })
}

#[derive(Default)]
pub struct Workspace {
    tabs: Vec<Tab>,
    active: usize,
    next: u32,
    /// The room for cells and the size of one, as the interface last measured them.
    viewport: Option<(u32, u32, u32, u32)>,
    /// The tab the interface was last sent a frame of.
    drawn: Option<u32>,
    /// The window, when the interface draws it itself, and what the pointer is on.
    surface: Option<Surface>,
    hover: Option<Part>,
    /// A button went down on the cells and has not come up: the pointer is the program's.
    held: bool,
    /// The tabs with a program running in them, as the guard last counted.
    occupied: Vec<u32>,
    /// What the person was asked whether to close, and has not answered.
    asked: Option<Asked>,
    /// The file being read beside the terminal.
    reader: Option<Reader>,
    /// How much of the window the panel takes, in thousandths; as it begins when `None`.
    share: Option<u32>,
    /// The keys go to the panel, not to the terminal.
    beside: bool,
    /// A button went down on the panel and has not come up.
    grabbed: bool,
    /// The line between the terminal and the panel is being moved.
    sliding: bool,
    /// The Control key is down.
    ctrl: bool,
    /// A file a program asked to have shown, until the application takes it.
    wants: Option<Read>,
}

/// What is about to be closed with a program still running in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Tab(u32),
    All,
}

/// What a tab is called: the title its program set, without the path of a program's file.
fn name(title: Option<&str>) -> String {
    let title = title.unwrap_or("shell").trim();
    let file = title.rsplit(['\\', '/']).next().unwrap_or(title);
    match file.to_ascii_lowercase().strip_suffix(".exe") {
        Some(stem) if !stem.is_empty() && !file.contains(' ') => stem.to_string(),
        _ => title.to_string(),
    }
}

impl Workspace {
    fn front(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    fn find(&mut self, id: u32) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn view(&self) -> View {
        let tab = |(index, tab): (usize, &Tab)| TabView { id: tab.id, title: tab.named.clone().unwrap_or_else(|| name(tab.session.terminal.title.as_deref())), active: index == self.active };
        View { tabs: self.tabs.iter().enumerate().map(tab).collect(), status: self.tabs.get(self.active).map(|tab| tab.session.status()) }
    }

    /// Gives a tab a name of the person's, or with `None` the title of its program back.
    pub fn rename(&mut self, id: u32, named: Option<String>) {
        self.find(id).into_iter().for_each(|tab| tab.named = named.clone());
    }

    /// What the program of a tab wrote. Returns what its terminal answers.
    pub fn output(&mut self, id: u32, bytes: &[u8]) -> Vec<u8> {
        let Some(tab) = self.find(id) else { return Vec::new() };
        let replies = tab.session.output(bytes);
        if let Some(asked) = tab.session.terminal.wanted.take() {
            let (path, line) = reader::target(&asked);
            self.wants = Some(Read { path, base: None, tab: Some(id), line });
        }
        replies
    }

    /// A file a program asked to have shown beside the terminal, once.
    pub fn wanted(&mut self) -> Option<Read> {
        self.wants.take()
    }

    /// A file to read beside the terminal, or the one that is there as it says now.
    pub fn show(&mut self, path: &str, text: &str, line: Option<u32>) -> Effects {
        let mut effects = Effects::default();
        match self.reader.as_mut().filter(|reader| reader.path() == path) {
            Some(reader) => {
                reader.read(text);
                line.into_iter().for_each(|line| reader.jump(line));
            }
            None => self.reader = Some(Reader::new(path, text, line)),
        }
        self.remeasure(&mut effects);
        effects
    }

    /// The file being read beside the terminal.
    pub fn reader(&self) -> Option<&Reader> {
        self.reader.as_ref()
    }

    /// The room for the cells of the terminal and, with a file open and room for both, the panel.
    fn rooms(&self) -> Option<(Rect, Option<Rect>)> {
        let surface = self.surface?;
        let cells = surface.cells();
        let cell = surface.cell_width.max(1);
        let cols = (cells.width / cell).min(10_000);
        let panel = if self.reader.is_some() { reading::divide(cols, self.share.unwrap_or(450).min(1000), LEAST).unwrap_or(0) } else { 0 };
        if panel == 0 {
            return Some((cells, None));
        }
        let left = (cols - panel - 1) * cell;
        Some((Rect { width: left, ..cells }, Some(Rect { x: cells.x + left + cell, width: cells.width - left - cell, ..cells })))
    }

    /// Tells the terminals and the panel how much room each has now.
    fn remeasure(&mut self, effects: &mut Effects) {
        let (Some(surface), Some((cells, panel))) = (self.surface, self.rooms()) else { return };
        self.measured((cells.width.min(100_000), cells.height.min(100_000), surface.cell_width, surface.cell_height), effects);
        if let (Some(reader), Some(panel)) = (self.reader.as_mut(), panel) {
            let (_, text) = parts(panel, surface);
            reader.fit((text.width / surface.cell_width.max(1)).min(1000) as u16, (text.height / surface.cell_height.max(1)).min(1000) as u16);
        }
    }

    /// The panel is closed: the terminal has the whole window again.
    fn shut(&mut self, effects: &mut Effects) {
        (self.reader, self.beside, self.grabbed, self.sliding) = (None, false, false, false);
        self.remeasure(effects);
    }

    /// Does what the panel answered to a key or to the pointer.
    fn answered(&mut self, answer: Answer, effects: &mut Effects) {
        effects.copy = answer.copy.or(effects.copy.take());
        if let (Some(link), Some(reader)) = (answer.open, &self.reader) {
            // Only files are followed: an address of the web, or a place in the same page, is not.
            let file = link.split('#').next().unwrap_or("");
            if !file.is_empty() && !file.contains("://") && !file.starts_with("mailto:") {
                let (path, line) = reader::target(file);
                effects.read = Some(Read { path, base: Some(reader.folder().to_string()), tab: None, line });
            }
        }
        if answer.close {
            self.shut(effects);
        }
    }

    /// The pointer where the panel, or the line between it and the terminal, has a say.
    /// Returns whether it was theirs.
    fn beside(&mut self, action: PointerAction, button: u8, at: (u32, u32), part: Option<Part>, chrome: &Chrome, effects: &mut Effects) -> bool {
        let (Some(surface), Some(panel)) = (self.surface, chrome.reading.as_ref()) else { return false };
        let pressed = matches!(action, PointerAction::Press | PointerAction::Twice);
        let cell = (surface.cell_width.max(1), surface.cell_height.max(1));
        if self.sliding {
            // The line between follows the pointer until the button comes up.
            let whole = surface.cells();
            let (cols, column) = ((whole.width / cell.0).clamp(1, 10_000), (at.0.saturating_sub(whole.x) / cell.0).min(10_000));
            self.share = reading::portion(column, cols).ok().or(self.share);
            self.sliding = action != PointerAction::Release;
            self.remeasure(effects);
            return true;
        }
        if self.held || !(self.grabbed || matches!(part, Some(Part::Divider | Part::Reading | Part::CloseReading))) {
            // A press anywhere else gives the keys back to the terminal.
            self.beside &= !pressed;
            return false;
        }
        match part {
            Some(Part::Divider) if pressed && button == 0 && !self.grabbed => self.sliding = true,
            Some(Part::CloseReading) if pressed && button == 0 && !self.grabbed => self.shut(effects),
            // On the head of the panel there is no text: a press there only gives it the keys.
            _ if pressed && at.1 < panel.text.y => self.beside = true,
            _ => {
                if pressed {
                    (self.beside, self.grabbed) = (true, true);
                }
                if action == PointerAction::Release {
                    self.grabbed = false;
                }
                let text = panel.text;
                let (cols, rows) = ((text.width / cell.0).max(1), (text.height / cell.1).max(1));
                let col = (at.0.saturating_sub(text.x) / cell.0).min(cols - 1).min(1000) as u16;
                let row = (at.1.saturating_sub(text.y) / cell.1).min(rows - 1).min(1000) as u16;
                let answer = self.reader.as_mut().map(|reader| reader.pointer(action, button, col, row)).unwrap_or_default();
                self.answered(answer, effects);
            }
        }
        true
    }

    /// Whether a tab has a program running in it now: closing it asks first.
    pub fn occupy(&mut self, id: u32, running: bool) {
        self.occupied.retain(|tab| *tab != id);
        self.occupied.extend(running.then_some(id));
    }

    /// The person wants a tab, or all of them, closed. With a program running there they are
    /// asked on the status line, once: asking for the same again is the answer.
    fn leave(&mut self, what: Asked, effects: &mut Effects) {
        let concerned = |tab: &u32| what == Asked::All || what == Asked::Tab(*tab);
        let running = self.occupied.iter().filter(|tab| concerned(tab)).count().min(1000) as u32;
        if matches!(usage::asks(running, self.asked == Some(what)), Ok(true)) {
            self.asked = Some(what);
            return;
        }
        self.asked = None;
        match what {
            Asked::Tab(id) => self.remove(id, effects),
            Asked::All => self.close_all(effects),
        }
    }

    /// The program of a tab ended, or was ended, or could not start.
    pub fn exited(&mut self, id: u32) -> Effects {
        let mut effects = Effects::default();
        self.remove(id, &mut effects);
        effects
    }

    /// The next frame carries the whole screen: the interface has nothing drawn.
    pub fn redraw(&mut self) {
        self.drawn = None;
    }

    /// What changed on the tab in front since the last frame; `None` when nothing did.
    pub fn frame(&mut self) -> Option<Vec<u8>> {
        let drawn = self.drawn;
        let tab = self.front()?;
        let (id, frame) = (tab.id, tab.session.frame(drawn != Some(tab.id)));
        self.drawn = Some(id);
        frame
    }

    fn open(&mut self, effects: &mut Effects) {
        let Some((width, height, cell_width, cell_height)) = self.viewport else { return };
        let Some(mut session) = Session::new(24, 80) else { return };
        let fitted = session.intent(Intent::Viewport { width, height, cell_width, cell_height }).resize;
        let (rows, cols) = fitted.unwrap_or((24, 80));
        self.next += 1;
        self.tabs.push(Tab { id: self.next, session, named: None });
        self.active = self.tabs.len() - 1;
        effects.open = Some((self.next, rows, cols));
    }

    fn remove(&mut self, id: u32, effects: &mut Effects) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else { return };
        self.tabs.remove(index);
        self.occupied.retain(|tab| *tab != id);
        self.asked = self.asked.filter(|asked| *asked != Asked::Tab(id));
        effects.close.push(id);
        effects.quit = self.tabs.is_empty();
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
    }

    /// The tab that many places after the one in front, going round.
    fn turn(&mut self, forward: bool) {
        let count = self.tabs.len().max(1);
        self.active = (self.active + if forward { 1 } else { count - 1 }) % count;
    }

    /// The terminal of the tab in front, for an interface that paints the cells itself.
    /// The columns marked on a row of the terminal in front, both counted, and how: 1 for text
    /// that is picked, 2 for a match of the search, 3 for the match in front.
    pub fn marks(&self, row: u16) -> Vec<(u16, u16, u8)> {
        self.tabs.get(self.active).map_or_else(Vec::new, |tab| tab.session.marks(row))
    }

    pub fn terminal(&self) -> Option<&Terminal> {
        self.tabs.get(self.active).map(|tab| &tab.session.terminal)
    }

    /// What is around the cells, for an interface that draws its own window.
    pub fn chrome(&self) -> Option<Chrome> {
        let surface = self.surface?;
        let view = self.view();
        let status = view.status;
        let mut left = status.as_ref().map_or_else(String::new, |status| format!("{}×{}", status.cols, status.rows));
        match &status {
            Some(status) if status.scrolled > 0 => left.push_str(&format!("   ↑ {} lines back", status.scrolled)),
            Some(status) if status.alternate => left.push_str("   full screen program"),
            _ => {}
        }
        if let Some(finding) = status.as_ref().and_then(|status| status.finding.clone()) {
            left = finding;
        }
        let right = status.and_then(|status| status.title).unwrap_or_default();
        match self.asked {
            Some(Asked::Tab(_)) => left = "A program is running here. Close again to end it, Esc to keep it.".to_string(),
            Some(Asked::All) => left = "Programs are running here. Close again to end them, Esc to keep them.".to_string(),
            None => {}
        }
        let tabs = view.tabs.into_iter().map(|tab| (tab.id, tab.title, tab.active)).collect();
        let mut chrome = surface.chrome(tabs, left, right, self.hover);
        chrome.alert = self.asked.is_some();
        if let (Some((cells, panel)), Some(reader)) = (self.rooms(), &self.reader) {
            chrome.cells = cells;
            chrome.reading = panel.map(|panel| {
                let (head, text) = parts(panel, surface);
                let side = surface.cell_height.min(head.height);
                let close = Rect { x: (panel.x + panel.width).saturating_sub(side + surface.cell_width / 2), y: head.y + (head.height - side) / 2, width: side, height: side };
                let wide = (surface.cell_width / 3).max(3);
                let thumb = reader.thumb(text.height).map(|(start, length)| Rect { x: (panel.x + panel.width).saturating_sub(wide), y: text.y + start, width: wide, height: length });
                let divider = Rect { x: panel.x.saturating_sub(surface.cell_width), width: surface.cell_width, ..panel };
                Reading { divider, head, close, text, title: reader.title(), thumb, focused: self.beside }
            });
        }
        Some(chrome)
    }

    fn close_all(&mut self, effects: &mut Effects) {
        effects.close = self.tabs.drain(..).map(|tab| tab.id).collect();
        effects.quit = true;
    }

    fn pressed(&mut self, part: Part, button: u8, effects: &mut Effects) -> bool {
        // A press anywhere but on the same way out is the answer no.
        let again = matches!((part, self.asked), (Part::CloseTab(id) | Part::Tab(id), Some(Asked::Tab(asked))) if id == asked) || (part == Part::Close && self.asked == Some(Asked::All));
        if !again {
            self.asked = None;
        }
        match (part, button) {
            (Part::Tab(id), 0) => self.active = self.tabs.iter().position(|tab| tab.id == id).unwrap_or(self.active),
            (Part::CloseTab(id), 0) | (Part::Tab(id) | Part::CloseTab(id), 1) => self.leave(Asked::Tab(id), effects),
            (Part::NewTab, 0) => self.open(effects),
            (Part::Close, 0) => self.leave(Asked::All, effects),
            (Part::Minimize, 0) => effects.window = Some(WindowAction::Minimize),
            (Part::Maximize, 0) => effects.window = Some(WindowAction::ToggleMaximize),
            (Part::Bar, 0) => effects.window = Some(WindowAction::Drag),
            (Part::Edge(edge), 0) => effects.window = Some(WindowAction::Resize(edge)),
            (Part::Cells, _) => return false,
            _ => {}
        }
        true
    }

    /// The pointer, anywhere on the window: on the bar it is the tabs' and the window's, on the
    /// cells it is the program's.
    fn mouse(&mut self, action: PointerAction, button: u8, at: (u32, u32), effects: &mut Effects) {
        let Some(chrome) = self.chrome() else { return };
        let part = chrome.part(at.0, at.1);
        self.hover = part;
        if self.beside(action, button, at, part, &chrome, effects) {
            return;
        }
        // With Control down a press on the name of a file opens it beside the terminal.
        if self.ctrl && action == PointerAction::Press && button == 0 && part == Some(Part::Cells) && !self.held {
            let point = (at.0.saturating_sub(chrome.cells.x).min(100_000), at.1.saturating_sub(chrome.cells.y).min(100_000));
            let word = self.front().and_then(|tab| Some((tab.id, tab.session.word_at(point)?)));
            if let Some((tab, word)) = word.filter(|(_, word)| word.contains(['.', '/', '\\'])) {
                let (path, line) = reader::target(&word);
                effects.read = Some(Read { path, base: None, tab: Some(tab), line });
                return;
            }
        }
        let taken = match (action, part) {
            (_, _) if self.held => false,
            // Twice on the bar is the window, made as big as the screen or back.
            (PointerAction::Twice, Some(Part::Bar)) => {
                effects.window = Some(WindowAction::ToggleMaximize);
                true
            }
            (PointerAction::Twice, Some(Part::Cells)) => false,
            (PointerAction::Press | PointerAction::Twice, Some(part)) => self.pressed(part, button, effects),
            (_, part) => part != Some(Part::Cells),
        };
        if taken {
            return;
        }
        self.held = match action {
            PointerAction::Press | PointerAction::Twice => true,
            PointerAction::Release => false,
            PointerAction::Move => self.held,
        };
        let (x, y) = (at.0.saturating_sub(chrome.cells.x).min(100_000), at.1.saturating_sub(chrome.cells.y).min(100_000));
        self.forward(Intent::Pointer { action, button, x, y }, effects);
    }

    fn forward(&mut self, intent: Intent, effects: &mut Effects) {
        if let Some(tab) = self.front() {
            let reaction = tab.session.intent(intent);
            effects.paste = reaction.paste;
            effects.copy = reaction.copy;
            if !reaction.send.is_empty() {
                effects.send.push((tab.id, reaction.send));
            }
        }
    }

    fn measured(&mut self, viewport: (u32, u32, u32, u32), effects: &mut Effects) {
        let (width, height, cell_width, cell_height) = viewport;
        self.viewport = Some(viewport);
        self.viewport(&Intent::Viewport { width, height, cell_width, cell_height }, effects);
    }

    /// Keys that belong to the tabs and never reach a program.
    fn shortcut(&mut self, intent: &Intent, effects: &mut Effects) -> bool {
        // While the person is asked, Enter is yes and Escape is no; any other key is no too,
        // and goes where it was going.
        if let (Some(asked), Intent::Key { key, ctrl, shift, .. }) = (self.asked, intent) {
            let same = *ctrl && *shift && key.eq_ignore_ascii_case("w") && matches!(asked, Asked::Tab(id) if self.tabs.get(self.active).is_some_and(|tab| tab.id == id));
            match key.as_str() {
                "Enter" => self.leave(asked, effects),
                "Escape" => self.asked = None,
                // The keys that are held to make a shortcut are not an answer.
                "Control" | "Shift" | "Alt" | "Super" => return false,
                _ if same => return { self.leave(asked, effects); true },
                _ => { self.asked = None; return false }
            }
            return true;
        }
        let Intent::Key { key, ctrl: true, alt: false, shift } = intent else { return false };
        match (key.as_str(), shift) {
            ("T" | "t", true) => self.open(effects),
            ("W" | "w", true) => {
                if let Some(id) = self.front().map(|tab| tab.id) {
                    self.leave(Asked::Tab(id), effects);
                }
            }
            ("Tab", shift) => self.turn(!shift),
            _ => return false,
        }
        true
    }

    fn viewport(&mut self, intent: &Intent, effects: &mut Effects) {
        if self.tabs.is_empty() {
            return self.open(effects);
        }
        for tab in &mut self.tabs {
            if let Some((rows, cols)) = tab.session.intent(intent.clone()).resize {
                effects.resize.push((tab.id, rows, cols));
            }
        }
    }

    pub fn intent(&mut self, intent: Intent) -> Effects {
        let mut effects = Effects::default();
        if let Intent::Held { ctrl, .. } = &intent {
            self.ctrl = *ctrl;
        }
        // While the panel has the keys they are its own, and the wheel is its own over it.
        match (&intent, self.reader.as_mut()) {
            (Intent::Key { key, ctrl, shift, .. }, Some(reader)) if self.beside => {
                let answer = reader.key(key, *ctrl, *shift);
                self.answered(answer, &mut effects);
                return effects;
            }
            (Intent::Wheel { lines }, Some(reader)) if self.hover == Some(Part::Reading) => {
                reader.wheel(*lines);
                return effects;
            }
            _ => {}
        }
        if self.shortcut(&intent, &mut effects) {
            return effects;
        }
        match intent {
            Intent::NewTab => self.open(&mut effects),
            Intent::CloseTab { id } => self.remove(id, &mut effects),
            Intent::ActivateTab { id } => self.active = self.tabs.iter().position(|tab| tab.id == id).unwrap_or(self.active),
            Intent::Viewport { width, height, cell_width, cell_height } => self.measured((width, height, cell_width, cell_height), &mut effects),
            Intent::Surface { width, height, cell_width, cell_height, maximized } => {
                self.surface = Some(Surface { width, height, cell_width, cell_height, maximized });
                self.remeasure(&mut effects);
            }
            Intent::Mouse { action, button, x, y } => self.mouse(action, button, (x, y), &mut effects),
            Intent::Quit => self.leave(Asked::All, &mut effects),
            intent => self.forward(intent, &mut effects),
        }
        effects
    }
}
