//! The terminal without a window: run a program for a while and print what the screen shows.
//! It is how the terminal is tested, and it takes exactly the path the window takes.

use crate::pty::{self, Event};
use crate::render::{self, Fonts, Frame};
use sereno_engine::Terminal;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct Run {
    pub command: Vec<String>,
    pub rows: u16,
    pub cols: u16,
    pub wait: Duration,
    /// Typed into the program once it first goes quiet.
    pub input: Option<String>,
    /// Where to keep every byte the program sent, as it was sent.
    pub record: Option<String>,
}

/// `\r`, `\n`, `\e` and `\\` in a command-line argument.
fn unescape(text: &str) -> Vec<u8> {
    text.replace("\\r", "\r").replace("\\n", "\n").replace("\\e", "\x1b").replace("\\\\", "\\").into_bytes()
}

/// Runs the program until it exits or the time is up, and returns the terminal as it was left.
pub fn run(run: &Run) -> Result<Terminal, String> {
    let mut terminal = Terminal::new(run.rows, run.cols).ok_or("a terminal has 1 to 1000 rows and 2 to 1000 columns")?;
    let (sender, receiver) = mpsc::channel();
    let mut pty = pty::spawn(&run.command, run.rows, run.cols, move |event| {
        let _ = sender.send(event);
    })?;
    let deadline = Instant::now() + run.wait;
    let mut input = run.input.as_deref().map(unescape);
    let mut recorded = Vec::new();
    while Instant::now() < deadline {
        match receiver.recv_timeout(Duration::from_millis(400)) {
            Ok(Event::Output(bytes)) => {
                recorded.extend_from_slice(&bytes);
                terminal.feed(&bytes);
                pty.write(&std::mem::take(&mut terminal.replies));
            }
            Ok(Event::Exited) => {
                // What the program wrote last may still be on its way.
                while let Ok(Event::Output(bytes)) = receiver.recv_timeout(Duration::from_millis(300)) {
                    terminal.feed(&bytes);
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(bytes) = input.take() {
                    pty.write(&bytes);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    if let Some(file) = &run.record {
        std::fs::write(file, &recorded).map_err(|error| format!("{file}: {error}"))?;
    }
    Ok(terminal)
}

pub fn print(terminal: &Terminal) {
    let border = "-".repeat(usize::from(terminal.screen.cols()));
    println!("+{border}+");
    for line in terminal.text() {
        println!("|{line:<width$}|", width = border.len());
    }
    println!("+{border}+");
    println!("cursor: row {} column {}", terminal.screen.row() + 1, terminal.screen.col() + 1);
    if let Some(title) = &terminal.title {
        println!("title: {title}");
    }
}

/// Draws the screen as the window would and writes it as a PNG file.
pub fn snapshot(terminal: &Terminal, file: &str) -> Result<(), String> {
    let mut fonts = Fonts::load(16.0)?;
    let (width, height) = render::pixels(&fonts, terminal.screen.rows(), terminal.screen.cols());
    let mut pixels = vec![0u32; width * height];
    Frame { pixels: &mut pixels, width, height }.draw(terminal, &mut fonts);
    let bytes: Vec<u8> = pixels.iter().flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]).collect();
    let failed = |error: &dyn std::fmt::Display| format!("{file}: {error}");
    let target = std::fs::File::create(file).map_err(|error| failed(&error))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(target), width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().map_err(|error| failed(&error))?;
    writer.write_image_data(&bytes).map_err(|error| failed(&error))
}
