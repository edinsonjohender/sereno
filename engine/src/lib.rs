//! The engine of the terminal: everything that is decided and that Pacto cannot express yet.
//!
//! Three layers, one rule. `contracts/` (proved) decides what can be stated as arithmetic over
//! integers; this crate decides the rest; the application and the interface decide nothing.
//!
//! The engine does no input or output. It is handed the bytes a program wrote and the intentions
//! of the person at the keyboard, and it answers with bytes for the program and frames for the
//! interface. That is what lets it run, and be tested, with no window at all.

pub mod chrome;
pub mod config;
pub mod desk;
pub mod flow;
pub mod grid;
mod keys;
pub mod pace;
pub mod panel;
pub mod reader;
mod sequences;
pub mod session;
pub mod term;
pub mod workspace;
#[cfg(test)]
mod tests;

pub use session::{Intent, PointerAction, Reaction, Session, Status};
pub use term::Terminal;
pub use chrome::{Chrome, Edge, Part, Reading, Rect, WindowAction};
pub use reader::Reader;
pub use desk::{Desk, Orders, Pace, Sample, Target};
pub use panel::{Hit, Panel, Tone};
pub use workspace::{Effects, Read, View, Workspace};
