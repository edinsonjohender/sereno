//! The shell: everything that touches the outside world. Written by hand, not verified by Pacto.
//! The pseudo-terminal, the cells, the window and the keyboard are here; what to do with each
//! byte the program sends is decided by the proved core in `impl/`.

// A window, not a console program: started from a menu or a shortcut it must not open a console of
// its own next to the window, which would also take the keyboard.
#![windows_subsystem = "windows"]

mod bar;
mod bench;
mod headless;
mod job;
mod pty;
mod render;
mod shapes;
mod window;

use std::time::Duration;

const USAGE: &str = "\
usage: sereno [options] [-- command arguments...]

  --size ROWSxCOLS   size in cells (default 30x100)
  --dump MILLIS      no window: run the command for that long and print the screen
  --type TEXT        with --dump: typed once the program goes quiet (\\r is Enter, \\e is Escape)
  --snapshot FILE    with --dump: also draw the screen, as the window would, into a PNG file
  --record FILE      with --dump: keep every byte the program sent
  --bench            no window: measure bytes per second and time per frame
";

pub struct Args {
    pub rows: u16,
    pub cols: u16,
    dump: Option<u64>,
    input: Option<String>,
    snapshot: Option<String>,
    record: Option<String>,
    pub command: Vec<String>,
}

fn parse(raw: Vec<String>) -> Result<Args, String> {
    let mut args = Args { rows: 30, cols: 100, dump: None, input: None, snapshot: None, record: None, command: Vec::new() };
    let mut raw = raw.into_iter();
    while let Some(arg) = raw.next() {
        let mut value = || raw.next().ok_or(format!("`{arg}` needs a value"));
        match arg.as_str() {
            "--" => args.command = raw.by_ref().collect(),
            "--dump" => args.dump = Some(value()?.parse().map_err(|_| "`--dump` needs milliseconds")?),
            "--type" => args.input = Some(value()?),
            "--snapshot" => args.snapshot = Some(value()?),
            "--record" => args.record = Some(value()?),
            "--size" => {
                let text = value()?;
                let parts = text.split_once('x').and_then(|(rows, cols)| Some((rows.parse().ok()?, cols.parse().ok()?)));
                (args.rows, args.cols) = parts.ok_or("`--size` needs ROWSxCOLS")?;
            }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    if args.command.is_empty() {
        args.command = pty::default_command();
    }
    Ok(args)
}

fn run(args: Args) -> Result<(), String> {
    let Some(millis) = args.dump else { return window::run(args) };
    let run = headless::Run { command: args.command, rows: args.rows, cols: args.cols, wait: Duration::from_millis(millis), input: args.input, record: args.record };
    let terminal = headless::run(&run)?;
    headless::print(&terminal);
    args.snapshot.map_or(Ok(()), |file| headless::snapshot(&terminal, &file))
}

/// Without a console of its own, what is printed has nowhere to go unless the program that
/// started this one has a console: borrow it. Output that was redirected is not affected.
fn borrow_console() {
    #[cfg(windows)]
    {
        extern "system" {
            fn AttachConsole(process: u32) -> i32;
        }
        const PARENT: u32 = u32::MAX;
        // SAFETY: a call with no pointers; failing (no parent console) changes nothing.
        unsafe { AttachConsole(PARENT) };
    }
}

/// Appends a line to the file named by `SERENO_LOG`, when it is set. A window has no console to
/// complain to, so this is how it is asked what it saw.
pub fn log(line: &str) {
    use std::io::Write;
    let Some(file) = std::env::var_os("SERENO_LOG") else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(file, "{line}");
    }
}

fn main() {
    std::panic::set_hook(Box::new(|panic| log(&format!("panic: {panic}"))));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--dump" || arg == "--bench") {
        borrow_console();
    }
    if args.first().is_some_and(|arg| arg == "--bench") {
        if let Err(why) = bench::run() {
            eprintln!("error: {why}");
        }
        return;
    }
    if let Err(why) = parse(args).and_then(run) {
        borrow_console();
        eprintln!("error: {why}\n\n{USAGE}");
        std::process::exit(2);
    }
}
