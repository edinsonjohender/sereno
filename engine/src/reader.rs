//! A file read beside the terminal: Markdown laid out for reading, code with its colours.
//!
//! The engine is handed the text of a file and the size of the panel, and answers with rows of
//! cells, the same cells a terminal is made of, so that the interface draws both alike. Colours
//! are the theme's sixteen, by number: a file looks like the rest of the window whatever the
//! theme. How far the text is scrolled and where it goes to show a line is the proved core's.

use crate::grid::{Cell, Color, Line, BOLD, CONTINUATION, STRIKE, UNDERLINE, WIDE};
use crate::session::PointerAction;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;
use std::sync::OnceLock;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};
use syntect::util::LinesWithEndings;
use sereno_core::{finding, reading, roster, selection};
use unicode_width::UnicodeWidthChar;

/// The most the proved core takes as a count of lines.
const MOST: u32 = 10_000_000;
/// Past this many bytes a file is shown without colours: giving them would take too long.
const MOST_COLOURED: usize = 400_000;
/// The most lines one selection is copied from.
const MOST_COPIED: u64 = 20_000;

const QUIET: Color = Color::Indexed(8);
const RAISED: Color = Color::Indexed(0);

#[derive(Clone, Copy, PartialEq)]
struct Style {
    fg: Color,
    bg: Color,
    flags: u8,
    /// Which of the links of the page this text is.
    link: Option<u16>,
}

const PLAIN: Style = Style { fg: Color::Default, bg: Color::Default, flags: 0, link: None };

fn tinted(fg: Color) -> Style {
    Style { fg, ..PLAIN }
}

type Run = (String, Style);
type Styled = (Cell, Option<u16>);

/// A piece of the page before it is fitted to a width.
enum Block {
    /// Text that goes on to the next row when it does not fit. `first` is put before its first
    /// row and `rest` before the others; `fill` is the colour behind the whole of its rows;
    /// `hard` text is cut where the row ends, not between words; `source` is its line in the file.
    Flow { first: Vec<Run>, rest: Vec<Run>, runs: Vec<Run>, fill: Color, hard: bool, source: Option<u32> },
    /// Rows of cells; the first row is the head.
    Table(Vec<Vec<Vec<Run>>>),
    Rule,
}

fn cells(runs: &[Run]) -> Vec<Styled> {
    let mut out = Vec::new();
    for (text, style) in runs {
        for ch in text.chars() {
            let cell = Cell { ch, fg: style.fg, bg: style.bg, flags: style.flags };
            match ch.width() {
                Some(2) => {
                    out.push((Cell { flags: style.flags | WIDE, ..cell }, style.link));
                    out.push((Cell { ch: ' ', flags: style.flags | CONTINUATION, ..cell }, style.link));
                }
                Some(1) => out.push((cell, style.link)),
                // What takes no room is not shown.
                _ => {}
            }
        }
    }
    out
}

/// Cuts cells into rows of at most `room`, between words unless `hard`.
fn wrap(content: Vec<Styled>, room: usize, hard: bool) -> Vec<Vec<Styled>> {
    let room = room.max(2);
    let (mut rows, mut start) = (Vec::new(), 0);
    while content.len() - start > room {
        let mut cut = start + room;
        // A character two columns wide is not cut in half.
        if content[cut].0.flags & CONTINUATION != 0 {
            cut -= 1;
        }
        let mut next = cut;
        let space = (start + 1..=cut).rev().find(|&at| content[at].0.ch == ' ' && content[at].0.flags & CONTINUATION == 0);
        if let (false, Some(space)) = (hard, space) {
            (cut, next) = (space, space + 1);
        }
        rows.push(content[start..cut].to_vec());
        start = next;
    }
    rows.push(content[start..].to_vec());
    rows
}

/// A page fitted to a width.
#[derive(Default)]
struct Laid {
    lines: Vec<Line>,
    /// Where the links are: a row, the columns it takes, both counted, and which link.
    links: Vec<(usize, u16, u16, u16)>,
    /// For a file of code, the row each of its lines starts on.
    starts: Vec<usize>,
    /// For each row, whether it goes on from the row before: 1 cut where the row ended, 2 cut
    /// between two words. 0 is a row that starts its own line.
    joins: Vec<u8>,
    /// For a file of code, the columns the numbers of its lines take: they are not its text.
    inset: usize,
}

