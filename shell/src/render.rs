//! Cells to pixels. A frame is a slice of `0x00RRGGBB` values, one per pixel, row by row.

use sereno_engine::grid::{Cell, Color, BOLD, CONTINUATION, DIM, INVERSE, STRIKE, UNDERLINE, WIDE};
use sereno_engine::Terminal;
use fontdue::{Font, FontSettings};
use std::collections::HashMap;
use sereno_core::color;

/// Blank pixels around the cells.
pub const MARGIN: usize = 6;

const BACKGROUND: u32 = 0x101114;
const FOREGROUND: u32 = 0xD7DAE0;
/// Behind text that is picked.
const PICKED: u32 = 0x264F78;
/// Behind a match of the search, and behind the match in front.
const FOUND: u32 = 0x4A3F12;
const FOUND_FRONT: u32 = 0xE3B341;
/// The sixteen colours that belong to the theme; the other 240 are computed by the proved core.
const THEME: [u32; 16] = [
    0x22252B, 0xFF7B72, 0x7EE787, 0xE3B341, 0x79B8FF, 0xD2A8FF, 0x56D4DD, 0xC9D1D9, 0x6E7681, 0xFFA198, 0xA5F0B0, 0xF2CC60, 0xA5D6FF,
    0xE2C5FF, 0x87E8EF, 0xFFFFFF,
];
/// How the terminal looks: what the settings changed, over what it has built in.
pub struct Look {
    pub background: u32,
    pub foreground: u32,
    pub theme: [u32; 16],
    /// A font file to try before the built-in ones.
    pub face: Option<String>,
    /// The colours of what is around the cells: bars, tabs, cards.
    pub raised: u32,
    pub line: u32,
    pub ink: u32,
    pub muted: u32,
    pub accent: u32,
    pub warn: u32,
    pub danger: u32,
}

/// What is around the cells, as it is with nothing set.
const CHROME: [u32; 7] = [0x1A1C21, 0x2A2D34, 0xD7DAE0, 0x7D8590, 0x7EE787, 0xE3B341, 0xC42B1C];

static LOOK: std::sync::OnceLock<Look> = std::sync::OnceLock::new();

impl Look {
    /// The look the settings ask for. It is set once, before anything is drawn.
    pub fn set(config: &sereno_engine::config::Config) {
        let theme = std::array::from_fn(|index| config.colours[index].unwrap_or(THEME[index]));
        let (background, foreground) = (config.background.unwrap_or(BACKGROUND), config.foreground.unwrap_or(FOREGROUND));
        // With colours of the person's, what is around the cells is made from them: the
        // background a little towards the text for what is raised, more for lines and quiet text.
        let own = config.background.is_some() || config.foreground.is_some();
        let mixed = |alpha: u32, built_in: u32| if own { blend(background, foreground, alpha) } else { built_in };
        let look = Look {
            background,
            foreground,
            theme,
            face: config.font.clone(),
            raised: mixed(16, CHROME[0]),
            line: mixed(38, CHROME[1]),
            ink: mixed(255, CHROME[2]),
            muted: mixed(125, CHROME[3]),
            accent: config.colours[2].unwrap_or(CHROME[4]),
            warn: config.colours[3].unwrap_or(CHROME[5]),
            danger: config.colours[1].map_or(CHROME[6], |red| blend(background, red, 200)),
        };
        let _ = LOOK.set(look);
    }
}

pub(crate) fn look() -> &'static Look {
    LOOK.get_or_init(|| Look {
        background: BACKGROUND,
        foreground: FOREGROUND,
        theme: THEME,
        face: None,
        raised: CHROME[0],
        line: CHROME[1],
        ink: CHROME[2],
        muted: CHROME[3],
        accent: CHROME[4],
        warn: CHROME[5],
        danger: CHROME[6],
    })
}

/// The colour behind everything.
pub fn background() -> u32 {
    look().background
}

/// The first file found is the font of the terminal; the rest fill in the characters it lacks.
const FACES: [&str; 5] = ["CascadiaMono.ttf", "consola.ttf", "seguisym.ttf", "seguiemj.ttf", "msgothic.ttc"];

pub(crate) struct Glyph {
    width: usize,
    height: usize,
    left: i32,
    /// From the baseline up to the top of the bitmap.
    rise: i32,
    coverage: Vec<u8>,
}

