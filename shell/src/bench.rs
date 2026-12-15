//! Measurements, so that decisions about the architecture rest on numbers: how many bytes a second
//! the terminal takes in, and how long one frame takes to draw.

use crate::render::{self, Fonts, Frame};
use sereno_engine::Terminal;
use std::time::Instant;

const MEGABYTE: usize = 1 << 20;

/// What a build tool prints: plain lines.
fn plain() -> Vec<u8> {
    b"   Compiling sereno v0.1.0 (C:\\code\\sereno\\shell)\r\n".to_vec()
}

/// What a test runner or `ls --color` prints: a colour change every word.
fn coloured() -> Vec<u8> {
    let mut line = Vec::new();
    for word in 0..12 {
        line.extend_from_slice(format!("\x1b[38;2;{};{};{}mword{word} \x1b[0m", 40 + word * 15, 200 - word * 10, 120).as_bytes());
    }
    line.extend_from_slice(b"\r\n");
    line
}

/// What a full-screen program does on every keystroke: move, erase, rewrite part of the screen.
fn repaint() -> Vec<u8> {
    let mut frame = Vec::new();
    for row in 1..=30 {
        frame.extend_from_slice(format!("\x1b[{row};1H\x1b[K\x1b[1;34m│\x1b[0m line {row} of the interface ─ ✻ 日本語\x1b[{row};90H\x1b[2mhint\x1b[0m").as_bytes());
    }
    frame
}

fn throughput(name: &str, unit: &[u8]) {
    let mut terminal = Terminal::new(30, 100).expect("a valid size");
    let input: Vec<u8> = unit.iter().copied().cycle().take(32 * MEGABYTE).collect();
    let start = Instant::now();
    terminal.feed(&input);
    let seconds = start.elapsed().as_secs_f64();
    println!("  {name:<10} {:>7.1} MB/s", input.len() as f64 / MEGABYTE as f64 / seconds);
}

fn frame(rows: u16, cols: u16, fonts: &mut Fonts) {
    let mut terminal = Terminal::new(rows, cols).expect("a valid size");
    terminal.feed(&coloured().iter().copied().cycle().take(usize::from(rows) * usize::from(cols) * 4).collect::<Vec<u8>>());
    let (width, height) = render::pixels(fonts, rows, cols);
    let mut pixels = vec![0u32; width * height];
    let mut draw = || Frame { pixels: &mut pixels, width, height }.draw(&terminal, fonts);
    draw(); // the first frame rasterises the glyphs; the rest reuse them
    let start = Instant::now();
    (0..200).for_each(|_| draw());
    let millis = start.elapsed().as_secs_f64() * 1000.0 / 200.0;
    println!("  {rows:>3}x{cols:<4} {width:>4}x{height:<4} px {millis:>7.2} ms/frame  ({:.0} frames/s)", 1000.0 / millis);
}

pub fn run() -> Result<(), String> {
    println!("bytes in, through the proved core, to the grid:");
    throughput("plain", &plain());
    throughput("coloured", &coloured());
    throughput("repaint", &repaint());
    println!("one whole frame, grid to pixels, on the processor:");
    let mut fonts = Fonts::load(16.0)?;
    frame(30, 100, &mut fonts);
    frame(50, 200, &mut fonts);
    frame(80, 300, &mut fonts);
    Ok(())
}