impl Laid {
    fn push(&mut self, row: Vec<Styled>, fill: Color, cols: usize) {
        let index = self.lines.len();
        let mut line: Line = Vec::with_capacity(cols);
        let mut open: Option<(u16, u16, u16)> = None;
        for (col, (cell, link)) in row.into_iter().take(cols).enumerate() {
            let col = col as u16;
            open = match (open, link) {
                (Some((from, _, id)), Some(now)) if id == now => Some((from, col, id)),
                (was, now) => {
                    self.links.extend(was.map(|(from, to, id)| (index, from, to, id)));
                    now.map(|id| (col, col, id))
                }
            };
            line.push(cell);
        }
        self.links.extend(open.map(|(from, to, id)| (index, from, to, id)));
        if fill != Color::Default {
            line.resize(cols, Cell::blank(fill));
        }
        self.lines.push(line);
    }
}

fn table(rows: &[Vec<Vec<Run>>], cols: usize, laid: &mut Laid) {
    let rows: Vec<Vec<Vec<Styled>>> = rows.iter().map(|row| row.iter().map(|cell| cells(cell)).collect()).collect();
    let count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if count == 0 {
        return;
    }
    let widest = |column: usize| rows.iter().filter_map(|row| row.get(column)).map(Vec::len).max().unwrap_or(0).max(1);
    let mut widths: Vec<usize> = (0..count).map(widest).collect();
    // A table wider than the panel has its widest columns narrowed, and their text cut.
    let room = cols.saturating_sub(1 + 3 * (count - 1));
    while widths.iter().sum::<usize>() > room {
        let Some(column) = (0..count).max_by_key(|&column| widths[column]).filter(|&column| widths[column] > 3) else { break };
        widths[column] -= 1;
    }
    let blank = (Cell::blank(Color::Default), None);
    let drawn = |ch: char| (Cell { ch, fg: QUIET, bg: Color::Default, flags: 0 }, None);
    for (index, row) in rows.iter().enumerate() {
        let mut out = vec![blank];
        for (column, &width) in widths.iter().enumerate() {
            if column > 0 {
                out.extend([blank, drawn('│'), blank]);
            }
            let mut cell: Vec<Styled> = row.get(column).cloned().unwrap_or_default();
            if cell.len() > width {
                cell.truncate(width - 1);
                if cell.last().is_some_and(|(last, _)| last.flags & WIDE != 0) {
                    cell.pop();
                }
                cell.push(drawn('…'));
            }
            if index == 0 {
                cell.iter_mut().for_each(|(cell, _)| cell.flags |= BOLD);
            }
            cell.resize(width, blank);
            out.extend(cell);
        }
        laid.push(out, Color::Default, cols);
        if index == 0 {
            let mut under = vec![drawn('─')];
            for (column, &width) in widths.iter().enumerate() {
                if column > 0 {
                    under.extend([drawn('─'), drawn('┼'), drawn('─')]);
                }
                under.extend(std::iter::repeat_n(drawn('─'), width));
            }
            laid.push(under, Color::Default, cols);
        }
    }
}

fn lay(blocks: &[Block], cols: u16) -> Laid {
    let cols = usize::from(cols.max(4));
    let mut laid = Laid::default();
    for block in blocks {
        match block {
            Block::Rule => laid.push(vec![(Cell { ch: '─', fg: QUIET, bg: Color::Default, flags: 0 }, None); cols], Color::Default, cols),
            Block::Table(rows) => table(rows, cols, &mut laid),
            Block::Flow { first, rest, runs, fill, hard, source } => {
                let (first, rest) = (cells(first), cells(rest));
                if source.is_some() {
                    laid.starts.push(laid.lines.len());
                    laid.inset = first.len();
                }
                let room = cols.saturating_sub(first.len().max(rest.len()));
                for (index, row) in wrap(cells(runs), room, *hard).into_iter().enumerate() {
                    let mut whole = if index == 0 { first.clone() } else { rest.clone() };
                    whole.extend(row);
                    laid.joins.resize(laid.lines.len(), 0);
                    laid.joins.push(match (index, hard) {
                        (0, _) => 0,
                        (_, true) => 1,
                        (_, false) => 2,
                    });
                    laid.push(whole, *fill, cols);
                }
            }
        }
    }
    laid
}

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// The colour of the theme a kind of text is given, by the name grammars give that kind.
/// The first name that fits is taken: the longer names come before the ones they begin with.
const PAINT: [(&str, Option<u8>, u8); 19] = [
    ("comment", Some(8), 0),
    ("string", Some(2), 0),
    ("constant.character.escape", Some(6), 0),
    ("constant", Some(3), 0),
    ("keyword.operator", None, 0),
    ("keyword", Some(5), 0),
    ("storage", Some(5), 0),
    ("entity.name.function", Some(4), 0),
    ("support.function", Some(4), 0),
    ("entity.name.tag", Some(1), 0),
    ("entity.other.attribute-name", Some(3), 0),
    ("entity.name", Some(6), 0),
    ("support.type", Some(6), 0),
    ("support.class", Some(6), 0),
    ("variable.language", Some(1), 0),
    ("markup.heading", Some(4), BOLD),
    ("markup.bold", None, BOLD),
    ("markup.raw", Some(3), 0),
    ("markup.underline.link", Some(4), UNDERLINE),
];