pub struct Fonts {
    faces: Vec<Font>,
    /// Files not read yet: a face is loaded the first time a character needs it.
    waiting: Vec<std::path::PathBuf>,
    size: f32,
    pub cell_width: usize,
    pub cell_height: usize,
    pub(crate) baseline: i32,
    glyphs: HashMap<char, Glyph>,
}

impl Fonts {
    fn face(path: &std::path::Path, size: f32) -> Option<Font> {
        Font::from_bytes(std::fs::read(path).ok()?, FontSettings { scale: size, ..FontSettings::default() }).ok()
    }

    pub fn load(size: f32) -> Result<Fonts, String> {
        let dir = std::path::PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string())).join("Fonts");
        // A name is a file among the fonts of the system; anything with a folder in it is a path.
        let named = |name: &str| if name.contains(['\\', '/']) { std::path::PathBuf::from(name) } else { dir.join(name) };
        let mut waiting: Vec<std::path::PathBuf> = look().face.iter().map(String::as_str).chain(FACES).map(named).filter(|path| path.exists()).collect();
        waiting.reverse();
        let main = std::iter::from_fn(|| waiting.pop()).find_map(|path| Fonts::face(&path, size)).ok_or(format!("no font found in {}", dir.display()))?;
        let line = main.horizontal_line_metrics(size).ok_or("the font has no line metrics")?;
        let cell_width = main.metrics('M', size).advance_width.round().max(1.0) as usize;
        let cell_height = line.new_line_size.ceil().max(1.0) as usize;
        let baseline = (line.ascent + line.line_gap / 2.0).round() as i32;
        Ok(Fonts { faces: vec![main], waiting, size, cell_width, cell_height, baseline, glyphs: HashMap::new() })
    }

    /// The first face that has `ch`, reading the ones still waiting until one does.
    fn having(&mut self, ch: char) -> usize {
        loop {
            if let Some(index) = self.faces.iter().position(|face| face.lookup_glyph_index(ch) != 0) {
                return index;
            }
            let Some(path) = self.waiting.pop() else { return 0 };
            self.faces.extend(Fonts::face(&path, self.size));
        }
    }

    pub(crate) fn glyph(&mut self, ch: char) -> &Glyph {
        if !self.glyphs.contains_key(&ch) {
            let face = self.having(ch);
            let (metrics, coverage) = self.faces[face].rasterize(ch, self.size);
            let glyph = Glyph { width: metrics.width, height: metrics.height, left: metrics.xmin, rise: metrics.ymin + metrics.height as i32, coverage };
            self.glyphs.insert(ch, glyph);
        }
        &self.glyphs[&ch]
    }
}
pub struct Frame<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

fn channels(color: u32) -> [u32; 3] {
    [(color >> 16) & 0xFF, (color >> 8) & 0xFF, color & 0xFF]
}

/// `over` on top of `under`, as opaque as `alpha` out of 255.
fn blend(under: u32, over: u32, alpha: u32) -> u32 {
    let (under, over) = (channels(under), channels(over));
    let mix = |index: usize| (under[index] * (255 - alpha) + over[index] * alpha) / 255;
    (mix(0) << 16) | (mix(1) << 8) | mix(2)
}

fn resolve(color: Color, default: u32) -> u32 {
    match color {
        Color::Default => default,
        Color::Rgb(red, green, blue) => (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue),
        Color::Indexed(index) => match color::indexed(index) {
            Ok((red, green, blue)) => (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue),
            // The core refuses the first sixteen: they are the theme's, not arithmetic.
            Err(_) => look().theme[usize::from(index) % 16],
        },
    }
}

/// The colours a cell is drawn with: (foreground, background).
fn colours(cell: &Cell, cursor: bool) -> (u32, u32) {
    let (mut fg, mut bg) = (resolve(cell.fg, look().foreground), resolve(cell.bg, look().background));
    if cell.flags & DIM != 0 {
        fg = blend(bg, fg, 150);
    }
    if (cell.flags & INVERSE != 0) != cursor {
        (fg, bg) = (bg, fg);
    }
    (fg, bg)
}

