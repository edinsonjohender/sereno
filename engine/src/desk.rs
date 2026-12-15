//! Everything that is open: the main window and the windows of terminals it controls, and the
//! guard that watches what each terminal costs. The application opens and closes windows and
//! counts processor time when told to; which, when and what it means is decided here.

use crate::chrome::{Surface, WindowAction};
use crate::panel::{self, Hit, Own, Panel, Row, State};
use crate::session::{Intent, PointerAction};
use crate::workspace::{Effects, Read, Workspace};
use std::collections::HashMap;
use sereno_core::{layout, roster, usage};

/// The window an intention is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Main,
    Terminal(u32),
}

/// What the application counted for the programs of one terminal since it last looked.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    /// Processor time used, and time gone by on the clock, in units of 100 nanoseconds.
    pub busy: u64,
    pub wall: u64,
    pub cores: u32,
    pub memory: u64,
    pub processes: u32,
}

/// How the programs of a terminal are to run from now on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// Behind everything else: they get the processor only when nothing else wants it.
    Behind,
    Usual,
}

/// What the application has to do. Windows of terminals are named by their id.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Orders {
    /// What each window of terminals needs done, as its workspace answered.
    pub effects: Vec<(u32, Effects)>,
    /// Open a window for terminals.
    pub open: Option<u32>,
    /// Close these windows: their last terminal is gone.
    pub close: Vec<u32>,
    /// Bring this window in front.
    pub focus: Option<u32>,
    /// Something only the main window can do.
    pub main: Option<WindowAction>,
    /// The main window was closed: everything ends.
    pub quit: bool,
    /// Letters of this size from now on, in pixels before the scale of the screen.
    pub font: Option<u16>,
}

#[derive(Default)]
struct Meter {
    load: u32,
    memory: u64,
    processes: u32,
    /// Samples in a row over the limit.
    streak: u8,
    folder: Option<String>,
    /// The guard has put its programs behind everything else.
    slowed: bool,
}

/// The most the proved core takes as a count of time.
const MOST: u64 = 1_000_000_000_000;
/// The main window, in cells: taller than wide, a card for each terminal.
const MAIN: (u32, u32) = (44, 30);
/// The size of the letters to begin with, in pixels before the scale of the screen.
pub const FONT: u16 = 15;

/// A card the pointer went down on, until it comes up.
struct Grab {
    key: (u32, u32),
    /// Where it went down, and whether on the name.
    y: u32,
    name: bool,
    /// It has moved far enough to be a drag and not a click.
    dragging: bool,
}

#[derive(Default)]
pub struct Desk {
    windows: Vec<(u32, Workspace)>,
    next: u32,
    meters: HashMap<(u32, u32), Meter>,
    own: Own,
    /// The window of terminals the person is on.
    front: Option<u32>,
    surface: Option<Surface>,
    hover: Option<Hit>,
    /// The order the person gave the cards. Terminals not in it come after, oldest first.
    order: Vec<(u32, u32)>,
    grab: Option<Grab>,
    /// The terminal whose name is being changed, and what has been typed.
    editing: Option<((u32, u32), String)>,
    /// Steps of zoom from the size the letters began with: the size is kept as it is now.
    font: Option<u16>,
    /// What the person is being asked whether to close.
    asking: Option<Ask>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    Everything,
    One(u32, u32),
}

impl Desk {
    /// The first thing to do: open a window of terminals.
    pub fn start(&mut self) -> Orders {
        let mut orders = Orders::default();
        self.open(&mut orders);
        orders
    }

    fn open(&mut self, orders: &mut Orders) {
        self.next += 1;
        self.windows.push((self.next, Workspace::default()));
        orders.open = Some(self.next);
    }

    /// How big a window opens, in pixels: the main one, or one of terminals of `cols` by `rows`.
    pub fn opening(target: Target, cell_width: u32, cell_height: u32, cols: u16, rows: u16) -> (u32, u32) {
        match target {
            Target::Main => (MAIN.0 * cell_width, MAIN.1 * cell_height),
            Target::Terminal(_) => Surface::holding(cell_width, cell_height, cols, rows),
        }
    }

    pub fn workspace(&self, window: u32) -> Option<&Workspace> {
        self.windows.iter().find(|(id, _)| *id == window).map(|(_, workspace)| workspace)
    }

    fn find(&mut self, window: u32) -> Option<&mut Workspace> {
        self.windows.iter_mut().find(|(id, _)| *id == window).map(|(_, workspace)| workspace)
    }