fn paint(stack: &ScopeStack, known: &mut HashMap<Scope, Option<Style>>) -> Style {
    let named = |scope: &Scope| {
        let name = scope.build_string();
        let found = PAINT.iter().find(|(prefix, ..)| name.starts_with(prefix))?;
        Some(Style { fg: found.1.map_or(Color::Default, Color::Indexed), flags: found.2, ..PLAIN })
    };
    // The innermost kind that has a colour gives it.
    stack.as_slice().iter().rev().find_map(|scope| *known.entry(*scope).or_insert_with(|| named(scope))).unwrap_or(PLAIN)
}

fn add(runs: &mut Vec<Run>, text: &str, style: Style) {
    let text = text.trim_end_matches(['\n', '\r']);
    match runs.last_mut() {
        _ if text.is_empty() => {}
        Some((before, same)) if *same == style => before.push_str(text),
        _ => runs.push((text.to_string(), style)),
    }
}

/// Colours for a language no grammar is had for: its comments, its text in quotes, its numbers
/// and its own words.
fn simple(text: &str, comment: &str, words: &[&str]) -> Vec<Vec<Run>> {
    let line = |line: &str| {
        let (mut runs, mut rest) = (Vec::new(), line);
        while let Some(first) = rest.chars().next() {
            let until = |stop: fn(char) -> bool| rest.find(stop).unwrap_or(rest.len());
            let (length, colour) = if rest.starts_with(comment) {
                (rest.len(), Some(8))
            } else if first == '"' {
                (rest[1..].find('"').map_or(rest.len(), |end| end + 2), Some(2))
            } else if first.is_ascii_digit() {
                (until(|ch| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')), Some(3))
            } else if first.is_alphabetic() || first == '_' {
                let length = until(|ch| !(ch.is_alphanumeric() || ch == '_'));
                (length, words.contains(&&rest[..length]).then_some(5))
            } else {
                (first.len_utf8(), None)
            };
            add(&mut runs, &rest[..length], tinted(colour.map_or(Color::Default, Color::Indexed)));
            rest = &rest[length..];
        }
        runs
    };
    text.lines().map(line).collect()
}

const PACTO: [&str; 24] = [
    "module", "op", "requires", "ensures", "uses", "where", "value", "type", "entity", "observes", "effects", "errors", "if", "else", "let", "true",
    "false", "bool", "u8", "u16", "u32", "u64", "i32", "i64",
];

/// The lines of a text with the colours of its language. `token` is the ending of a file's
/// name, or the name of a language.
fn highlight(text: &str, token: &str) -> Vec<Vec<Run>> {
    let token = token.to_ascii_lowercase();
    let plain = || text.lines().map(|line| vec![(line.to_string(), PLAIN)]).collect();
    let token = match token.as_str() {
        "pacto" => return simple(text, "//", &PACTO),
        "toml" | "ini" | "conf" | "lock" => return simple(text, "#", &["true", "false"]),
        _ if text.len() > MOST_COLOURED => return plain(),
        "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "typescript" | "javascript" => "js",
        "rust" => "rs",
        "python" => "py",
        "shell" | "bash" | "zsh" | "console" => "sh",
        "yml" => "yaml",
        "jsonc" | "json5" => "json",
        "cmd" => "bat",
        "c++" | "cc" | "hpp" => "cpp",
        "golang" => "go",
        "csharp" => "cs",
        "markdown" => "md",
        other => other,
    };
    let set = syntaxes();
    let Some(syntax) = set.find_syntax_by_token(token) else { return plain() };
    let (mut state, mut stack, mut known) = (ParseState::new(syntax), ScopeStack::new(), HashMap::new());
    let mut lines = Vec::new();
    for line in LinesWithEndings::from(text) {
        let (mut runs, mut at) = (Vec::new(), 0);
        for (offset, change) in state.parse_line(line, set).unwrap_or_default() {
            if let Some(piece) = line.get(at..offset).filter(|piece| !piece.is_empty()) {
                add(&mut runs, piece, paint(&stack, &mut known));
                at = offset;
            }
            let _ = stack.apply(&change);
        }
        add(&mut runs, line.get(at..).unwrap_or(""), paint(&stack, &mut known));
        lines.push(runs);
    }
    lines
}

/// A file of code: every line with its number.
fn code(text: &str, token: &str) -> Vec<Block> {
    let lines = highlight(text, token);
    let digits = reading::gutter((lines.len() as u32).min(MOST)).unwrap_or(8) as usize;
    let numbered = |(index, runs): (usize, Vec<Run>)| Block::Flow {
        first: vec![(format!("{:>digits$}  ", index + 1), tinted(QUIET))],
        rest: vec![(" ".repeat(digits + 2), PLAIN)],
        runs,
        fill: Color::Default,
        hard: true,
        source: Some(index as u32 + 1),
    };
    lines.into_iter().enumerate().map(numbered).collect()
}

/// What is put before the rows of everything inside a quote or an item of a list.
struct Prefix {
    first: Vec<Run>,
    rest: Vec<Run>,
    used: bool,
}

/// A page of Markdown as it is being read.
#[derive(Default)]
struct Page {
    blocks: Vec<Block>,
    targets: Vec<String>,
    runs: Vec<Run>,
    bold: u32,
    soft: u32,
    struck: u32,
    link: Option<u16>,
    stack: Vec<Prefix>,
    /// The lists that are open: the number of the next item, for the numbered ones.
    lists: Vec<Option<u64>>,
    /// The language and the text of the block of code being read.
    code: Option<(String, String)>,
    table: Option<Vec<Vec<Vec<Run>>>>,
    /// The last thing put on the page was an empty row.
    gap: bool,
}

impl Page {
    fn style(&self) -> Style {
        let mut style = PLAIN;
        if self.bold > 0 {
            style.flags |= BOLD;
        }
        if self.soft > 0 {
            style.fg = Color::Indexed(5);
        }
        if self.struck > 0 {
            style.flags |= STRIKE;
        }
        if let Some(link) = self.link {
            style = Style { fg: Color::Indexed(4), flags: style.flags | UNDERLINE, link: Some(link), ..style };
        }
        style
    }

    /// `inset` is put before every row of the text, after what the quotes and lists put there.
    fn flow(&mut self, runs: Vec<Run>, fill: Color, inset: Option<Run>) {
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for prefix in &mut self.stack {
            first.extend(if prefix.used { prefix.rest.clone() } else { prefix.first.clone() });
            rest.extend(prefix.rest.clone());
            prefix.used = true;
        }
        // Text with an inset is code: it is cut where the row ends, not between words.
        let hard = inset.is_some();
        first.extend(inset.clone());
        rest.extend(inset);
        self.blocks.push(Block::Flow { first, rest, runs, fill, hard, source: None });
        self.gap = false;
    }

    /// The text gathered so far becomes a paragraph.
    fn flush(&mut self) {
        if !self.runs.is_empty() {
            let runs = std::mem::take(&mut self.runs);
            self.flow(runs, Color::Default, None);
        }
    }

    /// An empty row, unless there is one already.
    fn blank(&mut self) {
        if self.gap || self.blocks.is_empty() {
            return;
        }
        let rest: Vec<Run> = self.stack.iter().flat_map(|prefix| prefix.rest.clone()).collect();
        self.blocks.push(Block::Flow { first: rest.clone(), rest, runs: Vec::new(), fill: Color::Default, hard: false, source: None });
        self.gap = true;
    }

    /// Takes back the empty row at the end, to put it again outside what is being closed.
    fn ungap(&mut self) {
        if std::mem::take(&mut self.gap) {
            self.blocks.pop();
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::BlockQuote(_) => {
                self.flush();
                let bar = vec![("▎ ".to_string(), tinted(QUIET))];
                self.stack.push(Prefix { first: bar.clone(), rest: bar, used: false });
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info.split([' ', ',']).next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((language, String::new()));
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
            }
            Tag::Item => {
                self.flush();
                let mark = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}. ", *number - 1)
                    }
                    _ => "• ".to_string(),
                };
                let rest = vec![(" ".repeat(mark.chars().count()), PLAIN)];
                self.stack.push(Prefix { first: vec![(mark, tinted(Color::Indexed(4)))], rest, used: false });
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Some(Vec::new());
            }
            Tag::TableHead | Tag::TableRow => self.table.iter_mut().for_each(|table| table.push(Vec::new())),
            Tag::Emphasis => self.soft += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.struck += 1,
            Tag::Link { dest_url, .. } => {
                self.link = u16::try_from(self.targets.len()).ok();
                self.targets.push(dest_url.to_string());
            }
            Tag::Image { .. } => self.runs.push(("[image: ".to_string(), tinted(QUIET))),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => {
                self.flush();
                self.blank();
            }
            TagEnd::Heading(level) => {
                let level = level as u8;
                let mut runs = std::mem::take(&mut self.runs);
                let accent = Color::Indexed(if level <= 2 { 4 } else { 6 });
                runs.iter_mut().for_each(|(_, style)| *style = Style { fg: if style.fg == Color::Default { accent } else { style.fg }, flags: style.flags | BOLD, ..*style });
                let width = cells(&runs).len();
                self.flow(runs, Color::Default, None);
                if level <= 2 {
                    let under = if level == 1 { "═" } else { "─" };
                    self.flow(vec![(under.repeat(width), tinted(QUIET))], Color::Default, Some((String::new(), PLAIN)));
                }
                self.blank();
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.ungap();
                self.stack.pop();
                self.blank();
            }
            TagEnd::CodeBlock => {
                let Some((language, text)) = self.code.take() else { return };
                for runs in highlight(&text.replace('\t', "    "), &language) {
                    let line = runs.into_iter().map(|(text, style)| (text, Style { bg: RAISED, ..style })).collect();
                    self.flow(line, RAISED, Some(("  ".to_string(), Style { bg: RAISED, ..PLAIN })));
                }
                self.blank();
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                if self.lists.is_empty() {
                    self.blank();
                }
            }
            TagEnd::Item => {
                self.flush();
                self.stack.pop();
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.runs);
                self.table.iter_mut().filter_map(|table| table.last_mut()).for_each(|row| row.push(cell.clone()));
            }
            TagEnd::Table => {
                if let Some(rows) = self.table.take() {
                    self.blocks.push(Block::Table(rows));
                    self.gap = false;
                    self.blank();
                }
            }
            TagEnd::Emphasis => self.soft = self.soft.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.struck = self.struck.saturating_sub(1),
            TagEnd::Link => self.link = None,
            TagEnd::Image => self.runs.push(("]".to_string(), tinted(QUIET))),
            _ => {}
        }
    }
}

