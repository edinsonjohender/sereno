//! The native windows: pixels out, events in. One main window and one for each set of terminals,
//! all in this process. Nothing is decided here: every event becomes an intention for the engine,
//! and whatever the engine answers is carried out.

use crate::job::{self, Count, Job};
use crate::pty::{self, Event, Pty};
use crate::render::{background, Fonts, Frame, Look};
use crate::Args;
use softbuffer::{Context, Surface};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use sereno_engine::pace::{self, COUNT, FRAME, GATHER};
use sereno_engine::{Desk, Edge, Effects, Hit, Intent, Orders, Pace, Part, PointerAction, Read, Sample, Target, WindowAction};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

const WHEEL_LINES: f32 = 3.0;
/// What a program did, as the window is told of it.
enum Signal {
    /// There is output waiting, in the program's own buffer.
    Output,
    Exited,
}

/// The window and the tab a signal is from.
type Heard = (u32, u32, Signal);

/// What a program wrote and the window has not taken yet.
type Waiting = Arc<Mutex<Vec<u8>>>;

struct Pane {
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    target: Target,
    pointer: (u32, u32),
    /// Buttons that are down: while one is, the pointer is this window's wherever it goes.
    down: u8,
    /// The last press that was not the second of a double click: when, which button, where.
    pressed: Option<(Instant, u8, (u32, u32))>,
    title: String,
    /// When it was last painted, and whether a frame was put off since.
    painted: Instant,
    late: bool,
}

/// A program and what it had cost when it was last counted.
struct Program {
    pty: Pty,
    waiting: Waiting,
    /// When its output was last taken, and whether there is some it was too soon to take.
    taken: Instant,
    owed: bool,
    job: Option<Job>,
    busy: u64,
}

#[derive(Default, Debug)]
struct Spent {
    bytes: usize,
    wakes: u32,
    reading: Duration,
    frames: u32,
    painting: Duration,
}

struct App {
    args: Args,
    proxy: EventLoopProxy<Heard>,
    mods: ModifiersState,
    fonts: Option<Fonts>,
    desk: Desk,
    panes: HashMap<WindowId, Pane>,
    programs: HashMap<(u32, u32), Program>,
    counted: (Instant, u64),
    /// The file read beside the terminals of each window, and when it was last written.
    reading: HashMap<u32, (PathBuf, Option<SystemTime>)>,
    /// When the files being read were last looked at for changes.
    looked: Instant,
    /// Where the time went since the last count: reading output, and painting.
    spent: Spent,
    failure: Option<String>,
}

fn direction(edge: Edge) -> ResizeDirection {
    match edge {
        Edge::North => ResizeDirection::North,
        Edge::South => ResizeDirection::South,
        Edge::East => ResizeDirection::East,
        Edge::West => ResizeDirection::West,
        Edge::NorthEast => ResizeDirection::NorthEast,
        Edge::NorthWest => ResizeDirection::NorthWest,
        Edge::SouthEast => ResizeDirection::SouthEast,
        Edge::SouthWest => ResizeDirection::SouthWest,
    }
}

fn pointer(edge: Option<Edge>) -> CursorIcon {
    match edge {
        Some(Edge::North | Edge::South) => CursorIcon::NsResize,
        Some(Edge::East | Edge::West) => CursorIcon::EwResize,
        Some(Edge::NorthWest | Edge::SouthEast) => CursorIcon::NwseResize,
        Some(Edge::NorthEast | Edge::SouthWest) => CursorIcon::NeswResize,
        None => CursorIcon::Default,
    }
}

fn act(window: &Window, action: WindowAction) {
    match action {
        WindowAction::Minimize => window.set_minimized(true),
        WindowAction::ToggleMaximize => window.set_maximized(!window.is_maximized()),
        WindowAction::Drag => drop(window.drag_window()),
        WindowAction::Resize(edge) => drop(window.drag_resize_window(direction(edge))),
    }
}

impl Pane {
    fn open(event_loop: &ActiveEventLoop, target: Target, title: &str, size: (usize, usize)) -> Result<Pane, String> {
        let failed = |error: &dyn std::fmt::Display| error.to_string();
        let attributes = Window::default_attributes().with_title(title).with_decorations(false).with_inner_size(PhysicalSize::new(size.0 as u32, size.1 as u32));
        let window = Rc::new(event_loop.create_window(attributes).map_err(|e| failed(&e))?);
        let context = Context::new(window.clone()).map_err(|e| failed(&e))?;
        let surface = Surface::new(&context, window.clone()).map_err(|e| failed(&e))?;
        Ok(Pane { window, surface, target, pointer: (0, 0), down: 0, pressed: None, title: title.to_string(), painted: Instant::now() - FRAME, late: false })
    }

