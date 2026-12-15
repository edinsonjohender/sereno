//! The program on the other side: a pseudo-terminal (ConPTY on Windows) and the process in it.

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};

/// What the program does, as the reading thread sees it.
pub enum Event {
    Output(Vec<u8>),
    Exited,
}

pub struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// The process in the pseudo-terminal, for whoever counts what it costs.
    pub pid: Option<u32>,
}

fn size(rows: u16, cols: u16) -> PtySize {
    PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }
}

/// The program to run when none is named: the user's shell.
pub fn default_command() -> Vec<String> {
    // By its full path: the search path of whoever started the terminal may not have it.
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    vec![format!("{root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"), "-NoLogo".to_string()]
}

/// Starts `command` in a pseudo-terminal. `notify` is called from other threads with what happens.
pub fn spawn(command: &[String], rows: u16, cols: u16, notify: impl Fn(Event) + Send + Clone + 'static) -> Result<Pty, String> {
    let failed = |error: anyhow::Error| error.to_string();
    let pair = native_pty_system().openpty(size(rows, cols)).map_err(failed)?;
    let (program, args) = command.split_first().ok_or("no command")?;
    let mut builder = CommandBuilder::new(program);
    builder.args(args);
    builder.env("TERM", "xterm-256color");
    builder.env("COLORTERM", "truecolor");
    if let Ok(dir) = std::env::current_dir() {
        builder.cwd(dir);
    }
    let mut child = pair.slave.spawn_command(builder).map_err(failed)?;
    drop(pair.slave);
    let (killer, pid) = (child.clone_killer(), child.process_id());
    let mut reader = pair.master.try_clone_reader().map_err(failed)?;
    let writer = pair.master.take_writer().map_err(failed)?;
    let output = notify.clone();
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 65_536];
        while let Ok(read) = reader.read(&mut buffer) {
            if read == 0 {
                break;
            }
            output(Event::Output(buffer[..read].to_vec()));
        }
    });
    std::thread::spawn(move || {
        let _ = child.wait();
        notify(Event::Exited);
    });
    Ok(Pty { master: pair.master, writer, killer, pid })
}

impl Pty {
    pub fn write(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let _ = self.writer.write_all(bytes).and_then(|_| self.writer.flush());
        }
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let _ = self.master.resize(size(rows, cols));
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}
