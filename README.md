# Sereno

A terminal for Windows that stays out of the way: one small native program, no browser engine
inside, and a core whose arithmetic is proved instead of tested.

![A file read beside the terminal](docs/reading.png)

Sereno runs your shell and full-screen programs such as Claude Code or vim. It is early: expect
rough edges, and please report them.

## What it does

- **Terminals you can keep an eye on.** A main window lists every open terminal with what it
  costs right now: processor, memory and how many processes are inside it.
- **A guard for runaway programs.** A terminal that stays over its share of the processor is
  not killed: its programs are put behind everything else until it calms down, and the card
  says so.
- **A reading panel.** `view notes.md` opens a file beside the terminal, in the same window.
  Markdown is laid out for reading, code gets the colours of its language, links to other files
  open in the same panel, and the panel reloads when the file changes on disk.
- **The usual things, done carefully.** Tabs, selecting and copying, search through the
  history, long lines that reflow when the window changes size, zoom, and a question before
  closing a terminal that still has a program running.

![The main window](docs/main.png)

## Run it

You need Windows 10 (1809 or later) or Windows 11, and [Rust](https://rustup.rs).

```sh
cargo run --release -p sereno                 # your shell, in a window
cargo run --release -p sereno -- -- claude    # or any other program
```

The first build takes a few minutes. The program is `target/release/sereno.exe`, a single file
of about 4 MB.

## Keys and mouse

| Do this | To |
| --- | --- |
| Drag, or double click a word | Pick text |
| Ctrl+C with text picked, Ctrl+Shift+C, right button | Copy |
| Ctrl+Shift+V, Shift+Insert, right button with nothing picked | Paste |
| Shift+drag | Pick text inside a program that uses the mouse |
| Shift+PageUp, Shift+PageDown, wheel | Look back over the history |
| Ctrl+Shift+F, then Enter and Shift+Enter | Search, and go from match to match |
| Ctrl+Shift+T, Ctrl+Shift+W, Ctrl+Tab | New tab, close tab, next tab |
| Ctrl + `+`, Ctrl + `-`, Ctrl + `0` | Bigger letters, smaller, back to the usual size |
| Ctrl+click on the name of a file | Read it beside the terminal |
| Double click on the bar | Fill the screen, or go back |

On the main window: click a card to bring its terminal in front, click its name to change it,
drag a card to put the terminals in another order.

## Reading a file beside the terminal

```sh
tools\view README.md            # Markdown, laid out for reading
tools\view shell\src\pty.rs 40  # code, opened at line 40
```

Put `tools` on your `PATH` to type just `view`. Ctrl+click on a path the terminal shows, such
as `src\lib.rs:42` in a compiler error, does the same and goes to that line.

Click the panel to give it the keyboard: the arrows, PageUp, PageDown, Home and End move
through the file, Ctrl+Shift+F searches it, and Esc closes it. Drag the line between the
terminal and the panel to give either more room.

## Settings

Sereno reads `%APPDATA%\sereno\config.toml` when it starts. Everything in it is optional.

```toml
shell = "cmd.exe"            # the program a new terminal starts; PowerShell when left out
font = "consola.ttf"         # a file among the fonts of Windows, or a whole path
size = 16                    # from 8 to 40
background = "#1B2B34"
foreground = "#F0F4F8"
color2 = "#99C794"           # color0 to color15: the sixteen colours programs use by number
```

A line that is not understood is skipped and the rest still applies. Set `SERENO_CONFIG` to use
a file somewhere else, and `SERENO_LOG` to a file name to have Sereno write down what it does.

## How it is built

Three layers, and each one decides less than the one before.

| Path | What it is |
| --- | --- |
| `contracts/` | What each decision must be, written in [Pacto](https://github.com/edinsonjohender/pacto-lang) |
| `impl/` | Rust generated from the contracts and accepted only after a proof. Never edited by hand |
| `engine/` | Everything else that is decided: the screen, the tabs, the reading panel. No window, no input or output, so it runs under tests |
| `shell/` | The native window, the pseudo-terminal (ConPTY), the fonts, the clipboard. It decides nothing |

There is no web view: Sereno draws its own pixels with `winit`, `softbuffer` and `fontdue`.

### What is proved

Fifteen modules and 79 operations, proved for every input and not only for the ones a test
happens to try. The layer they live in may touch nothing outside itself.

| Module | Decides | Proved |
| --- | --- | --- |
| `utf8` | Which bytes form a character | Only Unicode scalar values come out; an invalid byte never loops |
| `parser` | What is text and what is a control sequence | The state machine is total: no input leaves the terminal stuck |
| `params` | The numbers of a control sequence | A number stops at 65535 and never wraps |
| `cursor` | Where the next character goes | The cursor and the scrolling region are always on the screen |
| `edit` | Which cells an erase, insert or delete touches | Every range is inside the screen |
| `history` | Where a line that scrolled away is kept | Every position is inside the ring |
| `color` | The 240 fixed colours of the palette | The arithmetic matches the xterm formula and does not overflow |
| `layout` | How many cells fit, which cell a point is on, how wide a tab is | Asking for a window of N cells gives exactly N cells; the size of the letters stays within its limits |
| `usage` | What a terminal costs, when the guard slows it, when closing asks | A share is never more than the whole; programs are behind exactly while their terminal is shown as stuck; closing asks only while a program is running |
| `roster` | The order of the cards, which names are accepted | A drag never loses a card or sends one off the list; a name is never longer than 32 characters |
| `selection` | Which columns are picked, what a word is | What is picked stays on its text while lines scroll |
| `finding` | Which match comes next, where the window goes to show it | The match in front always exists |
| `reflow` | How many rows a line takes at a width | No cell is lost or put twice, and the cursor is on the screen that results |
| `reading` | How the window is divided, how far a file is scrolled | Neither side falls under its least; the text never scrolls past its ends |

```sh
cargo test -p sereno-engine   # the engine, with no window
pacto check . --locked        # every contract, and every implementation proved again
```

Building Sereno needs only Rust: the generated code is in the repository. Changing a contract
needs `pacto` and Z3.

### What is not proved

- The engine and the shell. They are hand-written Rust, checked by tests and by use.
- That Sereno behaves like xterm. The contracts say what this terminal does; whether that is
  what programs expect was checked by running them.
- Anything about time or memory.

## Not there yet

Several terminals side by side in one window, italics, the bell, links to the web, colour emoji
and ligatures, coming back to the terminals that were open, and any platform but Windows.

## License

[MIT](LICENSE).