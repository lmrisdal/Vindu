//! A spinner on its own line while something slow runs, so a long winget
//! install doesn't look stuck. Only shown when stdout is a terminal.

use std::io::{IsTerminal, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// Quick steps finish before this and never show a spinner.
const DELAY: Duration = Duration::from_millis(300);
const TICK: Duration = Duration::from_millis(100);
/// Keeps the line short enough not to wrap, so `\r` can clear it.
const MAX_TEXT: usize = 60;

/// Runs `f`, showing `text` with a spinner and elapsed time until it returns.
/// The spinner line is cleared afterwards.
pub fn spin<T>(text: &str, f: impl FnOnce() -> T) -> T {
    if !std::io::stdout().is_terminal() {
        return f();
    }
    let text: String = if text.chars().count() > MAX_TEXT {
        let mut short: String = text.chars().take(MAX_TEXT - 3).collect();
        short.push_str("...");
        short
    } else {
        text.to_string()
    };
    let (done, wait) = mpsc::channel::<()>();
    thread::scope(|scope| {
        scope.spawn(move || {
            let start = Instant::now();
            if wait.recv_timeout(DELAY) != Err(RecvTimeoutError::Timeout) {
                return;
            }
            let mut stdout = std::io::stdout();
            let mut width = 0;
            for frame in FRAMES.iter().cycle() {
                let secs = start.elapsed().as_secs();
                let line = format!("    {frame} {text} {secs}s");
                width = width.max(line.chars().count());
                let _ = write!(stdout, "\r{line}");
                let _ = stdout.flush();
                if wait.recv_timeout(TICK) != Err(RecvTimeoutError::Timeout) {
                    break;
                }
            }
            let _ = write!(stdout, "\r{}\r", " ".repeat(width));
            let _ = stdout.flush();
        });
        let result = f();
        // Waits for the spinner to clear its line before anything else prints.
        drop(done);
        result
    })
}
