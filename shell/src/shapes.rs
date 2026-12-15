//! Box-drawing and block characters, drawn as rectangles so that they meet from cell to cell.
//! A font draws them to its own height, and a frame made of them comes out with gaps.

use crate::render::Frame;

const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const UP: u8 = 4;
const DOWN: u8 = 8;

/// The arms of a line character, and whether it is a heavy one.
fn arms(ch: char) -> Option<(u8, bool)> {
    let light = |arms| Some((arms, false));
    match ch {
        '─' | '╌' | '┄' | '┈' => light(LEFT | RIGHT),
        '│' | '╎' | '┆' | '┊' => light(UP | DOWN),
        '┌' | '╭' => light(RIGHT | DOWN),
        '┐' | '╮' => light(LEFT | DOWN),
        '└' | '╰' => light(RIGHT | UP),
        '┘' | '╯' => light(LEFT | UP),
        '├' => light(UP | DOWN | RIGHT),
        '┤' => light(UP | DOWN | LEFT),
        '┬' => light(LEFT | RIGHT | DOWN),
        '┴' => light(LEFT | RIGHT | UP),
        '┼' => light(LEFT | RIGHT | UP | DOWN),
        '╴' => light(LEFT),
        '╵' => light(UP),
        '╶' => light(RIGHT),
        '╷' => light(DOWN),
        '━' => Some((LEFT | RIGHT, true)),
        '┃' => Some((UP | DOWN, true)),
        '┏' => Some((RIGHT | DOWN, true)),
        '┓' => Some((LEFT | DOWN, true)),
        '┗' => Some((RIGHT | UP, true)),
        '┛' => Some((LEFT | UP, true)),
        _ => None,
    }
}

/// A block character as (x, y, width, height) in eighths of the cell, and how opaque it is.
fn block(ch: char) -> Option<(usize, usize, usize, usize, u32)> {
    let code = ch as u32;
    Some(match code {
        0x2580 => (0, 0, 8, 4, 255),
        0x2581..=0x2588 => {
            let eighths = (code - 0x2580) as usize;
            (0, 8 - eighths, 8, eighths, 255)
        }
        0x2589..=0x258F => (0, 0, (0x2590 - code) as usize, 8, 255),
        0x2590 => (4, 0, 4, 8, 255),
        0x2591 => (0, 0, 8, 8, 64),
        0x2592 => (0, 0, 8, 8, 128),
        0x2593 => (0, 0, 8, 8, 192),
        0x2594 => (0, 0, 8, 1, 255),
        0x2595 => (7, 0, 1, 8, 255),
        _ => return None,
    })
}

impl Frame<'_> {
    /// Draws `ch` in the cell at (x, y) if it is one of these characters. Says whether it did.
    pub fn shape(&mut self, ch: char, x: usize, y: usize, width: usize, height: usize, color: u32) -> bool {
        if let Some((left, top, wide, tall, alpha)) = block(ch) {
            let (from_x, to_x) = (x + left * width / 8, x + (left + wide) * width / 8);
            let (from_y, to_y) = (y + top * height / 8, y + (top + tall) * height / 8);
            self.tint(from_x, from_y, to_x - from_x, to_y - from_y, color, alpha);
            return true;
        }
        let Some((arms, heavy)) = arms(ch) else { return false };
        let thin = (height / 14).max(1);
        let thick = if heavy { thin * 2 } else { thin };
        let (middle_x, middle_y) = (x + (width - thick) / 2, y + (height - thick) / 2);
        if arms & LEFT != 0 {
            self.fill(x, middle_y, middle_x - x + thick, thick, color);
        }
        if arms & RIGHT != 0 {
            self.fill(middle_x, middle_y, x + width - middle_x, thick, color);
        }
        if arms & UP != 0 {
            self.fill(middle_x, y, thick, middle_y - y + thick, color);
        }
        if arms & DOWN != 0 {
            self.fill(middle_x, middle_y, thick, y + height - middle_y, color);
        }
        true
    }
}