/// A page of Markdown: its pieces, and where its links go.
fn markdown(text: &str) -> (Vec<Block>, Vec<String>) {
    let mut page = Page::default();
    for event in Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS) {
        match event {
            Event::Start(tag) => page.start(tag),
            Event::End(tag) => page.end(tag),
            Event::Text(text) => match &mut page.code {
                Some((_, code)) => code.push_str(&text),
                None => page.runs.push((text.to_string(), page.style())),
            },
            Event::Code(text) => page.runs.push((text.to_string(), Style { fg: Color::Indexed(3), bg: RAISED, ..page.style() })),
            Event::SoftBreak => page.runs.push((" ".to_string(), page.style())),
            Event::HardBreak => page.flush(),
            Event::Rule => {
                page.flush();
                page.blocks.push(Block::Rule);
                page.gap = false;
                page.blank();
            }
            Event::TaskListMarker(done) => page.runs.push((if done { "[x] " } else { "[ ] " }.to_string(), tinted(Color::Indexed(if done { 2 } else { 8 })))),
            Event::Html(text) | Event::InlineHtml(text) => page.runs.push((text.trim_end().to_string(), tinted(QUIET))),
            _ => {}
        }
    }
    page.flush();
    page.ungap();
    (page.blocks, page.targets)
}

/// What a word names when it names a file: the file, and the line of it when one follows, as
/// in `src/main.rs:42` or `src/main.rs:42:7`.
pub fn target(text: &str) -> (String, Option<u32>) {
    let mut path = text.trim().trim_end_matches([':', '.', ',']);
    let mut line = None;
    for _ in 0..2 {
        match path.rsplit_once(':') {
            Some((before, number)) if !before.is_empty() && !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) => {
                (path, line) = (before, number.parse().ok());
            }
            _ => break,
        }
    }
    (path.to_string(), line)
}

