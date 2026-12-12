//! Printing that outlives its reader.
//!
//! Sessions cut output (`nit commit … | head -5`), which closes the pipe while nit is
//! still working. Rust's own `println!` panics on that and a git child is ended by it:
//! until 2026-12-12 a commit cut that way was made, reported as failed, and its templates
//! were never deployed. What nit does must not depend on whether anyone reads about it.
//!
//! The macros here take the place of the standard ones in every module: `main.rs` declares
//! this module first.

use std::fmt::Arguments;
use std::io::{IsTerminal, Read, Seek, Write};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};

static CUT: AtomicBool = AtomicBool::new(false);

/// Whether something nit printed could not be delivered. A diff printed after that was
/// shown to nobody, so it does not count as seen (`AtRisk::record_seen`).
pub(crate) fn was_cut() -> bool {
    CUT.load(Ordering::Relaxed)
}

pub(crate) fn to_stdout(text: Arguments<'_>) {
    let mut out = std::io::stdout().lock();
    if out.write_fmt(text).and_then(|()| out.flush()).is_err() {
        CUT.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn to_stderr(text: Arguments<'_>) {
    if std::io::stderr().lock().write_fmt(text).is_err() {
        CUT.store(true, Ordering::Relaxed);
    }
}

macro_rules! print {
    ($($arg:tt)*) => { $crate::output::to_stdout(format_args!($($arg)*)) };
}

macro_rules! println {
    () => { $crate::output::to_stdout(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::output::to_stdout(format_args!("{}\n", format_args!($($arg)*))) };
}

macro_rules! eprintln {
    () => { $crate::output::to_stderr(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::output::to_stderr(format_args!("{}\n", format_args!($($arg)*))) };
}

/// Run a command that is a step of nit's own work, so that a closed pipe cannot end it
/// half way. On a terminal it prints as usual. Otherwise it writes to files that nit
/// passes on afterwards: not to a pipe of nit's, which a hook's background process would
/// keep open, with nit waiting for it.
pub(crate) fn run_step(cmd: &mut Command) -> std::io::Result<ExitStatus> {
    if std::io::stdout().is_terminal() && std::io::stderr().is_terminal() {
        return cmd.status();
    }
    let (mut out, mut err) = (unnamed_file()?, unnamed_file()?);
    let status = cmd
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?)
        .status();
    let read = |file: &mut std::fs::File| -> std::io::Result<String> {
        let mut said = Vec::new();
        file.rewind()?;
        file.read_to_end(&mut said)?;
        Ok(String::from_utf8_lossy(&said).into_owned())
    };
    // The step is done: failing to read back what it said must not hide how it went.
    if let Ok(said) = read(&mut err) {
        to_stderr(format_args!("{said}"));
    }
    if let Ok(said) = read(&mut out) {
        to_stdout(format_args!("{said}"));
    }
    status
}

/// A file only this process and its children can reach: it has no name once it is open.
fn unnamed_file() -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "nit-{}-{}.out",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_reports_its_own_status_and_leaves_no_file() {
        let sh = |script: &str| {
            run_step(Command::new("sh").args(["-c", script]))
                .unwrap()
                .code()
        };
        assert_eq!(sh("echo out; echo err >&2"), Some(0));
        assert_eq!(sh("exit 3"), Some(3));
        let mine = format!("nit-{}-", std::process::id());
        let left = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(&mine))
            .count();
        assert_eq!(left, 0);
    }

    #[test]
    fn a_step_does_not_wait_for_what_it_left_running() {
        let started = std::time::Instant::now();
        run_step(Command::new("sh").args(["-c", "sleep 5 & echo done"])).unwrap();
        assert!(started.elapsed().as_secs() < 4);
    }
}