    /// Takes what a workspace answered: forgets what is gone, and passes the rest on.
    fn settle(&mut self, window: u32, effects: Effects, orders: &mut Orders) {
        effects.close.iter().for_each(|tab| drop(self.meters.remove(&(window, *tab))));
        self.asking = self.asking.filter(|ask| !matches!(ask, Ask::One(at, tab) if *at == window && effects.close.contains(tab)));
        if effects.quit {
            self.windows.retain(|(id, _)| *id != window);
            self.front = self.front.filter(|front| *front != window);
            orders.close.push(window);
        }
        orders.effects.push((window, effects));
    }

    fn pass(&mut self, window: u32, intent: Intent, orders: &mut Orders) {
        if let Some(effects) = self.find(window).map(|workspace| workspace.intent(intent)) {
            self.settle(window, effects, orders);
        }
    }

    /// What the program of a terminal wrote. Returns what its terminal answers.
    pub fn output(&mut self, window: u32, tab: u32, bytes: &[u8]) -> Vec<u8> {
        self.find(window).map_or_else(Vec::new, |workspace| workspace.output(tab, bytes))
    }

    /// A file a program of that window asked to have shown beside it, once.
    pub fn wanted(&mut self, window: u32) -> Option<Read> {
        self.find(window)?.wanted()
    }

    /// The text of a file, to read beside the terminals of a window.
    pub fn show(&mut self, window: u32, path: &str, text: &str, line: Option<u32>) -> Orders {
        let mut orders = Orders::default();
        if let Some(effects) = self.find(window).map(|workspace| workspace.show(path, text, line)) {
            self.settle(window, effects, &mut orders);
        }
        orders
    }

    /// The program of a terminal ended, or could not start.
    pub fn exited(&mut self, window: u32, tab: u32) -> Orders {
        let mut orders = Orders::default();
        if let Some(effects) = self.find(window).map(|workspace| workspace.exited(tab)) {
            self.settle(window, effects, &mut orders);
        }
        orders
    }

    /// What a terminal cost since the last sample. The guard keeps count of how long it has been
    /// over its limit: most of one processor, whatever the machine has.
    ///
    /// A terminal that stays over it is not stopped: its programs are put behind everything else,
    /// so that they go on when the machine is free and give way when it is not. Returns the pace
    /// to set when it changes.
    pub fn usage(&mut self, window: u32, tab: u32, sample: Sample) -> Option<Pace> {
        let cores = sample.cores.clamp(1, 1024);
        let load = usage::load(sample.busy.min(MOST), sample.wall.clamp(1, MOST), cores).unwrap_or(0);
        let meter = self.meters.entry((window, tab)).or_default();
        let limit = usage::allowance(cores, meter.slowed).unwrap_or(1);
        let streak = usage::watch(meter.streak, load, limit).unwrap_or(0);
        let (_, slowed) = usage::judge(streak).unwrap_or((0, false));
        let change = (slowed != meter.slowed).then_some(if slowed { Pace::Behind } else { Pace::Usual });
        *meter = Meter { load, memory: sample.memory, processes: sample.processes, streak, folder: meter.folder.take(), slowed };
        let running = matches!(usage::occupied(sample.processes), Ok(true));
        self.find(window).into_iter().for_each(|workspace| workspace.occupy(tab, running));
        change
    }

    /// The folder the shell of a terminal is in now.
    pub fn place(&mut self, window: u32, tab: u32, folder: String) {
        self.meters.entry((window, tab)).or_default().folder = Some(folder);
    }

    /// What this program itself cost since the last sample.
    pub fn own(&mut self, sample: Sample) {
        let load = usage::load(sample.busy.min(MOST), sample.wall.clamp(1, MOST), sample.cores.clamp(1, 1024)).unwrap_or(0);
        self.own = Own { load, memory: sample.memory };
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (window, workspace) in &self.windows {
            for tab in workspace.view().tabs {
                let meter = self.meters.get(&(*window, tab.id));
                let streak = meter.map_or(0, |meter| meter.streak);
                let state = match usage::judge(streak) {
                    Ok((2, _)) => State::Stuck,
                    Ok((1, _)) => State::Busy,
                    _ => State::Calm,
                };
                rows.push(Row {
                    window: *window,
                    tab: tab.id,
                    title: tab.title,
                    folder: meter.and_then(|meter| meter.folder.clone()),
                    load: meter.map_or(0, |meter| meter.load),
                    memory: meter.map_or(0, |meter| meter.memory),
                    processes: meter.map_or(0, |meter| meter.processes),
                    state,
                    front: tab.active && self.front == Some(*window),
                    held: self.grab.as_ref().is_some_and(|grab| grab.dragging && grab.key == (*window, tab.id)),
                    editing: self.editing.as_ref().filter(|(key, _)| *key == (*window, tab.id)).map(|(_, typed)| typed.clone()),
                });
            }
        }
        rows.sort_by_key(|row| self.order.iter().position(|key| *key == (row.window, row.tab)).unwrap_or(usize::MAX));
        rows
    }