/// A search through the page. A match is a row and the columns it takes, both counted.
#[derive(Default)]
struct Search {
    query: String,
    hits: Vec<(usize, u16, u16)>,
    current: u32,
}

/// What is to be done after a key or the pointer on the panel.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// Put this text on the clipboard.
    pub copy: Option<String>,
    /// A link was followed: this is where it goes, as the page wrote it.
    pub open: Option<String>,
    /// The panel is to be closed.
    pub close: bool,
}

pub struct Reader {
    path: String,
    blocks: Vec<Block>,
    targets: Vec<String>,
    laid: Laid,
    cols: u16,
    rows: u16,
    /// The first row shown.
    top: u32,
    /// A line of the file to show as soon as the page has a width.
    wanted: Option<u32>,
    /// Where the button went down, while it is held: a row of the page and a column.
    anchor: Option<(u64, u16)>,
    picked: Option<((u64, u16), (u64, u16))>,
    /// The link the button went down on.
    pressed: Option<u16>,
    search: Option<Search>,
}

impl Reader {
    /// A file to read: where it is, what it says, and the line of it to show first.
    pub fn new(path: &str, text: &str, line: Option<u32>) -> Reader {
        let laid = Laid::default();
        let mut reader =
            Reader { path: path.to_string(), blocks: Vec::new(), targets: Vec::new(), laid, cols: 0, rows: 1, top: 0, wanted: line, anchor: None, picked: None, pressed: None, search: None };
        reader.read(text);
        reader
    }