    fn name(&mut self, title: &str) {
        if title != self.title {
            self.title = title.to_string();
            self.window.set_title(title);
        }
    }

    /// Paints the window with what the engine says is in it.
    fn draw(&mut self, desk: &Desk, fonts: &mut Fonts) {
        let size = self.window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        if self.surface.resize(width, height).is_err() {
            return;
        }
        let Ok(mut buffer) = self.surface.buffer_mut() else { return };
        buffer.fill(background());
        let mut frame = Frame { pixels: &mut buffer, width: size.width as usize, height: size.height as usize };
        let (edge, title) = match self.target {
            Target::Main => {
                let Some(panel) = desk.panel() else { return };
                frame.panel(&panel, fonts);
                (if let Some(Hit::Edge(edge)) = panel.hover { Some(edge) } else { None }, "Sereno".to_string())
            }
            Target::Terminal(id) => {
                let Some((workspace, chrome)) = desk.workspace(id).and_then(|workspace| Some((workspace, workspace.chrome()?))) else { return };
                if let Some(terminal) = workspace.terminal() {
                    frame.draw_at(terminal, fonts, chrome.cells.x as usize, chrome.cells.y as usize, &|row| workspace.marks(row));
                }
                if let (Some(reading), Some(reader)) = (&chrome.reading, workspace.reader()) {
                    frame.reading(reading, reader, chrome.hover, fonts);
                }
                frame.chrome(&chrome, fonts);
                // The window is called what its tab in front is called.
                let title = chrome.tabs.iter().find(|tab| tab.active).map_or_else(|| "Sereno".to_string(), |tab| tab.title.clone());
                let edge = match chrome.hover {
                    Some(Part::Edge(edge)) => Some(edge),
                    // The line between the terminal and the panel is moved sideways.
                    Some(Part::Divider) => Some(Edge::East),
                    _ => None,
                };
                (edge, title)
            }
        };
        let _ = buffer.present();
        self.window.set_cursor(pointer(edge));
        self.name(&title);
    }
}

/// The text of a file and when it was last written; `None` when it is not a file of text of a
/// size to read.
fn load(file: &Path) -> Option<(String, Option<SystemTime>)> {
    let about = std::fs::metadata(file).ok().filter(|about| about.is_file() && about.len() <= 2_000_000)?;
    let bytes = std::fs::read(file).ok().filter(|bytes| !bytes.contains(&0))?;
    Some((String::from_utf8_lossy(&bytes).into_owned(), about.modified().ok()))
}

impl App {
    /// Finds and reads a file that was named in a window, and hands its text to the engine.
    fn read(&mut self, event_loop: &ActiveEventLoop, window: u32, read: Read) {
        let named = Path::new(&read.path);
        let folder = read.base.clone().or_else(|| self.programs.get(&(window, read.tab?))?.pty.pid.and_then(job::folder));
        let file = match (named.is_absolute(), folder) {
            (true, _) => named.to_path_buf(),
            (false, Some(folder)) => Path::new(&folder).join(named),
            (false, None) => return,
        };
        // A word that looked like the name of a file and is not one is nothing to complain about.
        let Some((text, written)) = load(&file) else { return crate::log(&format!("terminal {window}: {} is not a file to read", file.display())) };
        let shown = file.display().to_string();
        self.reading.insert(window, (file, written));
        let orders = self.desk.show(window, &shown, &text, read.line);
        self.carry(event_loop, orders);
        self.redraw(Target::Terminal(window));
    }

    /// Reads again the files being read that were written since, and forgets the ones closed.
    fn reread(&mut self, event_loop: &ActiveEventLoop) {
        let windows: Vec<u32> = self.reading.keys().copied().collect();
        for window in windows {
            let Some((file, was)) = self.reading.get(&window).cloned() else { continue };
            let shown = file.display().to_string();
            if self.desk.workspace(window).and_then(|workspace| workspace.reader()).map(|reader| reader.path()) != Some(shown.as_str()) {
                self.reading.remove(&window);
                continue;
            }
            let written = std::fs::metadata(&file).and_then(|about| about.modified()).ok();
            if let Some((text, written)) = Some(written).filter(|written| *written != was).and_then(|_| load(&file)) {
                self.reading.insert(window, (file, written));
                let orders = self.desk.show(window, &shown, &text, None);
                self.carry(event_loop, orders);
                self.redraw(Target::Terminal(window));
            }
        }
    }