    /// The main window, laid out; `None` until the interface has measured it.
    pub fn panel(&self) -> Option<Panel> {
        Some(panel::lay(self.surface?, &self.rows(), self.own, self.hover, self.question()))
    }

    fn pressed(&mut self, hit: Hit, y: u32, orders: &mut Orders) {
        match hit {
            Hit::New => self.open(orders),
            Hit::Minimize => orders.main = Some(WindowAction::Minimize),
            Hit::Close => self.close(false, orders),
            Hit::Confirm => self.confirm(orders),
            Hit::Cancel => self.asking = None,
            Hit::Bar => orders.main = Some(WindowAction::Drag),
            Hit::Edge(edge) => orders.main = Some(WindowAction::Resize(edge)),
            // A card does nothing yet: what it is, a click or a drag, shows when the button comes up.
            Hit::Row { window, tab } => self.grab = Some(Grab { key: (window, tab), y, name: false, dragging: false }),
            Hit::Name { window, tab } => self.grab = Some(Grab { key: (window, tab), y, name: true, dragging: false }),
            Hit::CloseRow { window, tab } => self.shut((window, tab), false, orders),
        }
    }

    /// The pointer moved with a card held: past half a line it is a drag, and the card goes to
    /// the place the pointer is on, the others making room.
    fn dragged(&mut self, y: u32) {
        let (Some(surface), Some((key, from_y, dragging))) = (self.surface, self.grab.as_ref().map(|grab| (grab.key, grab.y, grab.dragging))) else { return };
        if y > surface.height || (!dragging && y.abs_diff(from_y) <= surface.cell_height / 2) {
            return;
        }
        let rows = self.rows();
        let (first, step, shown) = panel::lay(surface, &rows, self.own, None, self.question()).cards;
        self.order = rows.iter().map(|row| (row.window, row.tab)).collect();
        self.grab.iter_mut().for_each(|grab| grab.dragging = true);
        let Some(from) = self.order.iter().position(|held| *held == key).and_then(|from| u16::try_from(from).ok()).filter(|from| *from < shown) else { return };
        let Ok(to) = roster::slot(y.min(100_000), first.min(100_000), step.clamp(1, 1000), shown) else { return };
        let mut next = self.order.clone();
        for position in 0..shown {
            if let Ok(place) = roster::moved(position, from, to, shown) {
                next[usize::from(place)] = self.order[usize::from(position)];
            }
        }
        self.order = next;
    }

    /// The button came up. A card that was not dragged was clicked: on its name, to change it;
    /// anywhere else, to bring its terminal in front.
    fn released(&mut self, orders: &mut Orders) {
        let Some(grab) = self.grab.take().filter(|grab| !grab.dragging) else { return };
        let (window, tab) = grab.key;
        if grab.name {
            self.editing = Some((grab.key, String::new()));
        } else {
            self.pass(window, Intent::ActivateTab { id: tab }, orders);
            orders.focus = Some(window);
        }
    }

    /// The name being typed becomes the name of its terminal. An empty one gives the terminal
    /// the title of its program back.
    fn commit(&mut self, orders: &mut Orders) {
        let Some(((window, tab), typed)) = self.editing.take() else { return };
        let named = Some(typed.trim_end().to_string()).filter(|named| !named.is_empty());
        if let Some(workspace) = self.find(window) {
            workspace.rename(tab, named);
            // Nothing to do there but show the tab under its new name.
            orders.effects.push((window, Effects::default()));
        }
    }

    /// A key while a name is being changed.
    fn typed(&mut self, key: &str, ctrl: bool, orders: &mut Orders) {
        match key {
            "Enter" => return self.commit(orders),
            "Escape" => return self.editing = None,
            _ => {}
        }
        let Some((_, typed)) = self.editing.as_mut() else { return };
        if key == "Backspace" {
            typed.pop();
            return;
        }
        let mut chars = key.chars();
        let one = if key == "Space" { Some(' ') } else { chars.next().filter(|_| chars.next().is_none()) };
        let length = typed.chars().count().min(32) as u16;
        if let Some(one) = one.filter(|one| !ctrl && matches!(roster::accepts(length, u32::from(*one)), Ok(true))) {
            typed.push(one);
        }
    }

