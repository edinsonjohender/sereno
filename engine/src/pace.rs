//! When things are done: how often a window is painted, how often what a program wrote is
//! taken, and when a program is made to wait. The application has the clock and the threads;
//! what to do with the time that has passed is decided here.

use std::time::Duration;

/// How often what the terminals cost is counted.
pub const COUNT: Duration = Duration::from_secs(1);
/// The least time between two frames of one window: output that comes faster is drawn together.
pub const FRAME: Duration = Duration::from_millis(8);
/// The least time between two looks at what one program wrote. A program that pours output
/// wakes the window this often, not once for every line.
pub const GATHER: Duration = Duration::from_millis(4);
/// The most output of one program that waits to be shown.
const WAITING: usize = 4 << 20;

/// Whether a window painted `since` ago is painted now, or its frame put off.
pub fn paints(since: Duration) -> bool {
    since >= FRAME
}

/// Whether the output of a program last taken `since` ago is taken now. A program that has been
/// quiet is heard at once, so that a key is echoed without delay.
pub fn takes(since: Duration) -> bool {
    since >= GATHER
}

/// Whether a program with `waiting` bytes not yet shown is kept from writing more: one that
/// writes faster than it can be shown waits, and cannot fill the memory.
pub fn holds(waiting: usize) -> bool {
    waiting > WAITING
}

/// Whether a press `since` after the one before, `moved` pixels from it, is the second of a
/// double click: soon enough, and on the same cell of that size.
pub fn twice(since: Duration, moved: (u32, u32), cell: (u32, u32)) -> bool {
    since <= Duration::from_millis(500) && moved.0 <= cell.0 && moved.1 <= cell.1
}

/// Whether what the terminals cost is counted: nothing is counted for a window nobody looks at.
pub fn counts(since: Duration, watched: bool) -> bool {
    watched && since >= COUNT
}