impl Frame<'_> {
    pub(crate) fn fill(&mut self, x: usize, y: usize, width: usize, height: usize, color: u32) {
        self.tint(x, y, width, height, color, 255);
    }

    /// A rectangle of color, as opaque as lpha out of 255. What falls outside the frame is not drawn.
    pub(crate) fn tint(&mut self, x: usize, y: usize, width: usize, height: usize, color: u32, alpha: u32) {
        for row in y..(y + height).min(self.height) {
            let start = row * self.width + x.min(self.width);
            let end = row * self.width + (x + width).min(self.width);
            for pixel in &mut self.pixels[start..end] {
                *pixel = blend(*pixel, color, alpha);
            }
        }
    }

    /// Draws a glyph with its origin at (x, baseline), clipped to `clip` pixels of width.
    pub(crate) fn glyph(&mut self, glyph: &Glyph, x: usize, baseline: i32, clip: usize, color: u32) {
        for row in 0..glyph.height {
            let y = baseline - glyph.rise + row as i32;
            if y < 0 || y as usize >= self.height {
                continue;
            }
            for column in 0..glyph.width {
                let offset = glyph.left + column as i32;
                let alpha = u32::from(glyph.coverage[row * glyph.width + column]);
                if alpha == 0 || offset < 0 || offset as usize >= clip || x + offset as usize >= self.width {
                    continue;
                }
                let at = y as usize * self.width + x + offset as usize;
                self.pixels[at] = blend(self.pixels[at], color, alpha);
            }
        }
    }

    /// `mark` is 0, or how the cell is marked: 1 picked, 2 a match of the search, 3 the match in front.
    pub(crate) fn cell(&mut self, fonts: &mut Fonts, cell: &Cell, x: usize, y: usize, cursor: bool, mark: u8) {
        let (fg, bg) = colours(cell, cursor);
        let (fg, bg) = match mark {
            _ if cursor => (fg, bg),
            1 => (if fg == PICKED { look().foreground } else { fg }, PICKED),
            2 => (fg, FOUND),
            3 => (0x101114, FOUND_FRONT),
            _ => (fg, bg),
        };
        let width = if cell.flags & WIDE != 0 { fonts.cell_width * 2 } else { fonts.cell_width };
        let (height, baseline) = (fonts.cell_height, y as i32 + fonts.baseline);
        if bg != look().background {
            self.fill(x, y, width, height, bg);
        }
        if cell.ch != ' ' && !self.shape(cell.ch, x, y, width, height, fg) {
            let glyph = fonts.glyph(cell.ch);
            self.glyph(glyph, x, baseline, width, fg);
            if cell.flags & BOLD != 0 {
                self.glyph(glyph, x + 1, baseline, width.saturating_sub(1), fg);
            }
        }
        if cell.flags & UNDERLINE != 0 {
            self.fill(x, (baseline + 2) as usize, width, 1, fg);
        }
        if cell.flags & STRIKE != 0 {
            self.fill(x, y + height / 2, width, 1, fg);
        }
    }

    /// The whole frame is the terminal, inside a margin.
    pub fn draw(&mut self, terminal: &Terminal, fonts: &mut Fonts) {
        self.pixels.fill(look().background);
        self.draw_at(terminal, fonts, MARGIN, MARGIN, &|_| Vec::new());
    }

    /// The cells of the terminal, with their corner at (left, top). Nothing else is touched.
    /// `marks` gives the columns of a row that are marked, both counted, and how.
    pub fn draw_at(&mut self, terminal: &Terminal, fonts: &mut Fonts, left: usize, top: usize, marks: &dyn Fn(u16) -> Vec<(u16, u16, u8)>) {
        let screen = terminal.screen;
        let shows_cursor = terminal.offset == 0 && !terminal.modes.cursor_hidden;
        for row in 0..screen.rows() {
            let Some(line) = terminal.view(row) else { continue };
            let y = top + usize::from(row) * fonts.cell_height;
            let marked = marks(row);
            for (col, cell) in line.iter().enumerate().take(usize::from(screen.cols())) {
                if cell.flags & CONTINUATION != 0 {
                    continue;
                }
                let cursor = shows_cursor && row == screen.row() && col == usize::from(screen.col());
                let on = marked.iter().filter(|(from, to, _)| (usize::from(*from)..=usize::from(*to)).contains(&col)).map(|(.., how)| *how);
                // Text that is picked shows as picked, whatever else it is.
                let mark = on.min().unwrap_or(0);
                self.cell(fonts, cell, left + col * fonts.cell_width, y, cursor, mark);
            }
        }
    }
}

/// How many pixels a terminal of that many cells needs.
pub fn pixels(fonts: &Fonts, rows: u16, cols: u16) -> (usize, usize) {
    (usize::from(cols) * fonts.cell_width + 2 * MARGIN, usize::from(rows) * fonts.cell_height + 2 * MARGIN)
}
