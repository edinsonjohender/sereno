//! The grid indexes without checking a bound, on the word of the proved core. These tests throw
//! at the terminal what a hostile or broken program would: if a position ever left the screen,
//! one of them would panic.

use crate::session::{Intent, PointerAction, Reaction, Session};
use crate::term::Terminal;
use crate::desk::{Desk, Pace, Sample, Target};
use crate::panel::Hit;
use crate::workspace::Workspace;

fn terminal(rows: u16, cols: u16) -> Terminal {
    Terminal::new(rows, cols).expect("a valid size")
}

fn shown(terminal: &Terminal) -> Vec<String> {
    terminal.text().into_iter().filter(|line| !line.is_empty()).collect()
}

/// The cells are where the core says the screen is.
fn consistent(terminal: &Terminal) {
    let screen = terminal.screen;
    assert_eq!(terminal.grid.lines.len(), usize::from(screen.rows()));
    assert!(terminal.grid.lines.iter().all(|line| line.len() == usize::from(screen.cols())));
    assert!(screen.row() < screen.rows() && screen.col() < screen.cols());
    assert!(screen.top() <= screen.bottom() && screen.bottom() < screen.rows());
}

#[test]
fn text_and_line_breaks() {
    let mut terminal = terminal(4, 10);
    terminal.feed(b"hola\r\nmundo");
    assert_eq!(shown(&terminal), ["hola", "mundo"]);
    assert_eq!((terminal.screen.row(), terminal.screen.col()), (1, 5));
}

#[test]
fn long_lines_wrap_and_the_screen_scrolls_into_history() {
    let mut terminal = terminal(2, 4);
    terminal.feed(b"abcdefghij");
    assert_eq!(shown(&terminal), ["efgh", "ij"]);
    terminal.scroll_view(1, true);
    assert_eq!(shown(&terminal), ["abcd", "efgh"]);
}

#[test]
fn cursor_moves_and_erases() {
    let mut terminal = terminal(3, 10);
    terminal.feed(b"0123456789\x1b[1;4H\x1b[K\x1b[2;2Hx\x1b[3;1Hend\x1b[1D\x1b[1P");
    assert_eq!(shown(&terminal), ["012", " x", "en"]);
}

#[test]
fn wide_characters_and_invalid_bytes() {
    let mut terminal = terminal(3, 6);
    terminal.feed("日本".as_bytes());
    // A stray byte, a sequence cut short, an overlong form and a surrogate: each byte that cannot
    // be part of a character is shown as U+FFFD, and the byte that cut a sequence is read again.
    terminal.feed(&[0xFF, b'a', 0xE6, 0x97, b'b', 0xC0, 0x80, 0xED, 0xA0, 0x80]);
    assert_eq!(terminal.text(), ["日本\u{FFFD}a", "\u{FFFD}b\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}", "\u{FFFD}"]);
    consistent(&terminal);
}

#[test]
fn the_alternate_screen_gives_the_primary_back() {
    let mut terminal = terminal(3, 10);
    terminal.feed(b"before\x1b[?1049h\x1b[2J\x1b[Hinside");
    assert_eq!(shown(&terminal), ["inside"]);
    terminal.feed(b"\x1b[?1049l");
    assert_eq!(shown(&terminal), ["before"]);
    assert_eq!(terminal.screen.col(), 6);
}

#[test]
fn a_program_is_told_where_the_cursor_is() {
    let mut terminal = terminal(5, 20);
    terminal.feed(b"\x1b[3;7H\x1b[6n");
    assert_eq!(terminal.replies, b"\x1b[3;7R");
}

#[test]
fn numbers_no_screen_has() {
    let mut terminal = terminal(5, 20);
    let huge = "9".repeat(200);
    for last in "ABCDEFGHJKLMPSTXdfr@`".chars() {
        terminal.feed(format!("\x1b[{huge};{huge}{last}text").as_bytes());
        terminal.feed(format!("\x1b[0;0{last}\x1b[65535;1{last}\x1b[1;65535{last}").as_bytes());
        consistent(&terminal);
    }
    terminal.feed(format!("\x1b[{}m", "1;".repeat(500)).as_bytes());
    terminal.feed(format!("\x1b]0;{}\x07", "t".repeat(100_000)).as_bytes());
    assert!(terminal.title.is_some_and(|title| title.len() <= 4096));
}

/// A small generator: the same bytes on every run, so a failure can be repeated.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }
}

/// Bytes that look like what a program sends, with enough noise to break every sequence somewhere.
fn noise(random: &mut Random, length: usize) -> Vec<u8> {
    const FINALS: &[u8] = b"ABCDEFGHJKLMPSTXZ@`acdfhlmnrsu78";
    let mut bytes = Vec::with_capacity(length);
    while bytes.len() < length {
        match random.below(10) {
            0 => bytes.push(0x1b),
            1 => bytes.extend_from_slice(b"\x1b["),
            2 => bytes.extend_from_slice(random.below(70_000).to_string().as_bytes()),
            3 => bytes.push(b";?>] \r\n\t\x08\x07\x18"[random.below(11) as usize]),
            4 => bytes.push(FINALS[random.below(FINALS.len() as u64) as usize]),
            5 => bytes.extend_from_slice("日✻é─".as_bytes()),
            6 | 7 => bytes.push(random.below(256) as u8),
            _ => bytes.push(b'a' + random.below(26) as u8),
        }
    }
    bytes
}

#[test]
fn two_million_bytes_of_noise() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut terminal = terminal(24, 80);
    for round in 0..2_000 {
        terminal.feed(&noise(&mut random, 1_000));
        terminal.replies.clear();
        consistent(&terminal);
        if round % 7 == 0 {
            terminal.resize(1 + random.below(60) as u16, 2 + random.below(200) as u16);
            consistent(&terminal);
        }
        if round % 5 == 0 {
            terminal.scroll_view(random.below(300) as u32, random.below(2) == 0);
            let _ = terminal.text();
        }
    }
}

#[test]
fn sizes_the_core_refuses() {
    assert!(Terminal::new(0, 80).is_none());
    assert!(Terminal::new(24, 1).is_none());
    assert!(Terminal::new(1001, 80).is_none());
    let mut terminal = terminal(24, 80);
    terminal.resize(0, 0);
    terminal.resize(5000, 5000);
    assert_eq!((terminal.screen.rows(), terminal.screen.cols()), (24, 80));
}

fn intent(json: &str) -> Intent {
    serde_json::from_str(json).expect("an intention the interface can send")
}