    /// The file says this now. The page stays where it was.
    pub fn read(&mut self, text: &str) {
        let text = text.trim_start_matches('\u{feff}').replace('\t', "    ");
        let ending = self.name().rsplit_once('.').map_or("", |(_, ending)| ending).to_ascii_lowercase();
        (self.blocks, self.targets) = match ending.as_str() {
            "md" | "markdown" | "mdx" => markdown(&text),
            ending => (code(&text, ending), Vec::new()),
        };
        self.relay();
    }

    fn relay(&mut self) {
        if self.cols == 0 {
            return;
        }
        (self.anchor, self.picked, self.search) = (None, None, None);
        self.laid = lay(&self.blocks, self.cols);
        self.top = self.scrolled(0, true);
        if let Some(line) = self.wanted.take() {
            self.jump(line);
        }
    }

    /// The panel has room for that many columns and rows of text.
    pub fn fit(&mut self, cols: u16, rows: u16) {
        let again = cols != self.cols;
        (self.cols, self.rows) = (cols, rows.max(1));
        if again {
            self.relay();
        }
        self.top = self.scrolled(0, true);
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// The name of the file, without its folder.
    pub fn name(&self) -> &str {
        self.path.rsplit(['\\', '/']).next().unwrap_or(&self.path)
    }

    /// The folder the file is in: what its links are counted from.
    pub fn folder(&self) -> &str {
        self.path.rsplit_once(['\\', '/']).map_or("", |(folder, _)| folder)
    }

    /// What the head of the panel says: the file, or what is being looked for.
    pub fn title(&self) -> String {
        match &self.search {
            None => self.name().to_string(),
            Some(search) if search.query.is_empty() => "find: _".to_string(),
            Some(search) if search.hits.is_empty() => format!("find: {}_   no matches", search.query),
            Some(search) => format!("find: {}_   {} of {}", search.query, search.current + 1, search.hits.len()),
        }
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    fn total(&self) -> u32 {
        (self.laid.lines.len() as u32).min(MOST)
    }

    fn room(&self) -> u32 {
        u32::from(self.rows).clamp(1, 1000)
    }

    fn scrolled(&self, by: u32, down: bool) -> u32 {
        reading::scroll(self.top.min(MOST), by.min(MOST), down, self.total(), self.room()).unwrap_or(0)
    }

    /// Brings a row of the page onto the panel.
    fn show(&mut self, row: usize) {
        let total = self.total();
        if total > 0 {
            self.top = reading::reveal((row as u32).min(total - 1), self.top.min(MOST), total, self.room()).unwrap_or(self.top);
        }
    }

    /// Shows a line of the file, counted from 1, when the page keeps the lines of its file.
    pub fn jump(&mut self, line: u32) {
        if let Some(row) = line.checked_sub(1).and_then(|index| self.laid.starts.get(index as usize)) {
            self.show(*row);
        }
    }

    /// The cells of a row of the panel; `None` past the end of the page.
    pub fn line(&self, row: u16) -> Option<&Line> {
        self.laid.lines.get(self.top as usize + usize::from(row))
    }

    /// The mark of the scroll bar on a track that many pixels long: where it starts and how
    /// long it is. `None` when the whole page is on the panel.
    pub fn thumb(&self, track: u32) -> Option<(u32, u32)> {
        let (total, rows) = (u64::from(self.total()), u64::from(self.room()));
        let (start, length) = (total > rows).then(|| reading::thumb(u64::from(self.top), total, rows, u64::from(track.min(100_000))).ok()).flatten()?;
        Some((start as u32, length as u32))
    }

    /// The two ends of what is picked, the earlier first.
    fn ends(&self) -> Option<(u64, u16, u64, u16)> {
        let (from, to) = self.picked?;
        let last = self.cols.checked_sub(1)?;
        selection::ordered(from.0, from.1.min(last), to.0, to.1.min(last)).ok()
    }

    /// The columns of a row of the panel that are marked, both counted, and how: 1 for text
    /// that is picked, 2 for a match of the search, 3 for the match in front.
    pub fn marks(&self, row: u16) -> Vec<(u16, u16, u8)> {
        let line = self.top as usize + usize::from(row);
        let picked = self.ends().and_then(|(first_line, first_col, last_line, last_col)| selection::columns(line as u64, first_line, first_col, last_line, last_col, self.cols).ok());
        let mut marks: Vec<(u16, u16, u8)> = picked.filter(|(any, ..)| *any).map(|(_, from, to)| (from, to, 1)).into_iter().collect();
        let Some(search) = &self.search else { return marks };
        let from = search.hits.partition_point(|hit| hit.0 < line);
        let on_line = search.hits.iter().enumerate().skip(from).take_while(|(_, hit)| hit.0 == line);
        marks.extend(on_line.map(|(index, hit)| (hit.1, hit.2, if index as u32 == search.current { 3 } else { 2 })));
        marks
    }

    /// What is picked, as text: the lines of the file, not the rows of the panel. A line that
    /// took several rows is one line again, and the numbers of the lines are left out.
    fn copied(&self) -> Option<String> {
        let (first_line, first_col, last_line, last_col) = self.ends()?;
        let mut lines: Vec<String> = Vec::new();
        for line in first_line..=last_line.min(first_line + MOST_COPIED) {
            let (_, from, to) = selection::columns(line, first_line, first_col, last_line, last_col, self.cols).ok()?;
            let from = usize::from(from).max(self.laid.inset);
            let cells = self.laid.lines.get(line as usize).map(|cells| cells.iter().take(usize::from(to) + 1).skip(from));
            let text: String = cells.into_iter().flatten().filter(|cell| cell.flags & CONTINUATION == 0).map(|cell| cell.ch).collect();
            match (self.laid.joins.get(line as usize), lines.last_mut()) {
                (Some(1), Some(before)) => before.push_str(&text),
                (Some(2), Some(before)) => *before = format!("{} {text}", before.trim_end()),
                _ => lines.push(text),
            }
        }
        let lines: Vec<&str> = lines.iter().map(|line| line.trim_end()).collect();
        Some(lines.join("\r\n")).filter(|text| !text.trim().is_empty())
    }

    fn take_copy(&mut self) -> Option<String> {
        let text = self.copied();
        self.picked = None;
        text
    }

    /// The word at a place: the run of characters of the same kind around it, on its row.
    fn word(&self, at: (u64, u16)) -> Option<((u64, u16), (u64, u16))> {
        let cells = self.laid.lines.get(at.0 as usize)?;
        let shown = |col: u16| cells.get(usize::from(col)).map(|cell| if cell.flags & CONTINUATION != 0 && col > 0 { cells[usize::from(col) - 1].ch } else { cell.ch });
        let kind = |col: u16| shown(col).and_then(|ch| selection::kind(u32::from(ch)).ok());
        let mine = kind(at.1)?;
        let (mut from, mut to) = (at.1, at.1);
        while from > 0 && kind(from - 1) == Some(mine) {
            from -= 1;
        }
        while to < u16::MAX && kind(to + 1) == Some(mine) {
            to += 1;
        }
        Some(((at.0, from), (at.0, to)))
    }

    fn link(&self, at: (u64, u16)) -> Option<u16> {
        self.laid.links.iter().find(|(row, from, to, _)| *row as u64 == at.0 && (*from..=*to).contains(&at.1)).map(|link| link.3)
    }

    /// Whether there is a link at that column and row of the panel.
    pub fn links(&self, col: u16, row: u16) -> bool {
        self.link((u64::from(self.top) + u64::from(row), col)).is_some()
    }

    /// The wheel turned by that many lines; positive is away from the person.
    pub fn wheel(&mut self, lines: i32) {
        self.top = self.scrolled(lines.unsigned_abs(), lines < 0);
    }

    /// A mouse button (0 left, 2 right) or a move, at a column and a row of the panel.
    pub fn pointer(&mut self, action: PointerAction, button: u8, col: u16, row: u16) -> Answer {
        let mut answer = Answer::default();
        let place = (u64::from(self.top) + u64::from(row), col);
        match (action, button) {
            (PointerAction::Press | PointerAction::Twice, 2) => answer.copy = self.take_copy(),
            (PointerAction::Twice, 0) => (self.anchor, self.picked) = (None, self.word(place)),
            (PointerAction::Press, 0) => (self.anchor, self.picked, self.pressed) = (Some(place), None, self.link(place)),
            (PointerAction::Move, _) => {
                if let Some(anchor) = self.anchor {
                    // A press that does not leave its cell picks nothing.
                    self.picked = (place != anchor || self.picked.is_some()).then_some((anchor, place));
                }
            }
            (PointerAction::Release, 0) => {
                let (held, link) = (self.anchor.take(), self.pressed.take());
                // A link is followed when the button comes up on it without having picked text.
                if held.is_some() && self.picked.is_none() && link.is_some() && link == self.link(place) {
                    answer.open = link.and_then(|link| self.targets.get(usize::from(link)).cloned());
                }
            }
            _ => {}
        }
        answer
    }

    /// Every match of `query` on the page, whatever the case of the letters.
    fn hits(&self, query: &str) -> Vec<(usize, u16, u16)> {
        let lower = |ch: char| ch.to_lowercase().next().unwrap_or(ch);
        let needle: Vec<char> = query.chars().map(lower).collect();
        let mut hits = Vec::new();
        for (row, cells) in self.laid.lines.iter().enumerate() {
            let text: Vec<(char, u16)> = cells.iter().zip(0u16..).filter(|(cell, _)| cell.flags & CONTINUATION == 0).map(|(cell, col)| (lower(cell.ch), col)).collect();
            for found in text.windows(needle.len().max(1)).filter(|found| !needle.is_empty() && found.iter().map(|(ch, _)| ch).eq(needle.iter())) {
                hits.push((row, found[0].1, found[found.len() - 1].1));
            }
        }
        hits
    }

    /// A key while a search is open: it writes what is looked for, or goes from match to match.
    fn find(&mut self, key: &str, ctrl: bool, shift: bool) {
        let Some(search) = self.search.as_mut() else { return };
        let count = search.hits.len() as u32;
        match key {
            "Escape" => return self.search = None,
            "f" | "F" if ctrl && shift => return self.search = None,
            // Enter goes on to the next match; with Shift, back to the one before.
            "Enter" => search.current = finding::step(search.current, count, !shift).unwrap_or(0),
            _ => {
                let mut chars = key.chars();
                let typed = if key == "Space" { Some(' ') } else { chars.next().filter(|_| chars.next().is_none() && !ctrl) };
                let length = search.query.chars().count().min(32) as u16;
                match typed {
                    _ if key == "Backspace" => drop(search.query.pop()),
                    Some(typed) if matches!(roster::accepts(length, u32::from(typed)), Ok(true)) => search.query.push(typed),
                    _ => return,
                }
                let query = search.query.clone();
                let hits = self.hits(&query);
                // The first match shown is the first one from where the panel is.
                let current = hits.partition_point(|hit| hit.0 < self.top as usize);
                let current = if current < hits.len() { current as u32 } else { 0 };
                self.search = Some(Search { query, hits, current });
            }
        }
        if let Some(row) = self.search.as_ref().and_then(|search| search.hits.get(search.current as usize)).map(|hit| hit.0) {
            self.show(row);
        }
    }

    /// A key while the panel is the one that takes them.
    pub fn key(&mut self, key: &str, ctrl: bool, shift: bool) -> Answer {
        let mut answer = Answer::default();
        if self.search.is_some() {
            self.find(key, ctrl, shift);
            return answer;
        }
        let page = self.room().saturating_sub(1).max(1);
        match key {
            "f" | "F" if ctrl && shift => self.search = Some(Search::default()),
            "c" | "C" if ctrl => answer.copy = self.take_copy(),
            "ArrowUp" => self.top = self.scrolled(1, false),
            "ArrowDown" => self.top = self.scrolled(1, true),
            "PageUp" => self.top = self.scrolled(page, false),
            "PageDown" | "Space" | " " => self.top = self.scrolled(page, true),
            "Home" => self.top = self.scrolled(MOST, false),
            "End" => self.top = self.scrolled(MOST, true),
            "Escape" => answer.close = true,
            _ => {}
        }
        answer
    }
}