    fn pane(&mut self, target: Target) -> Option<&mut Pane> {
        self.panes.values_mut().find(|pane| pane.target == target)
    }

    fn redraw(&mut self, target: Target) {
        self.pane(target).into_iter().for_each(|pane| pane.window.request_redraw());
    }

    fn fonts(&mut self, scale: f64) -> Result<&mut Fonts, String> {
        if self.fonts.is_none() {
            self.fonts = Some(Fonts::load(f32::from(self.desk.font()) * scale as f32)?);
        }
        self.fonts.as_mut().ok_or_else(|| "no font".to_string())
    }

    /// Opens a window and tells the engine how big it came out.
    fn open(&mut self, event_loop: &ActiveEventLoop, target: Target) {
        let scale = event_loop.primary_monitor().map_or(1.0, |monitor| monitor.scale_factor());
        let cell = match self.fonts(scale) {
            Ok(fonts) => (fonts.cell_width, fonts.cell_height),
            Err(why) => return self.fail(event_loop, why),
        };
        let size = Desk::opening(target, cell.0 as u32, cell.1 as u32, self.args.cols, self.args.rows);
        match Pane::open(event_loop, target, "Sereno", (size.0 as usize, size.1 as usize)) {
            Ok(pane) => {
                let id = pane.window.id();
                self.panes.insert(id, pane);
                self.measured(event_loop, id);
            }
            Err(why) => self.fail(event_loop, why),
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, why: String) {
        crate::log(&format!("failed: {why}"));
        self.failure = Some(why);
        event_loop.exit();
    }

    fn start(&mut self, event_loop: &ActiveEventLoop, key: (u32, u32), rows: u16, cols: u16) {
        let (proxy, waiting) = (self.proxy.clone(), Waiting::default());
        let filling = waiting.clone();
        // Runs on the program's threads. Output is gathered, and the window woken once for all
        // that gathers before it looks: a program writes in pieces far smaller than a frame.
        let notify = move |event| {
            let signal = match event {
                Event::Output(bytes) => {
                    while filling.lock().is_ok_and(|held| pace::holds(held.len())) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    let Ok(mut held) = filling.lock() else { return };
                    let first = held.is_empty();
                    held.extend_from_slice(&bytes);
                    if !first {
                        return;
                    }
                    Signal::Output
                }
                Event::Exited => Signal::Exited,
            };
            drop(proxy.send_event((key.0, key.1, signal)));
        };
        match pty::spawn(&self.args.command, rows, cols, notify) {
            Ok(pty) => {
                let job = pty.pid.and_then(Job::around);
                if job.is_none() {
                    crate::log(&format!("terminal {key:?}: its programs could not be put in a job; their cost will not show"));
                }
                self.programs.insert(key, Program { pty, waiting, taken: Instant::now() - GATHER, owed: false, job, busy: 0 });
            }
            Err(why) => {
                crate::log(&format!("terminal {key:?}: the program did not start: {why}"));
                let gone = self.desk.exited(key.0, key.1);
                self.carry(event_loop, gone);
            }
        }
    }

    /// Does what a workspace asked for, in the window `id`.
    fn effects(&mut self, event_loop: &ActiveEventLoop, id: u32, effects: Effects) {
        for (tab, bytes) in effects.send {
            self.programs.get_mut(&(id, tab)).into_iter().for_each(|program| program.pty.write(&bytes));
        }
        for (tab, rows, cols) in effects.resize {
            self.programs.get_mut(&(id, tab)).into_iter().for_each(|program| program.pty.resize(rows, cols));
        }
        for tab in effects.close {
            self.programs.remove(&(id, tab));
        }
        if let Some((tab, rows, cols)) = effects.open {
            self.start(event_loop, (id, tab), rows, cols);
        }
        if let Some(text) = effects.copy {
            if let Err(why) = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text)) {
                crate::log(&format!("terminal {id}: the text was not copied: {why}"));
            }
        }
        if let Some(read) = effects.read {
            self.read(event_loop, id, read);
        }
        if effects.paste {
            if let Ok(text) = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
                let pasted = self.desk.intent(Target::Terminal(id), Intent::Paste { text });
                self.carry(event_loop, pasted);
            }
        }
        if let (Some(action), Some(pane)) = (effects.window, self.pane(Target::Terminal(id))) {
            act(&pane.window, action);
        }
        self.redraw(Target::Terminal(id));
    }

    /// Does what the engine asked for.
    fn carry(&mut self, event_loop: &ActiveEventLoop, orders: Orders) {
        for (id, effects) in orders.effects {
            self.effects(event_loop, id, effects);
        }
        for id in orders.close {
            self.panes.retain(|_, pane| pane.target != Target::Terminal(id));
            self.programs.retain(|key, _| key.0 != id);
        }
        if let Some(id) = orders.open {
            self.open(event_loop, Target::Terminal(id));
        }
        if let Some(pane) = orders.focus.and_then(|id| self.pane(Target::Terminal(id))) {
            pane.window.set_minimized(false);
            pane.window.focus_window();
        }
        if let (Some(action), Some(pane)) = (orders.main, self.pane(Target::Main)) {
            act(&pane.window, action);
        }
        if orders.font.is_some() {
            self.resized_letters(event_loop);
        }
        if orders.quit {
            event_loop.exit();
        }
        self.redraw(Target::Main);
    }

    /// The letters changed size: they are loaded again, and every window is told what fits now.
    fn resized_letters(&mut self, event_loop: &ActiveEventLoop) {
        let scale = event_loop.primary_monitor().map_or(1.0, |monitor| monitor.scale_factor());
        self.fonts = None;
        if let Err(why) = self.fonts(scale).map(|_| ()) {
            return self.fail(event_loop, why);
        }
        let ids: Vec<WindowId> = self.panes.keys().copied().collect();
        for id in ids {
            self.measured(event_loop, id);
            self.panes.get(&id).into_iter().for_each(|pane| pane.window.request_redraw());
        }
    }

    /// Hands an intention to the engine and does what it answers.
    fn intend(&mut self, event_loop: &ActiveEventLoop, target: Target, intent: Intent) {
        if !matches!(intent, Intent::Mouse { action: PointerAction::Move, .. }) {
            crate::log(&format!("{target:?} {intent:?}"));
        }
        let orders = self.desk.intent(target, intent);
        self.carry(event_loop, orders);
        self.redraw(target);
    }

    fn measured(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        let (Some(pane), Some(fonts)) = (self.panes.get(&id), self.fonts.as_ref()) else { return };
        let (size, maximized, target) = (pane.window.inner_size(), pane.window.is_maximized(), pane.target);
        let (cell_width, cell_height) = (fonts.cell_width as u32, fonts.cell_height as u32);
        self.intend(event_loop, target, Intent::Surface { width: size.width, height: size.height, cell_width, cell_height, maximized });
    }

    /// Counts what every terminal, and this program, cost since the last time.
    fn sample(&mut self) {
        let now = Instant::now();
        let wall = now.duration_since(self.counted.0).as_nanos() as u64 / 100;
        let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get() as u32);
        let spent = |before: &mut u64, count: Count| {
            let busy = count.busy.saturating_sub(*before);
            *before = count.busy;
            Sample { busy, wall, cores, memory: count.memory, processes: count.processes }
        };
        for (key, program) in &mut self.programs {
            if let Some(job) = &program.job {
                let pace = self.desk.usage(key.0, key.1, spent(&mut program.busy, job.count()));
                if let Some(pace) = pace {
                    crate::log(&format!("terminal {key:?}: {pace:?}"));
                    job.behind(pace == Pace::Behind);
                }
            }
            if let Some(folder) = program.pty.pid.and_then(job::folder) {
                self.desk.place(key.0, key.1, folder);
            }
        }
        if self.spent.bytes > 0 {
            crate::log(&format!("{:?}", std::mem::take(&mut self.spent)));
        }
        let own = spent(&mut self.counted.1, job::own());
        self.desk.own(own);
        self.counted.0 = now;
        self.redraw(Target::Main);
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, target: Target, event: &KeyEvent) {
        let key = match &event.logical_key {
            Key::Named(named) => format!("{named:?}"),
            Key::Character(typed) => typed.to_string(),
            _ => return,
        };
        let mods = self.mods;
        self.intend(event_loop, target, Intent::Key { key, ctrl: mods.control_key(), alt: mods.alt_key(), shift: mods.shift_key() });
    }

    fn mouse(&mut self, event_loop: &ActiveEventLoop, id: WindowId, action: PointerAction, button: u8, at: Option<(u32, u32)>) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        pane.pointer = at.unwrap_or(pane.pointer);
        let (target, (x, y)) = (pane.target, pane.pointer);
        self.intend(event_loop, target, Intent::Mouse { action, button, x, y });
    }

    fn event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, target: Target, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.intend(event_loop, target, Intent::Quit),
            WindowEvent::Resized(_) => self.measured(event_loop, id),
            WindowEvent::RedrawRequested => {
                if let (Some(pane), Some(fonts)) = (self.panes.get_mut(&id), self.fonts.as_mut()) {
                    // Too soon after the last frame: it is painted when its time comes.
                    pane.late = !pace::paints(pane.painted.elapsed());
                    if !pane.late {
                        let began = Instant::now();
                        pane.draw(&self.desk, fonts);
                        pane.painted = Instant::now();
                        self.spent.frames += 1;
                        self.spent.painting += began.elapsed();
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => self.key(event_loop, target, &event),
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => lines * WHEEL_LINES,
                    MouseScrollDelta::PixelDelta(position) => position.y as f32 / self.fonts.as_ref().map_or(16.0, |fonts| fonts.cell_height as f32),
                };
                self.intend(event_loop, target, Intent::Wheel { lines: lines.round() as i32 });
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let action = if state == ElementState::Pressed { PointerAction::Press } else { PointerAction::Release };
                let button = match button {
                    MouseButton::Left => 0,
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    _ => return,
                };
                let cell = self.fonts.as_ref().map_or((8, 16), |fonts| (fonts.cell_width as u32 / 2, fonts.cell_height as u32 / 2));
                let mut action = action;
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.down = if state == ElementState::Pressed { pane.down | (1 << button) } else { pane.down & !(1 << button) };
                    if state == ElementState::Pressed {
                        let moved = |from: (u32, u32)| (from.0.abs_diff(pane.pointer.0), from.1.abs_diff(pane.pointer.1));
                        let again = pane.pressed.take().is_some_and(|(when, which, place)| which == button && pace::twice(when.elapsed(), moved(place), cell));
                        if again {
                            action = PointerAction::Twice;
                        } else {
                            pane.pressed = Some((Instant::now(), button, pane.pointer));
                        }
                    }
                }
                self.mouse(event_loop, id, action, button, None);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let at = (position.x.max(0.0) as u32, position.y.max(0.0) as u32);
                self.mouse(event_loop, id, PointerAction::Move, 0, Some(at));
            }
            // Off the window: nothing is under the pointer any more.
            WindowEvent::CursorLeft { .. } if self.panes.get(&id).is_some_and(|pane| pane.down != 0) => {}
            WindowEvent::CursorLeft { .. } => self.mouse(event_loop, id, PointerAction::Move, 0, Some((u32::MAX / 2, u32::MAX / 2))),
            WindowEvent::Focused(focused) => self.intend(event_loop, target, Intent::Focus { focused }),
            _ => {}
        }
    }

    /// Takes what a program wrote since the last look and gives it to its terminal.
    fn take(&mut self, event_loop: &ActiveEventLoop, window: u32, tab: u32) {
        let Some(program) = self.programs.get_mut(&(window, tab)) else { return };
        let began = Instant::now();
        let bytes = program.waiting.lock().map(|mut held| std::mem::take(&mut *held)).unwrap_or_default();
        let replies = self.desk.output(window, tab, &bytes);
        program.pty.write(&replies);
        (program.taken, program.owed) = (Instant::now(), false);
        self.spent.bytes += bytes.len();
        self.spent.wakes += 1;
        self.spent.reading += began.elapsed();
        self.redraw(Target::Terminal(window));
        if let Some(read) = self.desk.wanted(window) {
            self.read(event_loop, window, read);
        }
    }

    /// Whether the main window can be seen: nothing is counted for a window nobody looks at.
    fn watched(&mut self) -> bool {
        self.pane(Target::Main).is_some_and(|pane| pane.window.is_minimized() != Some(true))
    }
}