    fn main(&mut self, intent: Intent, orders: &mut Orders) {
        match intent {
            Intent::Surface { width, height, cell_width, cell_height, maximized } => {
                self.surface = Some(Surface { width, height, cell_width, cell_height, maximized });
            }
            Intent::Mouse { action, button, x, y } => {
                self.hover = self.panel().and_then(|panel| panel.hit(x, y));
                match (action, button, self.hover) {
                    (PointerAction::Press | PointerAction::Twice, 0, hit) => {
                        // A press anywhere ends the change of a name, keeping what was typed.
                        self.commit(orders);
                        hit.into_iter().for_each(|hit| self.pressed(hit, y, orders));
                    }
                    (PointerAction::Move, ..) => self.dragged(y),
                    (PointerAction::Release, 0, _) => self.released(orders),
                    _ => {}
                }
            }
            Intent::Key { key, ctrl, .. } if self.editing.is_some() => self.typed(&key, ctrl, orders),
            Intent::Key { key, ctrl: true, .. } if key.eq_ignore_ascii_case("n") => self.open(orders),
            Intent::Key { key, .. } if self.asking.is_some() && key == "Escape" => self.asking = None,
            Intent::Key { key, .. } if self.asking.is_some() && key == "Enter" => self.confirm(orders),
            Intent::Quit => self.close(false, orders),
            _ => {}
        }
    }

    /// How many terminals have a program running, as far as they were last counted.
    fn running(&self) -> u32 {
        self.meters.values().filter(|meter| matches!(usage::occupied(meter.processes), Ok(true))).count() as u32
    }

    /// Everything is to be closed. With programs still running the person is asked first, once.
    fn close(&mut self, confirmed: bool, orders: &mut Orders) {
        let ask = matches!(usage::asks(self.running(), confirmed || self.asking == Some(Ask::Everything)), Ok(true));
        self.asking = ask.then_some(Ask::Everything);
        orders.quit = !ask;
    }

    /// One terminal is to be closed from its card. With a program running in it the person is
    /// asked first, once.
    fn shut(&mut self, key: (u32, u32), confirmed: bool, orders: &mut Orders) {
        let running = u32::from(self.meters.get(&key).is_some_and(|meter| matches!(usage::occupied(meter.processes), Ok(true))));
        if matches!(usage::asks(running, confirmed || self.asking == Some(Ask::One(key.0, key.1))), Ok(true)) {
            self.asking = Some(Ask::One(key.0, key.1));
            return;
        }
        self.asking = None;
        // The answer was given here: the terminal is not to ask again.
        if let Some(effects) = self.find(key.0).map(|workspace| workspace.exited(key.1)) {
            self.settle(key.0, effects, orders);
        }
    }

    /// The person said yes to what they were asked.
    fn confirm(&mut self, orders: &mut Orders) {
        match self.asking {
            Some(Ask::One(window, tab)) => self.shut((window, tab), true, orders),
            _ => self.close(true, orders),
        }
    }

    /// What the person is asked, and what yes is called.
    fn question(&self) -> Option<(String, &'static str)> {
        match self.asking? {
            Ask::Everything => {
                let running = self.running();
                Some((if running == 1 { "1 terminal has a program running.".to_string() } else { format!("{running} terminals have programs running.") }, "Close all"))
            }
            Ask::One(window, tab) => {
                let title = self.workspace(window)?.view().tabs.into_iter().find(|view| view.id == tab)?.title;
                Some((format!("{title} has a program running."), "Close"))
            }
        }
    }

    /// The size the letters begin with, when the settings give one the zoom accepts.
    pub fn letters(&mut self, size: u16) {
        self.font = Some(size).filter(|size| (8..=40).contains(size));
    }

    /// The size of the letters now, in pixels before the scale of the screen.
    pub fn font(&self) -> u16 {
        self.font.unwrap_or(FONT)
    }

    /// Ctrl with plus, minus or zero, in any window: the letters grow, shrink or go back.
    fn zoom(&mut self, intent: &Intent, orders: &mut Orders) -> bool {
        let Intent::Key { key, ctrl: true, alt: false, .. } = intent else { return false };
        let next = match key.as_str() {
            "=" | "+" => layout::zoom(self.font(), true).ok(),
            "-" | "_" => layout::zoom(self.font(), false).ok(),
            "0" => Some(FONT),
            _ => return false,
        };
        if let Some(next) = next.filter(|next| *next != self.font()) {
            self.font = Some(next);
            orders.font = Some(next);
        }
        true
    }

    pub fn intent(&mut self, target: Target, intent: Intent) -> Orders {
        let mut orders = Orders::default();
        if self.zoom(&intent, &mut orders) {
            return orders;
        }
        match target {
            Target::Main => self.main(intent, &mut orders),
            Target::Terminal(window) => {
                if matches!(intent, Intent::Focus { focused: true }) {
                    self.front = Some(window);
                }
                self.pass(window, intent, &mut orders);
            }
        }
        orders
    }
}