#[test]
fn keys_become_what_a_program_expects() {
    let mut session = Session::new(5, 20).expect("a valid size");
    let mut sent = |json: &str| session.intent(intent(json)).send;
    assert_eq!(sent(r#"{"kind":"key","key":"a"}"#), b"a");
    assert_eq!(sent(r#"{"kind":"key","key":"ñ"}"#), "ñ".as_bytes());
    assert_eq!(sent(r#"{"kind":"key","key":"c","ctrl":true}"#), [3]);
    assert_eq!(sent(r#"{"kind":"key","key":"Enter"}"#), b"\r");
    assert_eq!(sent(r#"{"kind":"key","key":"Enter","shift":true}"#), b"\x1b\r");
    assert_eq!(sent(r#"{"kind":"key","key":"ArrowUp"}"#), b"\x1b[A");
    assert_eq!(sent(r#"{"kind":"key","key":"ArrowLeft","ctrl":true}"#), b"\x1b[1;5D");
    assert_eq!(sent(r#"{"kind":"key","key":"@","ctrl":true,"alt":true}"#), b"@");
    assert_eq!(sent(r#"{"kind":"key","key":"Shift","shift":true}"#), b"");
    session.output(b"\x1b[?1h");
    assert_eq!(session.intent(intent(r#"{"kind":"key","key":"ArrowUp"}"#)).send, b"\x1b[OA".to_vec().iter().filter(|&&byte| byte != b'[').copied().collect::<Vec<u8>>());
}

#[test]
fn pasting_asks_for_the_clipboard_and_wraps_what_comes() {
    let mut session = Session::new(5, 20).expect("a valid size");
    let asked = session.intent(intent(r#"{"kind":"key","key":"V","ctrl":true,"shift":true}"#));
    assert_eq!(asked, Reaction { paste: true, ..Reaction::default() });
    assert_eq!(session.intent(Intent::Paste { text: "a\r\nb".to_string() }).send, b"a\rb");
    session.output(b"\x1b[?2004h");
    assert_eq!(session.intent(Intent::Paste { text: "x".to_string() }).send, b"\x1b[200~x\x1b[201~");
}

#[test]
fn a_viewport_in_pixels_becomes_a_screen() {
    let mut session = Session::new(5, 20).expect("a valid size");
    let fit = |session: &mut Session, width, height| session.intent(Intent::Viewport { width, height, cell_width: 9, cell_height: 19 }).resize;
    assert_eq!(fit(&mut session, 900, 570), Some((30, 100)));
    assert_eq!(fit(&mut session, 905, 580), None);
    assert_eq!(fit(&mut session, 0, 0), Some((1, 2)));
    assert_eq!(fit(&mut session, 100_000, 100_000), Some((1000, 1000)));
    // A size the core does not accept as pixels, or a cell of no size: nothing changes.
    assert_eq!(session.intent(Intent::Viewport { width: 500_000, height: 100, cell_width: 9, cell_height: 19 }).resize, None);
    assert_eq!(session.intent(Intent::Viewport { width: 900, height: 570, cell_width: 0, cell_height: 0 }).resize, None);
    consistent(&session.terminal);
}

#[test]
fn the_mouse_goes_to_the_program_only_when_it_asked() {
    let mut session = Session::new(10, 40).expect("a valid size");
    session.intent(Intent::Viewport { width: 360, height: 190, cell_width: 9, cell_height: 19 });
    let press = |session: &mut Session, button, x, y| session.intent(Intent::Pointer { action: PointerAction::Press, button, x, y });
    assert_eq!(press(&mut session, 0, 50, 50), Reaction::default());
    assert!(press(&mut session, 2, 50, 50).paste);
    session.output(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(press(&mut session, 0, 50, 50).send, b"\x1b[<0;6;3M");
    // A pointer far outside the cells is on the last cell, never past it.
    assert_eq!(press(&mut session, 0, 99_999, 99_999).send, b"\x1b[<0;40;10M");
    assert_eq!(session.intent(Intent::Wheel { lines: 2 }).send, b"\x1b[<64;40;10M\x1b[<64;40;10M");
}

#[test]
fn a_frame_carries_only_the_rows_that_changed() {
    let mut session = Session::new(4, 10).expect("a valid size");
    let rows = |frame: &[u8]| u16::from_le_bytes([frame[10], frame[11]]);
    let whole = session.frame(true).expect("the first frame");
    assert_eq!((rows(&whole), whole.len()), (4, 12 + 4 * (2 + 10 * 16)));
    assert_eq!(session.frame(false), None);
    session.output(b"hi");
    let typed = session.frame(false).expect("something changed");
    assert_eq!((rows(&typed), &typed[12..14], typed[14]), (1, &[0u8, 0][..], b'h'));
    session.output(b"\x1b[3;1H");
    // The cursor moved and no cell changed: the row it left and the row it is on.
    assert_eq!(rows(&session.frame(false).expect("the cursor moved")), 2);
    session.output(b"\x1b[38;5;196mx\x1b[31my");
    let coloured = session.frame(false).expect("something changed");
    let colour = |cell: usize| u32::from_le_bytes(coloured[14 + cell * 16 + 4..14 + cell * 16 + 8].try_into().expect("four bytes"));
    assert_eq!((colour(0), colour(1)), (0x02FF_0000, 0x0100_0001));
}

#[test]
fn tabs_open_close_and_take_turns() {
    let mut workspace = Workspace::default();
    // No tab can open before the interface has measured: there is no size to give it.
    assert_eq!(workspace.intent(Intent::NewTab).open, None);
    let measured = workspace.intent(Intent::Viewport { width: 900, height: 570, cell_width: 9, cell_height: 19 });
    assert_eq!(measured.open, Some((1, 30, 100)));
    assert_eq!(workspace.intent(intent(r#"{"kind":"key","key":"T","ctrl":true,"shift":true}"#)).open, Some((2, 30, 100)));
    assert_eq!(workspace.intent(intent(r#"{"kind":"key","key":"a"}"#)).send, [(2, b"a".to_vec())]);
    workspace.intent(intent(r#"{"kind":"key","key":"Tab","ctrl":true}"#));
    assert_eq!(workspace.intent(intent(r#"{"kind":"key","key":"a"}"#)).send, [(1, b"a".to_vec())]);
    assert_eq!(workspace.intent(Intent::Viewport { width: 450, height: 190, cell_width: 9, cell_height: 19 }).resize, [(1, 10, 50), (2, 10, 50)]);
    workspace.output(2, b"\x1b]0;C:\\Windows\\System32\\cmd.exe\x07");
    workspace.output(1, b"\x1b]2;claude: pacto\x07");
    let titles: Vec<(String, bool)> = workspace.view().tabs.into_iter().map(|tab| (tab.title, tab.active)).collect();
    assert_eq!(titles, [("claude: pacto".to_string(), true), ("cmd".to_string(), false)]);
    // The frame after a change of tab is whole, whatever was sent before.
    let rows = |frame: Vec<u8>| u16::from_le_bytes([frame[10], frame[11]]);
    assert_eq!(workspace.frame().map(rows), Some(10));
    assert_eq!(workspace.frame(), None);
    workspace.intent(Intent::ActivateTab { id: 2 });
    assert_eq!(workspace.frame().map(rows), Some(10));
    let closed = workspace.exited(2);
    assert_eq!((closed.close, closed.quit), (vec![2], false));
    assert!(workspace.intent(Intent::CloseTab { id: 1 }).quit);
    assert_eq!(workspace.intent(intent(r#"{"kind":"key","key":"a"}"#)).send, []);
}

#[test]
fn the_window_is_laid_out_and_the_pointer_finds_its_parts() {
    use crate::chrome::{Edge, Part, WindowAction};
    let mut workspace = Workspace::default();
    let surface = |width, height| Intent::Surface { width, height, cell_width: 9, cell_height: 20, maximized: false };
    let press = |workspace: &mut Workspace, x, y| workspace.intent(Intent::Mouse { action: PointerAction::Press, button: 0, x, y });
    assert_eq!(workspace.intent(surface(1000, 600)).open, Some((1, 26, 109)));
    workspace.intent(Intent::NewTab);
    let chrome = workspace.chrome().expect("a measured window");
    let (first, second) = (chrome.tabs[0].rect, chrome.tabs[1].rect);
    assert_eq!((first.width, second.x), (234, first.x + 234));
    assert!(chrome.cells.y >= chrome.bar.height && chrome.cells.y + chrome.cells.height <= chrome.status.y);
    assert_eq!(chrome.left, "109×26");
    // A press on the first tab brings it in front; on its cross, closes it.
    press(&mut workspace, first.x + 20, first.y + 10);
    assert!(workspace.view().tabs[0].active);
    let cross = chrome.tabs[0].close;
    assert_eq!(press(&mut workspace, cross.x + 2, cross.y + 2).close, [1]);
    let plus = workspace.chrome().expect("a measured window").plus;
    assert_eq!(press(&mut workspace, plus.x + 2, plus.y + 2).open, Some((3, 26, 109)));
    // The bar moves the window, its edges size it, and the cells are the program's.
    assert_eq!(press(&mut workspace, 700, 15).window, Some(WindowAction::Drag));
    assert_eq!(press(&mut workspace, 999, 300).window, Some(WindowAction::Resize(Edge::East)));
    assert_eq!(press(&mut workspace, 0, 0).window, Some(WindowAction::Resize(Edge::NorthWest)));
    assert_eq!(chrome.part(500, 300), Some(Part::Cells));
    workspace.output(3, b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(press(&mut workspace, chrome.cells.x + 20, chrome.cells.y + 45).send, [(3, b"\x1b[<0;3;3M".to_vec())]);
    // Until the button comes up the pointer stays the program's, wherever it goes.
    let release = Intent::Mouse { action: PointerAction::Release, button: 0, x: 990, y: 10 };
    assert_eq!(workspace.intent(release).send, [(3, b"\x1b[<0;109;1m".to_vec())]);
    // Too many tabs for the bar: they all get narrower, and never run into the buttons.
    (0..40).for_each(|_| drop(workspace.intent(Intent::NewTab)));
    let crowded = workspace.chrome().expect("a measured window");
    let last = crowded.tabs.last().expect("tabs").rect;
    assert!(last.x + last.width <= crowded.minimize.x && crowded.tabs.len() == 42);
    // A window of no size at all lays out without a panic.
    workspace.intent(surface(0, 0));
    assert!(workspace.chrome().is_some());
    press(&mut workspace, 0, 0);
    workspace.intent(surface(1000, 600));
    assert!(press(&mut workspace, 990, 10).quit);
}

#[test]
fn the_main_window_opens_lists_and_closes_terminals() {
    let mut desk = Desk::default();
    let surface = |width, height| Intent::Surface { width, height, cell_width: 9, cell_height: 18, maximized: false };
    let press = |desk: &mut Desk, x, y| desk.intent(Target::Main, Intent::Mouse { action: PointerAction::Press, button: 0, x, y });
    assert_eq!(desk.start().open, Some(1));
    // The window of terminals is measured, and its first terminal starts.
    let measured = desk.intent(Target::Terminal(1), surface(1000, 600));
    assert_eq!(measured.effects[0].1.open.map(|(tab, ..)| tab), Some(1));
    desk.intent(Target::Terminal(1), Intent::NewTab);
    desk.intent(Target::Main, surface(400, 540));
    let panel = desk.panel().expect("a measured window");
    let at = |wanted: Hit| (0..400).step_by(3).flat_map(|x| (0..540).step_by(3).map(move |y| (x, y))).find(|(x, y)| panel.hit(*x, *y) == Some(wanted));
    assert!(panel.labels.iter().any(|label| label.text == "Terminals (2)"));
    // New opens another window; a row brings its window in front on its tab.
    let (x, y) = at(Hit::New).expect("a button for a new terminal");
    assert_eq!(press(&mut desk, x, y).open, Some(2));
    let (x, y) = at(Hit::Row { window: 1, tab: 1 }).expect("a row for the first terminal");
    assert_eq!(press(&mut desk, x, y).focus, None);
    assert_eq!(desk.intent(Target::Main, Intent::Mouse { action: PointerAction::Release, button: 0, x, y }).focus, Some(1));
    assert!(desk.workspace(1).expect("the window").view().tabs[0].active);
    // The cross of a row closes that terminal; the last one takes its window with it.
    desk.intent(Target::Main, Intent::Mouse { action: PointerAction::Move, button: 0, x, y });
    let shown = desk.panel().expect("a measured window");
    let wanted = Some(Hit::CloseRow { window: 1, tab: 1 });
    let (x, y) = (0..400).flat_map(|x| (0..540).map(move |y| (x, y))).find(|(x, y)| shown.hit(*x, *y) == wanted).expect("a cross on the row under the pointer");
    assert_eq!(press(&mut desk, x, y).effects[0].1.close, [1]);
    let last = desk.exited(1, 2);
    assert_eq!((last.close, last.quit), (vec![1], false));
    assert!(press(&mut desk, 390, 10).quit);
}

#[test]
fn closing_everything_asks_first_while_programs_are_running() {
    let mut desk = Desk::default();
    let surface = |width, height| Intent::Surface { width, height, cell_width: 9, cell_height: 18, maximized: false };
    let press = |desk: &mut Desk, x, y| desk.intent(Target::Main, Intent::Mouse { action: PointerAction::Press, button: 0, x, y });
    let shows = |desk: &Desk, text: &str| desk.panel().expect("a measured window").labels.iter().any(|label| label.text.contains(text));
    let at = |desk: &Desk, wanted: Hit| {
        let panel = desk.panel().expect("a measured window");
        (0..400).step_by(3).flat_map(|x| (0..540).step_by(3).map(move |y| (x, y))).find(|(x, y)| panel.hit(*x, *y) == Some(wanted))
    };
    desk.start();
    desk.intent(Target::Terminal(1), surface(1000, 600));
    desk.intent(Target::Main, surface(400, 540));
    let sample = |processes| Sample { busy: 0, wall: 10_000_000, cores: 8, memory: 0, processes };
    // A shell doing nothing is two processes: closing does not ask.
    desk.usage(1, 1, sample(2));
    assert!(desk.intent(Target::Main, Intent::Quit).quit);
    // With a program in it, it asks, and Cancel leaves everything as it was.
    desk.usage(1, 1, sample(5));
    assert!(!press(&mut desk, 390, 10).quit);
    assert!(shows(&desk, "1 terminal has a program running."));
    let (x, y) = at(&desk, Hit::Cancel).expect("a way to say no");
    assert!(!press(&mut desk, x, y).quit && !shows(&desk, "program running"));
    // Asked again, yes closes; so does closing a second time.
    press(&mut desk, 390, 10);
    let (x, y) = at(&desk, Hit::Confirm).expect("a way to say yes");
    assert!(press(&mut desk, x, y).quit);
    press(&mut desk, 390, 10);
    assert!(desk.intent(Target::Main, Intent::Quit).quit);
}

#[test]
fn the_letters_grow_and_shrink_within_limits() {
    let mut desk = Desk::default();
    let key = |desk: &mut Desk, key: &str| desk.intent(Target::Terminal(1), Intent::Key { key: key.to_string(), ctrl: true, alt: false, shift: false });
    assert_eq!((desk.font(), key(&mut desk, "=").font, key(&mut desk, "+").font), (15, Some(16), Some(17)));
    assert_eq!(key(&mut desk, "0").font, Some(15));
    assert_eq!(key(&mut desk, "0").font, None);
    (0..40).for_each(|_| drop(key(&mut desk, "-")));
    assert_eq!((desk.font(), key(&mut desk, "-").font), (8, None));
    (0..60).for_each(|_| drop(key(&mut desk, "=")));
    assert_eq!(desk.font(), 40);
}

#[test]
fn the_guard_counts_how_long_a_terminal_is_over_its_limit() {
    let mut desk = Desk::default();
    desk.start();
    desk.intent(Target::Terminal(1), Intent::Surface { width: 1000, height: 600, cell_width: 9, cell_height: 18, maximized: false });
    desk.intent(Target::Main, Intent::Surface { width: 400, height: 540, cell_width: 9, cell_height: 18, maximized: false });
    let second = 10_000_000;
    let sample = |busy| Sample { busy, wall: second, cores: 8, memory: 300 << 20, processes: 3 };
    let shows = |desk: &Desk, text: &str| desk.panel().expect("a measured window").labels.iter().any(|label| label.text.contains(text));
    // One processor of eight, flat out, for a second: an eighth of the machine.
    assert_eq!(desk.usage(1, 1, sample(second)), None);
    assert!(shows(&desk, "12.5%") && shows(&desk, "300 MB") && !shows(&desk, "slowed"));
    // Twenty samples in a row and its programs are put behind everything else, once.
    let changes: Vec<Option<Pace>> = (0..21).map(|_| desk.usage(1, 1, sample(second))).collect();
    assert_eq!(changes.iter().flatten().collect::<Vec<_>>(), [&Pace::Behind]);
    assert_eq!(changes[18], Some(Pace::Behind));
    assert!(shows(&desk, "busy, slowed"));
    // Put behind, its programs get less of the processor: half of one is still stuck.
    assert_eq!(desk.usage(1, 1, sample(second / 2)), None);
    assert!(shows(&desk, "busy, slowed"));
    // One calm sample and the count starts again.
    assert_eq!(desk.usage(1, 1, sample(second / 100)), Some(Pace::Usual));
    assert!(shows(&desk, "0.1%") && !shows(&desk, "slowed"));
    assert_eq!(desk.usage(1, 1, sample(second / 100)), None);
    // Counts no clock could give are taken without a panic, and never read as more than everything.
    desk.usage(1, 1, Sample { busy: u64::MAX, wall: 0, cores: 0, memory: u64::MAX, processes: u32::MAX });
    assert!(shows(&desk, "100.0%"));
}

#[test]
fn two_terminals_with_the_same_program_are_told_apart_by_folder() {
    let mut desk = Desk::default();
    desk.start();
    desk.intent(Target::Terminal(1), Intent::Surface { width: 1000, height: 600, cell_width: 9, cell_height: 18, maximized: false });
    desk.intent(Target::Terminal(1), Intent::NewTab);
    desk.intent(Target::Main, Intent::Surface { width: 400, height: 540, cell_width: 9, cell_height: 18, maximized: false });
    desk.output(1, 1, b"\x1b]0;cmd\x07");
    desk.output(1, 2, b"\x1b]0;cmd\x07");
    desk.place(1, 1, r"C:\code\pacto".to_string());
    desk.place(1, 2, r"C:\".to_string());
    let labels: Vec<String> = desk.panel().expect("a measured window").labels.into_iter().map(|label| label.text).collect();
    assert!(labels.contains(&"cmd · pacto".to_string()) && labels.contains(&"cmd · C:".to_string()), "{labels:?}");
    // A sample after the folder is known does not forget it.
    desk.usage(1, 1, Sample { busy: 0, wall: 10_000_000, cores: 8, memory: 0, processes: 1 });
    assert!(desk.panel().expect("a measured window").labels.iter().any(|label| label.text == "cmd · pacto"));
}

#[test]
fn a_window_opens_at_the_size_that_holds_its_cells() {
    for (cell, cols, rows) in [((9, 18), 100, 30), ((7, 15), 80, 24), ((13, 29), 132, 50), ((9, 20), 2, 1)] {
        let (width, height) = Desk::opening(Target::Terminal(1), cell.0, cell.1, cols, rows);
        let mut workspace = Workspace::default();
        let effects = workspace.intent(Intent::Surface { width, height, cell_width: cell.0, cell_height: cell.1, maximized: false });
        assert_eq!(effects.open.map(|(_, rows, cols)| (cols, rows)), Some((cols, rows)), "cell {cell:?}");
        // One pixel less in either direction and a row or a column is lost.
        let mut smaller = Workspace::default();
        let effects = smaller.intent(Intent::Surface { width: width - 1, height: height - 1, cell_width: cell.0, cell_height: cell.1, maximized: false });
        assert_eq!(effects.open.map(|(_, rows, cols)| (cols, rows)), Some(((cols - 1).max(2), (rows - 1).max(1))), "cell {cell:?}");
    }
    assert_eq!(Desk::opening(Target::Main, 9, 18, 100, 30), (396, 540));
}

#[test]
fn the_pace_hears_a_quiet_program_at_once_and_gathers_a_loud_one() {
    use crate::pace;
    use std::time::Duration;
    assert!(pace::takes(Duration::from_millis(500)) && !pace::takes(Duration::from_millis(1)));
    assert!(pace::paints(pace::FRAME) && !pace::paints(Duration::from_millis(7)));
    assert!(!pace::holds(4 << 20) && pace::holds((4 << 20) + 1));
    assert!(pace::counts(pace::COUNT, true) && !pace::counts(pace::COUNT, false) && !pace::counts(Duration::from_millis(999), true));
}

#[test]
fn cards_are_dragged_into_another_order_and_named_by_a_click_on_the_name() {
    let mut desk = Desk::default();
    let surface = |width, height| Intent::Surface { width, height, cell_width: 9, cell_height: 18, maximized: false };
    let mouse = |desk: &mut Desk, action, x, y| desk.intent(Target::Main, Intent::Mouse { action, button: 0, x, y });
    let key = |desk: &mut Desk, key: &str| desk.intent(Target::Main, Intent::Key { key: key.to_string(), ctrl: false, alt: false, shift: false });
    desk.start();
    desk.intent(Target::Terminal(1), surface(1000, 600));
    desk.intent(Target::Terminal(1), Intent::NewTab);
    desk.intent(Target::Terminal(1), Intent::NewTab);
    desk.intent(Target::Main, surface(400, 540));
    (1..=3).for_each(|tab| drop(desk.output(1, tab, format!("\x1b]0;t{tab}\x07").as_bytes())));
    let names = |desk: &Desk| -> Vec<String> {
        let (first, step, _) = desk.panel().expect("a measured window").cards;
        let mut cards: Vec<_> = desk.panel().expect("a measured window").labels.into_iter().filter(|label| label.x == 27 && label.within.y >= first && (label.within.y - first) % step < 9).collect();
        cards.sort_by_key(|label| label.within.y);
        cards.into_iter().map(|label| label.text).collect()
    };
    assert_eq!(names(&desk), ["t1", "t2", "t3"]);
    let (first, step, shown) = desk.panel().expect("a measured window").cards;
    assert_eq!(shown, 3);
    let on = |slot: u32| first + slot * step + 35;

    // The first card dragged onto the third: the others move up, and nothing is brought in front.
    mouse(&mut desk, PointerAction::Move, 15, on(0));
    mouse(&mut desk, PointerAction::Press, 15, on(0));
    mouse(&mut desk, PointerAction::Move, 15, on(0) + 4);
    assert_eq!(names(&desk), ["t1", "t2", "t3"], "a few pixels are not a drag");
    mouse(&mut desk, PointerAction::Move, 15, on(1));
    assert_eq!(names(&desk), ["t2", "t1", "t3"]);
    mouse(&mut desk, PointerAction::Move, 15, on(2));
    assert_eq!(names(&desk), ["t2", "t3", "t1"]);
    assert_eq!(mouse(&mut desk, PointerAction::Release, 15, on(2)).focus, None);
    // Dragged above the first card it is the first again; a terminal opened later comes last.
    mouse(&mut desk, PointerAction::Press, 15, on(2));
    mouse(&mut desk, PointerAction::Move, 15, 40);
    mouse(&mut desk, PointerAction::Release, 15, 40);
    mouse(&mut desk, PointerAction::Press, 15, on(1));
    mouse(&mut desk, PointerAction::Move, 15, on(2));
    mouse(&mut desk, PointerAction::Release, 15, on(2));
    assert_eq!(names(&desk), ["t1", "t3", "t2"]);
    desk.intent(Target::Terminal(1), Intent::NewTab);
    assert_eq!(names(&desk), ["t1", "t3", "t2", "shell"]);

    // A click on the name of the card of `t3` changes it; the tab in its window follows.
    let panel = desk.panel().expect("a measured window");
    let wanted = Some(Hit::Name { window: 1, tab: 3 });
    let (x, y) = (0..400).flat_map(|x| (0..540).map(move |y| (x, y))).find(|(x, y)| panel.hit(*x, *y) == wanted).expect("a name on the card");
    let click = |desk: &mut Desk| {
        mouse(desk, PointerAction::Move, x, y);
        mouse(desk, PointerAction::Press, x, y);
        mouse(desk, PointerAction::Release, x, y)
    };
    assert_eq!(click(&mut desk).focus, None);
    // No space first, no control character, no more than 32 characters.
    ["Space", "\u{7}", "m", "y", "Space", "x", "z", "Backspace"].iter().for_each(|typed| drop(key(&mut desk, typed)));
    assert_eq!(names(&desk)[1], "my x");
    (0..40).for_each(|_| drop(key(&mut desk, "é")));
    assert_eq!(names(&desk)[1].chars().count(), 32);
    (0..28).for_each(|_| drop(key(&mut desk, "Backspace")));
    assert_eq!(key(&mut desk, "Enter").effects.len(), 1);
    assert_eq!(names(&desk), ["t1", "my x", "t2", "shell"]);
    assert_eq!(desk.workspace(1).expect("the window").view().tabs[2].title, "my x");
    // Escape leaves the name as it was; an empty name gives the program's title back.
    click(&mut desk);
    key(&mut desk, "q");
    key(&mut desk, "Escape");
    assert_eq!(names(&desk)[1], "my x");
    click(&mut desk);
    key(&mut desk, "Enter");
    assert_eq!(names(&desk), ["t1", "t3", "t2", "shell"]);
}

#[test]
fn text_is_picked_with_the_pointer_and_stays_on_its_lines() {
    let mut session = Session::new(4, 20).expect("a terminal");
    session.intent(Intent::Viewport { width: 200, height: 80, cell_width: 10, cell_height: 20 });
    session.output(b"alpha one\r\nbravo two\r\ncharlie three\r\ndelta");
    let pointer = |session: &mut Session, action, button, x, y| session.intent(Intent::Pointer { action, button, x, y });
    let key = |session: &mut Session, key: &str, ctrl| session.intent(Intent::Key { key: key.to_string(), ctrl, alt: false, shift: false });
    // Without anything picked Ctrl+C is the program's.
    assert_eq!(key(&mut session, "c", true).send, [3]);
    // A press that stays in its cell picks nothing.
    pointer(&mut session, PointerAction::Press, 0, 65, 25);
    pointer(&mut session, PointerAction::Release, 0, 65, 25);
    assert_eq!(session.copied(), None);
    // Dragged backwards, from the middle of the third line to the middle of the second.
    pointer(&mut session, PointerAction::Press, 0, 65, 45);
    pointer(&mut session, PointerAction::Move, 0, 65, 25);
    pointer(&mut session, PointerAction::Release, 0, 65, 25);
    assert_eq!(session.copied().as_deref(), Some("two\r\ncharlie"));
    assert_eq!((session.selected(0), session.selected(1), session.selected(2), session.selected(3)), (None, Some((6, 19)), Some((0, 6)), None));
    // New lines push the text up: what is picked goes with it, into the history and back.
    session.output(b"\r\necho\r\nfoxtrot");
    assert_eq!((session.selected(0), session.selected(1)), (Some((0, 6)), None));
    assert_eq!(session.copied().as_deref(), Some("two\r\ncharlie"));
    session.intent(Intent::Wheel { lines: 2 });
    assert_eq!((session.selected(1), session.selected(2)), (Some((6, 19)), Some((0, 6))));
    // Ctrl+C copies it and sends nothing; then nothing is picked, and a right click pastes.
    let copied = key(&mut session, "c", true);
    assert_eq!((copied.copy.as_deref(), copied.send.len()), (Some("two\r\ncharlie"), 0));
    assert_eq!(session.selected(1), None);
    assert!(pointer(&mut session, PointerAction::Press, 2, 5, 5).paste);
    // With text picked the right button copies; typing lets go of it.
    pointer(&mut session, PointerAction::Press, 0, 5, 5);
    pointer(&mut session, PointerAction::Move, 0, 45, 5);
    pointer(&mut session, PointerAction::Release, 0, 45, 5);
    let right = pointer(&mut session, PointerAction::Press, 2, 5, 5);
    assert!(right.copy.is_some() && !right.paste);
    pointer(&mut session, PointerAction::Press, 0, 5, 5);
    pointer(&mut session, PointerAction::Move, 0, 45, 5);
    key(&mut session, "x", false);
    assert_eq!(session.copied(), None);
}

#[test]
fn a_search_goes_from_match_to_match_through_the_history() {
    let mut session = Session::new(4, 30).expect("a terminal");
    session.intent(Intent::Viewport { width: 300, height: 80, cell_width: 10, cell_height: 20 });
    let text: String = (1..=40).map(|n| if n % 10 == 3 { format!("line {n} with an Error here\r\n") } else { format!("line {n}\r\n") }).collect();
    session.output(text.as_bytes());
    let key = |session: &mut Session, key: &str, shift| session.intent(Intent::Key { key: key.to_string(), ctrl: false, alt: false, shift });
    let found = |session: &Session| session.status().finding.unwrap_or_default();
    let marked = |session: &Session| (0..4).flat_map(|row| session.marks(row).into_iter().map(move |mark| (row, mark))).collect::<Vec<_>>();
    session.intent(Intent::Key { key: "F".to_string(), ctrl: true, alt: false, shift: true });
    assert_eq!(found(&session), "find: _");
    // What is typed is looked for, not sent; the case of the letters does not matter.
    let sent: usize = "error".chars().map(|ch| key(&mut session, &ch.to_string(), false).send.len()).sum();
    assert_eq!((sent, found(&session).as_str()), (0, "find: error_   4 of 4"));
    // The match in front is in the middle of the window: line 33, three lines of the history back.
    assert_eq!(session.terminal.text()[2], "line 33 with an Error here");
    assert_eq!(marked(&session), [(2, (16, 20, 3))]);
    // Enter goes to the match before, round the end; Shift+Enter comes back.
    key(&mut session, "Enter", false);
    assert_eq!((found(&session).as_str(), session.terminal.text()[2].as_str()), ("find: error_   3 of 4", "line 23 with an Error here"));
    (0..3).for_each(|_| drop(key(&mut session, "Enter", false)));
    assert_eq!(found(&session), "find: error_   4 of 4");
    key(&mut session, "Enter", true);
    assert_eq!((found(&session).as_str(), session.terminal.text()[2].as_str()), ("find: error_   1 of 4", "line 3 with an Error here"));
    // Nothing found says so; Escape closes the search and keys are the program's again.
    key(&mut session, "z", false);
    assert_eq!(found(&session), "find: errorz_   no matches");
    key(&mut session, "Escape", false);
    assert_eq!((session.status().finding, marked(&session).len()), (None, 0));
    assert_eq!(key(&mut session, "z", false).send, b"z");
}

#[test]
fn lines_too_long_for_a_narrower_screen_go_on_below_and_come_back() {
    let mut terminal = Terminal::new(4, 20).expect("a terminal");
    terminal.feed("abcdefghijklmnopqrstuvwxyz0123\r\nsecond ancho 宽宽\r\n> ".as_bytes());
    let before = terminal.text();
    assert_eq!(before, ["abcdefghijklmnopqrst", "uvwxyz0123", "second ancho 宽宽", ">"]);
    // Half as wide: every line goes on below, the oldest rows leave by the top, the cursor stays
    // after the prompt.
    terminal.resize(4, 10);
    assert_eq!(terminal.text(), ["uvwxyz0123", "second anc", "ho 宽宽", ">"]);
    assert_eq!((terminal.screen.row(), terminal.screen.col()), (3, 2));
    terminal.scroll_view(2, true);
    assert_eq!(terminal.text()[..2], ["abcdefghij", "klmnopqrst"]);
    // A width that would cut a wide character in two sends it whole to the next row.
    terminal.resize(4, 15);
    assert_eq!(terminal.text(), ["pqrstuvwxyz0123", "second ancho 宽", "宽", ">"]);
    assert_eq!((terminal.screen.row(), terminal.screen.col()), (3, 2));
    // Wide enough again: every line is whole, as it was written, and nothing is in the history.
    terminal.resize(4, 40);
    assert_eq!(terminal.text(), ["abcdefghijklmnopqrstuvwxyz0123", "second ancho 宽宽", ">", ""]);
    assert_eq!((terminal.screen.row(), terminal.screen.col()), (2, 2));
    terminal.scroll_view(5, true);
    assert_eq!(terminal.offset, 0);
    // And back to where it began.
    terminal.resize(4, 20);
    assert_eq!(terminal.text(), before);
    // What is written next goes after the prompt.
    terminal.feed(b"ok");
    assert_eq!(terminal.text()[3], "> ok");
}

#[test]
fn settings_are_read_line_by_line_and_what_is_wrong_is_said() {
    let text = "# my terminal\nfont = \"consola.ttf\"\nsize = 18   # bigger\nbackground = \"#FFFFFF\"\nforeground = \"#202020\"\ncolor1 = \"#cc0000\"\ncolour15 = \"#000000\"\n\nsize = 99\ncolor16 = \"#000000\"\nbackground = white\nnonsense\n";
    let (config, problems) = crate::config::parse(text);
    assert_eq!((config.font.as_deref(), config.size, config.background, config.foreground), (Some("consola.ttf"), Some(18), Some(0xFF_FFFF), Some(0x20_2020)));
    assert_eq!((config.colours[1], config.colours[15], config.colours[0]), (Some(0xCC_0000), Some(0), None));
    assert_eq!(problems.iter().map(|problem| problem.split(':').next().unwrap_or("")).collect::<Vec<_>>(), ["line 9", "line 10", "line 11", "line 12"]);
    let mut desk = Desk::default();
    desk.letters(config.size.unwrap_or(0));
    assert_eq!(desk.font(), 18);
    // The shell is a program and what it is started with; quotes keep a path with blanks whole.
    let shell = |text: &str| crate::config::parse(text).0.shell;
    assert_eq!(shell("shell = \"cmd.exe\""), Some(vec!["cmd.exe".to_string()]));
    assert_eq!(shell("shell = pwsh -NoLogo   # mine"), Some(vec!["pwsh".to_string(), "-NoLogo".to_string()]));
    assert_eq!(shell("shell = \"C:\\Program Files\\PowerShell\\7\\pwsh.exe\" -NoLogo"), Some(vec!["C:\\Program Files\\PowerShell\\7\\pwsh.exe".to_string(), "-NoLogo".to_string()]));
    assert_eq!((shell("size = 12"), crate::config::parse("shell = ").1.len()), (None, 1));
}

#[test]
fn a_double_click_picks_a_word_and_shift_picks_text_in_a_program_with_the_mouse() {
    let mut session = Session::new(4, 60).expect("a terminal");
    session.intent(Intent::Viewport { width: 600, height: 80, cell_width: 10, cell_height: 20 });
    session.output("open D:\\dev\\pacto/src-2.rs, (now) 宽宽 --flag=1".as_bytes());
    let pointer = |session: &mut Session, action, x| session.intent(Intent::Pointer { action, button: 0, x, y: 5 });
    let twice = |session: &mut Session, column: u32| {
        pointer(session, PointerAction::Twice, column * 10 + 5);
        pointer(session, PointerAction::Release, column * 10 + 5);
        session.copied().unwrap_or_default()
    };
    // A path is one word, with its signs; the comma after it is not part of it.
    assert_eq!(twice(&mut session, 8), "D:\\dev\\pacto/src-2.rs");
    assert_eq!(twice(&mut session, 26), ",");
    assert_eq!(twice(&mut session, 30), "now");
    // Either half of a wide character picks the word it is in; an option is picked whole.
    assert_eq!(twice(&mut session, 37), "宽宽");
    assert_eq!(twice(&mut session, 42), "--flag=1");
    // A program that asked for the mouse gets the presses, two of them for a double click.
    session.output(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(pointer(&mut session, PointerAction::Twice, 85).send, b"\x1b[<0;9;1M");
    assert_eq!(session.copied(), None);
    // With Shift down the pointer picks text and the program is told nothing.
    session.intent(Intent::Held { shift: true, ctrl: false });
    assert!(pointer(&mut session, PointerAction::Press, 5).send.is_empty());
    assert!(pointer(&mut session, PointerAction::Move, 35).send.is_empty());
    pointer(&mut session, PointerAction::Release, 35);
    assert_eq!(session.copied().as_deref(), Some("open"));
    session.intent(Intent::Held { shift: false, ctrl: false });
    assert_eq!(pointer(&mut session, PointerAction::Press, 5).send, b"\x1b[<0;1;1M");
}

#[test]
fn closing_one_terminal_asks_first_while_a_program_is_running_in_it() {
    let mut desk = Desk::default();
    let surface = |width, height| Intent::Surface { width, height, cell_width: 9, cell_height: 18, maximized: false };
    let press = |desk: &mut Desk, target, x, y| desk.intent(target, Intent::Mouse { action: PointerAction::Press, button: 0, x, y });
    let shows = |desk: &Desk, text: &str| desk.panel().expect("a measured window").labels.iter().any(|label| label.text.contains(text));
    let at = |desk: &Desk, wanted: Hit| {
        let panel = desk.panel().expect("a measured window");
        (0..400).step_by(3).flat_map(|x| (0..540).step_by(3).map(move |y| (x, y))).find(|(x, y)| panel.hit(*x, *y) == Some(wanted))
    };
    let status = |desk: &Desk| desk.workspace(1).and_then(|workspace| workspace.chrome()).map(|chrome| (chrome.alert, chrome.left)).expect("a window");
    let tab_close = |desk: &Desk, id: u32| desk.workspace(1).and_then(|workspace| workspace.chrome()).and_then(|chrome| chrome.tabs.iter().find(|tab| tab.id == id).map(|tab| (tab.close.x + 2, tab.close.y + 2))).expect("a tab");
    let sample = |processes| Sample { busy: 0, wall: 10_000_000, cores: 8, memory: 0, processes };
    let key = |key: &str| Intent::Key { key: key.to_string(), ctrl: false, alt: false, shift: false };
    desk.start();
    desk.intent(Target::Terminal(1), surface(1000, 600));
    desk.intent(Target::Terminal(1), Intent::NewTab);
    desk.intent(Target::Terminal(1), Intent::NewTab);
    desk.intent(Target::Main, surface(400, 540));
    // Tab 1 is a shell doing nothing, tabs 2 and 3 have programs in them.
    desk.usage(1, 1, sample(2));
    desk.usage(1, 2, sample(5));
    desk.usage(1, 3, sample(4));

    // From its tab: the first press asks on the status line, Escape keeps the tab.
    let (x, y) = tab_close(&desk, 2);
    assert!(press(&mut desk, Target::Terminal(1), x, y).effects.iter().all(|(_, effects)| effects.close.is_empty()));
    assert_eq!(status(&desk), (true, "A program is running here. Close again to end it, Esc to keep it.".to_string()));
    desk.intent(Target::Terminal(1), key("Escape"));
    assert!(!status(&desk).0);
    // Asked again, a second press on the same place closes it.
    press(&mut desk, Target::Terminal(1), x, y);
    let closed = press(&mut desk, Target::Terminal(1), x, y);
    assert_eq!(closed.effects.iter().flat_map(|(_, effects)| effects.close.clone()).collect::<Vec<_>>(), [2]);
    assert!(!status(&desk).0);
    // A shell doing nothing closes at once.
    let (x, y) = tab_close(&desk, 1);
    assert_eq!(press(&mut desk, Target::Terminal(1), x, y).effects.iter().flat_map(|(_, effects)| effects.close.clone()).collect::<Vec<_>>(), [1]);

    // From its card in the main window: the question is there, with the name of the terminal.
    // The way to close a card shows while the pointer is on it.
    let (over_x, over_y) = at(&desk, Hit::Row { window: 1, tab: 3 }).expect("a card");
    desk.intent(Target::Main, Intent::Mouse { action: PointerAction::Move, button: 0, x: over_x, y: over_y });
    let (x, y) = at(&desk, Hit::CloseRow { window: 1, tab: 3 }).expect("a way to close the card");
    assert!(press(&mut desk, Target::Main, x, y).close.is_empty());
    assert!(shows(&desk, "has a program running.") && shows(&desk, "Close") && !shows(&desk, "Close all"));
    let (no_x, no_y) = at(&desk, Hit::Cancel).expect("a way to say no");
    press(&mut desk, Target::Main, no_x, no_y);
    assert!(!shows(&desk, "program running") && desk.workspace(1).is_some());
    desk.intent(Target::Main, Intent::Mouse { action: PointerAction::Move, button: 0, x, y });
    press(&mut desk, Target::Main, x, y);
    let (yes_x, yes_y) = at(&desk, Hit::Confirm).expect("a way to say yes");
    // It was the last terminal of its window: the window goes with it.
    assert_eq!(press(&mut desk, Target::Main, yes_x, yes_y).close, [1]);
    assert!(!shows(&desk, "program running"));
}

fn page(reader: &crate::Reader) -> Vec<String> {
    let text = |cells: &Vec<crate::grid::Cell>| cells.iter().filter(|cell| cell.flags & crate::grid::CONTINUATION == 0).map(|cell| cell.ch).collect::<String>().trim_end().to_string();
    (0..reader.rows()).map_while(|row| reader.line(row).map(text)).collect()
}

const PAGE: &str = "# Title\n\nSome *soft* and **strong** text with `code` and a [link](docs/other.md#part) to follow, long enough to go on to a second row of the panel.\n\n- first\n- second\n  1. inner\n\n> quoted\n\n| Name | Size |\n|------|------|\n| a.rs | 12 |\n\n```rust\n// note\nfn main() { let x = \"s\"; }\n```\n\n---\n";

#[test]
fn markdown_is_laid_out_for_reading() {
    use crate::grid::{Color, BOLD, UNDERLINE};
    let mut reader = crate::Reader::new("C:\\work\\README.md", PAGE, None);
    reader.fit(40, 60);
    let rows = page(&reader);
    let at = |start: &str| rows.iter().position(|row| row.starts_with(start)).unwrap_or_else(|| panic!("no row starts with {start:?} in {rows:#?}"));
    // A title is bold, in the colour of the theme, with a line under it.
    assert_eq!((rows[0].as_str(), rows[1].as_str(), rows[2].as_str()), ("Title", "═════", ""));
    let title = reader.line(0).expect("a row")[0];
    assert_eq!((title.fg, title.flags & BOLD), (Color::Indexed(4), BOLD));
    // A paragraph goes on to the next row between words, never past the width.
    let first = at("Some soft");
    assert!(rows[first + 1].starts_with(char::is_alphanumeric) && rows.iter().all(|row| row.chars().count() <= 40));
    let cells = reader.line(first as u16).expect("a row");
    assert_eq!((cells[5].fg, cells[14].flags & BOLD), (Color::Indexed(5), BOLD));
    let link = (0..reader.rows()).find_map(|row| Some((row, reader.line(row)?.iter().position(|cell| cell.flags & UNDERLINE != 0)?))).expect("a link");
    assert!(reader.links(link.1 as u16, link.0) && !reader.links(0, first as u16));
    // Lists, quotes and tables keep their shape.
    assert_eq!((rows[at("• first")].as_str(), rows[at("• second")].as_str(), rows[at("  1. inner")].as_str()), ("• first", "• second", "  1. inner"));
    assert_eq!(rows[at("▎ quoted")], "▎ quoted");
    let table = at(" Name");
    assert_eq!((rows[table].as_str(), rows[table + 1].as_str(), rows[table + 2].as_str()), (" Name │ Size", "──────┼─────", " a.rs │ 12"));
    // A block of code has its own background across the panel, and the colours of its language.
    let code = at("  // note");
    let (note, body) = (reader.line(code as u16).expect("a row"), reader.line(code as u16 + 1).expect("a row"));
    assert_eq!((note[2].fg, note[39].bg, body[2].fg, body[23].fg), (Color::Indexed(8), Color::Indexed(0), Color::Indexed(5), Color::Indexed(2)));
    assert!(rows.last().is_some_and(|row| row.starts_with("────")));

    // The same page on a narrower panel takes more rows; following the link names its file.
    let wide = rows.len();
    reader.fit(24, 60);
    assert!(page(&reader).len() > wide);
    reader.fit(40, 60);
    use PointerAction::{Press, Release};
    assert_eq!(reader.pointer(Press, 0, link.1 as u16, link.0).open, None);
    assert_eq!(reader.pointer(Release, 0, link.1 as u16, link.0).open.as_deref(), Some("docs/other.md#part"));
}

#[test]
fn code_is_read_with_numbers_and_the_panel_never_leaves_the_text() {
    use crate::grid::Color;
    let text: String = (1..=300).map(|line| format!("let value_{line} = {line}; // line {line}\n")).collect();
    let mut reader = crate::Reader::new("src/main.rs", &text, Some(120));
    reader.fit(60, 20);
    let rows = page(&reader);
    // It opens on the line asked for, a third of the way down, each line with its number.
    assert!(rows.iter().any(|row| row.starts_with("120  let value_120")) && rows[0].starts_with("114  "));
    let cells = reader.line(0).expect("a row");
    assert_eq!((cells[0].fg, cells[5].fg), (Color::Indexed(8), Color::Indexed(5)));
    // The wheel and the keys stop at both ends.
    reader.wheel(10_000);
    assert!(page(&reader)[0].starts_with("  1  let value_1 "));
    assert_eq!(reader.thumb(400).map(|(start, _)| start), Some(0));
    reader.key("End", false, false);
    let last = page(&reader);
    assert!(last.len() == 20 && last[19].starts_with("300  "));
    assert_eq!(reader.thumb(400).map(|(start, length)| start + length), Some(400));
    reader.key("PageUp", false, false);
    assert!(page(&reader)[0].starts_with("262  "));
    // A search goes to its matches, round and round, and Escape closes it before the panel.
    reader.key("Home", false, false);
    reader.key("F", true, true);
    "value_25".chars().for_each(|ch| drop(reader.key(&ch.to_string(), false, false)));
    assert_eq!(reader.title(), "find: value_25_   1 of 11");
    assert!(page(&reader).iter().any(|row| row.starts_with(" 25  ")));
    reader.key("Enter", false, true);
    assert_eq!(reader.title(), "find: value_25_   11 of 11");
    assert!(page(&reader).iter().any(|row| row.starts_with("259  ")));
    assert!((0..20).any(|row| reader.marks(row).iter().any(|mark| mark.2 == 3)));
    assert!(!reader.key("Escape", false, false).close && reader.title() == "main.rs");
    assert!(reader.key("Escape", false, false).close);
    // Text is picked by dragging and copied with the right button; twice picks a word.
    use PointerAction::{Move, Press, Release, Twice};
    reader.key("Home", false, false);
    reader.pointer(Press, 0, 5, 0);
    reader.pointer(Move, 0, 15, 1);
    reader.pointer(Release, 0, 15, 1);
    assert_eq!(reader.marks(0), [(5, 59, 1)]);
    assert_eq!(reader.pointer(Press, 2, 0, 0).copy.as_deref(), Some("let value_1 = 1; // line 1\r\nlet value_2"));
    // A line that took two rows is copied as the one line it is.
    let mut folded = crate::Reader::new("notes.txt", &format!("{}\nshort\n", "x".repeat(50)), None);
    folded.fit(30, 10);
    folded.pointer(Press, 0, 0, 0);
    folded.pointer(Move, 0, 29, 2);
    folded.pointer(Release, 0, 29, 2);
    assert_eq!(folded.pointer(Press, 2, 0, 0).copy, Some(format!("{}\r\nshort", "x".repeat(50))));
    reader.pointer(Twice, 0, 11, 2);
    assert_eq!(reader.pointer(Press, 2, 0, 0).copy.as_deref(), Some("value_3"));
    // A line longer than the panel goes on below, under the text and not under the numbers.
    let mut long = crate::Reader::new("notes.txt", &format!("{}\nshort\n", "x".repeat(50)), None);
    long.fit(30, 10);
    assert_eq!(page(&long), [format!("1  {}", "x".repeat(27)), format!("   {}", "x".repeat(23)), "2  short".to_string()]);
    // Languages with no grammar of their own still get colours.
    let mut pacto = crate::Reader::new("usage.pacto", "// what\nop load(busy: u64) -> (load: u32)\n", None);
    pacto.fit(60, 10);
    assert_eq!((pacto.line(0).expect("a row")[3].fg, pacto.line(1).expect("a row")[3].fg), (Color::Indexed(8), Color::Indexed(5)));
}

#[test]
fn a_file_is_named_with_or_without_a_line() {
    use crate::reader::target;
    assert_eq!(target("src/main.rs"), ("src/main.rs".to_string(), None));
    assert_eq!(target("src/main.rs:42"), ("src/main.rs".to_string(), Some(42)));
    assert_eq!(target("src/main.rs:42:7:"), ("src/main.rs".to_string(), Some(42)));
    assert_eq!(target("C:\\work\\a.md"), ("C:\\work\\a.md".to_string(), None));
    assert_eq!(target("D:\\x\\lib.rs:9,"), ("D:\\x\\lib.rs".to_string(), Some(9)));
}

#[test]
fn the_window_is_divided_between_the_terminal_and_the_file_beside_it() {
    let mut workspace = Workspace::default();
    let surface = Intent::Surface { width: 1000, height: 600, cell_width: 10, cell_height: 20, maximized: false };
    let mouse = |workspace: &mut Workspace, action, button, x, y| workspace.intent(Intent::Mouse { action, button, x, y });
    use PointerAction::{Move, Press, Release};
    use crate::Part;
    let opened = workspace.intent(surface.clone());
    let (_, rows, whole) = opened.open.expect("a first tab");
    assert!(workspace.chrome().expect("a window").reading.is_none());

    // A file beside it: the terminal is told it is narrower, and both keep their least.
    let text: String = (1..=200).map(|line| format!("line {line}\n\n")).collect::<String>() + "see [other](sub/other.md)\n";
    let shown = workspace.show("C:\\work\\notes.md", &text, None);
    let (_, _, narrow) = shown.resize[0];
    assert!(narrow < whole && narrow >= 20 && shown.resize[0].1 == rows);
    let chrome = workspace.chrome().expect("a window");
    let panel = chrome.reading.clone().expect("a panel");
    assert_eq!((panel.title.as_str(), panel.focused), ("notes.md", false));
    assert!(chrome.cells.x + chrome.cells.width <= panel.divider.x && panel.divider.x + panel.divider.width <= panel.text.x);
    assert_eq!(chrome.part(panel.text.x + 5, panel.text.y + 5), Some(Part::Reading));
    assert_eq!(chrome.part(panel.divider.x + 2, panel.text.y + 5), Some(Part::Divider));
    assert_eq!(chrome.part(chrome.cells.x + 5, chrome.cells.y + 5), Some(Part::Cells));

    // The wheel over the panel moves the file, not the terminal; a press there gives it the keys.
    let top = |workspace: &Workspace| page(workspace.reader().expect("a file"))[0].clone();
    mouse(&mut workspace, Move, 0, panel.text.x + 5, panel.text.y + 5);
    assert!(workspace.intent(Intent::Wheel { lines: -6 }).send.is_empty());
    assert_eq!(top(&workspace), "line 4");
    let key = |key: &str| Intent::Key { key: key.to_string(), ctrl: false, alt: false, shift: false };
    assert!(!workspace.intent(key("a")).send.is_empty());
    mouse(&mut workspace, Press, 0, panel.text.x + 5, panel.text.y + 5);
    mouse(&mut workspace, Release, 0, panel.text.x + 5, panel.text.y + 5);
    assert!(workspace.chrome().expect("a window").reading.expect("a panel").focused);
    assert!(workspace.intent(key("End")).send.is_empty());
    // Following a link asks for its file, counted from the folder of the one being read.
    let last = workspace.reader().expect("a file").rows() - 1;
    assert_eq!(page(workspace.reader().expect("a file"))[usize::from(last)], "see other");
    let (x, y) = (panel.text.x + 55, panel.text.y + u32::from(last) * 20 + 5);
    mouse(&mut workspace, Press, 0, x, y);
    let read = mouse(&mut workspace, Release, 0, x, y).read.expect("a file to read");
    assert_eq!((read.path.as_str(), read.base.as_deref(), read.tab), ("sub/other.md", Some("C:\\work"), None));
    // A press on the terminal gives the keys back.
    mouse(&mut workspace, Press, 0, chrome.cells.x + 5, chrome.cells.y + 5);
    mouse(&mut workspace, Release, 0, chrome.cells.x + 5, chrome.cells.y + 5);
    assert!(!workspace.intent(key("a")).send.is_empty());

    // Dragging the line between them gives the panel more room, and stops at the least.
    mouse(&mut workspace, Press, 0, panel.divider.x + 2, panel.text.y + 50);
    let dragged = mouse(&mut workspace, Move, 0, 300, panel.text.y + 50);
    assert!(dragged.resize[0].2 < narrow);
    let most = mouse(&mut workspace, Move, 0, 20, panel.text.y + 50);
    assert_eq!(most.resize[0].2, 20);
    mouse(&mut workspace, Release, 0, 20, panel.text.y + 50);
    assert!(mouse(&mut workspace, Move, 0, 600, panel.text.y + 50).resize.is_empty());

    // A window too narrow for both shows the terminal alone, and the panel comes back with room.
    assert_eq!(workspace.intent(Intent::Surface { width: 380, height: 600, cell_width: 10, cell_height: 20, maximized: false }).resize[0].2, 36);
    assert!(workspace.chrome().expect("a window").reading.is_none());
    workspace.intent(surface);
    // Closing it gives the terminal the whole window again.
    let close = workspace.chrome().expect("a window").reading.expect("a panel").close;
    assert_eq!(mouse(&mut workspace, Press, 0, close.x + 2, close.y + 2).resize[0].2, whole);
    assert!(workspace.reader().is_none() && workspace.chrome().expect("a window").reading.is_none());
}

#[test]
fn a_file_is_opened_from_the_terminal_by_its_name() {
    let mut workspace = Workspace::default();
    workspace.intent(Intent::Surface { width: 1000, height: 600, cell_width: 10, cell_height: 20, maximized: false });
    let cells = workspace.chrome().expect("a window").cells;
    workspace.output(1, b"error at src\\lib.rs:42:7: wrong\r\nplain words\r\n");
    let press = |workspace: &mut Workspace, column: u32, row: u32| workspace.intent(Intent::Mouse { action: PointerAction::Press, button: 0, x: cells.x + column * 10 + 5, y: cells.y + row * 20 + 5 });
    // A press alone is the terminal's; with Control down on the name of a file it asks for the file.
    assert_eq!(press(&mut workspace, 12, 0).read, None);
    workspace.intent(Intent::Mouse { action: PointerAction::Release, button: 0, x: cells.x, y: cells.y });
    workspace.intent(Intent::Held { shift: false, ctrl: true });
    let read = press(&mut workspace, 12, 0).read.expect("a file to read");
    assert_eq!((read.path.as_str(), read.line, read.tab, read.base), ("src\\lib.rs", Some(42), Some(1), None));
    assert_eq!(press(&mut workspace, 2, 1).read, None);
    // A program asks for one with this terminal's own sequence.
    assert_eq!(workspace.wanted(), None);
    workspace.output(1, b"\x1b]7770;read;D:\\docs\\plan.md:12\x07");
    let asked = workspace.wanted().expect("a file to read");
    assert_eq!((asked.path.as_str(), asked.line, asked.tab), ("D:\\docs\\plan.md", Some(12), Some(1)));
    assert_eq!(workspace.wanted(), None);
}