impl ApplicationHandler<Heard> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if !self.panes.is_empty() {
            return;
        }
        self.open(event_loop, Target::Main);
        let orders = self.desk.start();
        self.carry(event_loop, orders);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, _cause: StartCause) {
        if !self.reading.is_empty() && self.looked.elapsed() >= COUNT {
            self.looked = Instant::now();
            self.reread(event_loop);
        }
        // By the clock, not by which event woke the loop: a terminal pouring output must not
        // keep the count from being taken.
        let watched = self.watched();
        if pace::counts(self.counted.0.elapsed(), watched) {
            self.sample();
        } else if !watched {
            // Not counted while nobody looks: the next count starts from when somebody does.
            self.counted.0 = Instant::now();
        }
        let due: Vec<(u32, u32)> = self.programs.iter().filter(|(_, program)| program.owed && pace::takes(program.taken.elapsed())).map(|(key, _)| *key).collect();
        for (window, tab) in due {
            self.take(event_loop, window, tab);
        }
        for pane in self.panes.values_mut().filter(|pane| pane.late && pace::paints(pane.painted.elapsed())) {
            pane.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Wake for the next count, or sooner for a frame that was put off.
        let frames = self.panes.values().filter(|pane| pane.late).map(|pane| pane.painted + FRAME);
        let looks = self.programs.values().filter(|program| program.owed).map(|program| program.taken + GATHER);
        let count = self.counted.0 + COUNT;
        let next = frames.chain(looks).min().map_or(count, |soonest| soonest.min(count));
        event_loop.set_control_flow(ControlFlow::WaitUntil(next));
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, (window, tab, event): Heard) {
        match event {
            Signal::Output => {
                let Some(program) = self.programs.get_mut(&(window, tab)) else { return };
                // Taken at once when the program has been quiet, so that a key is echoed without
                // delay; left to gather when it was taken a moment ago.
                program.owed = !pace::takes(program.taken.elapsed());
                if !program.owed {
                    self.take(event_loop, window, tab);
                }
            }
            Signal::Exited => {
                crate::log(&format!("terminal ({window}, {tab}): the program exited"));
                let gone = self.desk.exited(window, tab);
                self.carry(event_loop, gone);
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let WindowEvent::ModifiersChanged(mods) = event {
            let (shift, ctrl) = (mods.state().shift_key(), mods.state().control_key());
            let changed = shift != self.mods.shift_key() || ctrl != self.mods.control_key();
            self.mods = mods.state();
            if let (true, Some(target)) = (changed, self.panes.get(&id).map(|pane| pane.target)) {
                self.intend(event_loop, target, Intent::Held { shift, ctrl });
            }
            return;
        }
        if let Some(target) = self.panes.get(&id).map(|pane| pane.target) {
            self.event(event_loop, id, target, event);
        }
    }
}

/// The settings of the person, when there is a file of them: the one `SERENO_CONFIG` names,
/// or `sereno\config.toml` in their application data.
fn settings() -> sereno_engine::config::Config {
    let file = std::env::var_os("SERENO_CONFIG").map(std::path::PathBuf::from);
    let file = file.or_else(|| Some(std::path::PathBuf::from(std::env::var_os("APPDATA")?).join("sereno").join("config.toml")));
    let Some(text) = file.as_ref().and_then(|file| std::fs::read_to_string(file).ok()) else { return sereno_engine::config::Config::default() };
    let (config, problems) = sereno_engine::config::parse(&text);
    problems.iter().for_each(|problem| crate::log(&format!("settings, {problem}")));
    config
}

pub fn run(mut args: Args) -> Result<(), String> {
    let config = settings();
    // The shell of the settings is the one started when none was named to this program.
    if let Some(shell) = config.shell.clone().filter(|_| args.command == pty::default_command()) {
        // One word with blanks that is not a file is a program and what it is started with.
        let whole = shell.len() == 1 && shell[0].contains(' ') && !Path::new(&shell[0]).exists();
        args.command = if whole { shell[0].split_whitespace().map(str::to_string).collect() } else { shell };
    }
    Look::set(&config);
    let mut desk = Desk::default();
    config.size.into_iter().for_each(|size| desk.letters(size));
    let event_loop = EventLoop::<Heard>::with_user_event().build().map_err(|error| error.to_string())?;
    let mut app = App {
        args,
        proxy: event_loop.create_proxy(),
        mods: ModifiersState::empty(),
        fonts: None,
        desk,
        panes: HashMap::new(),
        programs: HashMap::new(),
        counted: (Instant::now(), 0),
        reading: HashMap::new(),
        looked: Instant::now(),
        spent: Spent::default(),
        failure: None,
    };
    event_loop.run_app(&mut app).map_err(|error| error.to_string())?;
    app.failure.map_or(Ok(()), Err)
}
