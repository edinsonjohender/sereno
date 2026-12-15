//! Lines that change width. A line too long for the screen goes on in the rows below; this puts
//! such rows back together and cuts them again for another width. How many rows a line takes
//! and where each cell lands is the proved core's.

use crate::grid::{Cell, Color, Line, WIDE};
use sereno_core::reflow;

/// The most the proved core takes as a count of cells.
const MOST: usize = 10_000_000;

/// One line of text as it was written, from the rows it was on, with the place of the cursor in
/// it when the cursor is on one of them.
fn joined(lines: &[(Line, bool)], from: usize, cursor: (usize, u16)) -> (Line, Option<usize>, usize) {
    let (mut cells, mut place, mut next) = (Line::new(), None, from);
    loop {
        let (line, wrapped) = &lines[next];
        if next == cursor.0 {
            place = Some(cells.len() + usize::from(cursor.1));
        }
        cells.extend_from_slice(line);
        next += 1;
        if !wrapped || next == lines.len() {
            break;
        }
    }
    let blank = Cell::blank(Color::Default);
    while cells.last() == Some(&blank) {
        cells.pop();
    }
    (cells, place, next)
}

/// The same lines for a screen `cols` wide: each with whether it goes on in the next, and the
/// line and the column the cursor is on now. `cursor` is the line and the column it was on.
pub fn flow(lines: &[(Line, bool)], cursor: (usize, u16), cols: u16) -> (Vec<(Line, bool)>, (usize, u16)) {
    let (blank, wide) = (Cell::blank(Color::Default), usize::from(cols.max(1)));
    let (mut out, mut landed, mut next) = (Vec::new(), (0, 0), 0);
    while next < lines.len() {
        let (cells, place, after) = joined(lines, next, cursor);
        next = after;
        // A character two columns wide is not cut in two: it goes whole to the next row.
        let (mut flat, mut pushed) = (Line::with_capacity(cells.len()), 0);
        for (index, cell) in cells.iter().enumerate() {
            if cell.flags & WIDE != 0 && wide >= 2 && flat.len() % wide == wide - 1 {
                flat.push(blank);
                // The cursor, on this cell or after it, moves along with the text.
                pushed += usize::from(place.is_some_and(|place| place >= index));
            }
            flat.push(*cell);
        }
        let place = place.map(|place| place + pushed);
        // The cursor is on a cell, even past the end of the text.
        if let Some(place) = place.filter(|place| *place >= flat.len()) {
            flat.resize(place + 1, blank);
        }
        let count = reflow::rows_for(flat.len().min(MOST) as u32, cols.max(1)).unwrap_or(1) as usize;
        let first = out.len();
        for row in 0..count {
            let mut piece: Line = flat.iter().skip(row * wide).take(wide).copied().collect();
            piece.resize(wide, blank);
            out.push((piece, row + 1 < count));
        }
        if let Some((row, col)) = place.and_then(|place| reflow::landing(place.min(MOST) as u32, cols.max(1)).ok()) {
            landed = (first + row as usize, col);
        }
    }
    (out, landed)
}