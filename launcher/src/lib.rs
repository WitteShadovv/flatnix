// SPDX-License-Identifier: GPL-3.0-or-later
//
//! flatnix: Flatpak's bubblewrap sandbox for Nix-installed apps.
//! See docs/architecture.md for the binding design.

pub mod context;
pub mod cves;
pub mod dbus;
pub mod dconf;
pub mod doctor;
pub mod gshell;
pub mod gvariant;
pub mod gvdb;
pub mod imperative;
pub mod inspect;
pub mod keyfile;
pub mod overrides;
pub mod permdiff;
pub mod permview;
pub mod profile;
pub mod run;
pub mod shim;
pub mod spawn;
pub mod unichar;
pub mod util;

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static DEBUG: AtomicBool = AtomicBool::new(false);
/// Reference point of the debug timestamps (set by `set_debug(true)`).
static DEBUG_T0: OnceLock<Instant> = OnceLock::new();
/// The program name that prefixes every message (`set_program`).
static PROGRAM: OnceLock<String> = OnceLock::new();
/// The app the messages are about, once its profile is loaded (`set_app_id`).
static APP_ID: OnceLock<String> = OnceLock::new();

/// The launcher's own messages of this run, kept for the log of a failed
/// start (`record_messages`, docs/troubleshooting.md "When an app fails at
/// start"). `None`: not recording.
static RECORD: Mutex<Option<Recorder>> = Mutex::new(None);

/// Most bytes of messages `RECORD` keeps; later lines are counted, not kept.
pub const RECORD_CAP: usize = 256 * 1024;

#[derive(Default)]
struct Recorder {
    buf: String,
    dropped: usize,
}

impl Recorder {
    fn push(&mut self, line: &str) {
        if self.dropped > 0 || self.buf.len() + line.len() + 1 > RECORD_CAP {
            self.dropped += 1;
            return;
        }
        self.buf.push_str(line);
        self.buf.push('\n');
    }

    fn text(&self) -> String {
        let mut s = self.buf.clone();
        if self.dropped > 0 {
            s.push_str(&format!(
                "[{} more lines not kept: the log is capped at {} KiB]\n",
                self.dropped,
                RECORD_CAP / 1024
            ));
        }
        s
    }
}

/// Keep every message of this process from now on, debug lines included
/// whether or not `FLATNIX_DEBUG` is set, up to `RECORD_CAP` bytes.
pub fn record_messages() {
    DEBUG_T0.get_or_init(Instant::now);
    if let Ok(mut r) = RECORD.lock() {
        r.get_or_insert_with(Recorder::default);
    }
}

/// The messages kept since `record_messages` (None: not recording).
pub fn recorded_messages() -> Option<String> {
    RECORD.lock().ok()?.as_ref().map(Recorder::text)
}

fn recording() -> bool {
    RECORD.lock().map(|r| r.is_some()).unwrap_or(false)
}

fn record(line: &str) {
    if let Ok(mut r) = RECORD.lock() {
        if let Some(r) = r.as_mut() {
            r.push(line);
        }
    }
}

/// The app ID set with `set_app_id`, if any.
pub fn app_id() -> Option<&'static str> {
    APP_ID.get().map(String::as_str)
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Enable debug logging (`FLATNIX_DEBUG`).
pub fn set_debug(on: bool) {
    if on {
        DEBUG_T0.get_or_init(Instant::now);
    }
    DEBUG.store(on, Ordering::Relaxed);
}

pub fn debug_enabled() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

/// Whether a `FLATNIX_DEBUG` value asks for debug output: any value but
/// empty, `0`, `false`, `no` or `off` (in any case).
pub fn debug_value_enabled(v: Option<&std::ffi::OsStr>) -> bool {
    v.is_some_and(|v| {
        !v.is_empty()
            && !["0", "false", "no", "off"]
                .iter()
                .any(|off| v.to_str().is_some_and(|v| v.eq_ignore_ascii_case(off)))
    })
}

/// `set_debug` from `FLATNIX_DEBUG` in this process's environment.
pub fn set_debug_from_env() {
    if debug_value_enabled(std::env::var_os("FLATNIX_DEBUG").as_deref()) {
        set_debug(true);
    }
}

/// The name messages are prefixed with. Each binary sets its own before it
/// logs anything; the first call wins.
pub fn set_program(name: &str) {
    let _ = PROGRAM.set(name.to_string());
}

/// The app ID messages carry from now on (`flatnix-run[<id>]: ...`). Set
/// once the profile is loaded (its app ID is validated by then); the first
/// call wins.
pub fn set_app_id(id: &str) {
    let _ = APP_ID.set(id.to_string());
}

/// `<program>` or `<program>[<app id>]`: the prefix of every message. A
/// binary that did not call `set_program` is named after its executable.
pub fn tag() -> String {
    let prog = PROGRAM.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
            .unwrap_or_else(|| "flatnix".to_string())
    });
    match APP_ID.get() {
        Some(id) => format!("{}[{}]", prog, id),
        None => prog.clone(),
    }
}

/// Write one line to stderr. A failed write (closed or full stderr) is
/// ignored: there is nowhere left to report it, and `eprintln!` would
/// panic instead.
fn stderr_line(line: &str) {
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(line.as_bytes()).and_then(|()| e.write_all(b"\n"));
}

/// Log a decision to stderr when `FLATNIX_DEBUG` is set.
/// Also kept for the log of a failed start when recording
/// (`record_messages`).
pub fn debug(msg: &str) {
    let on = debug_enabled();
    if on || recording() {
        // Milliseconds since start-up, for launch profiling (`FLATNIX_DEBUG`).
        let ms = DEBUG_T0.get().map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        let line = debug_line(&tag(), ms, msg);
        record(&line);
        if on {
            stderr_line(&line);
        }
    }
}

/// `<tag>: debug: [<ms>ms] <msg>`. vm-bench parses this format
/// (tests/vm/benchprobe.py, tests/vm/test_benchprobe.py).
fn debug_line(tag: &str, ms: f64, msg: &str) -> String {
    format!("{}: debug: [{:8.3}ms] {}", tag, ms, util::one_line(msg))
}

fn warn_line(msg: &str) -> String {
    format!("{}: warning: {}", tag(), util::one_line(msg))
}

/// A message of `error`. A usage text may follow it on lines of its own; a
/// newline before anything else than `usage:` or an indented line is
/// escaped, so that a name with a newline in it cannot pass for a line of
/// the launcher.
fn error_line(msg: &str) -> String {
    let mut out = format!("{}: ", tag());
    for (i, l) in msg.split('\n').enumerate() {
        if i > 0 {
            let own = l.is_empty() || l.starts_with(' ') || l.starts_with("usage:");
            out.push_str(if own { "\n" } else { "\\n" });
        }
        out.push_str(&util::one_line(l));
    }
    out
}

pub fn warn(msg: &str) {
    let line = warn_line(msg);
    record(&line);
    stderr_line(&line);
}

/// An error or notice for the user: `<tag>: <msg>` on stderr.
pub fn error(msg: &str) {
    let line = error_line(msg);
    record(&line);
    stderr_line(&line);
}

/// A warning that also goes to the systemd journal (priority `warning`,
/// `SYSLOG_IDENTIFIER` the program name), for events while an app runs
/// whose stderr nobody may be reading (an app started from a menu). The
/// journal is optional: without its socket only stderr gets the line.
pub fn warn_journal(msg: &str) {
    warn(msg);
    journal(&warn_line(msg));
}

/// `line` to the systemd journal only (priority `warning`,
/// `SYSLOG_IDENTIFIER` the program name: `journalctl -t flatnix-run`);
/// nothing without the journal's socket.
pub fn journal(line: &str) {
    let prog = PROGRAM.get().map_or("flatnix", String::as_str);
    let payload = journal_payload(prog, APP_ID.get().map(String::as_str), line);
    if let Ok(s) = std::os::unix::net::UnixDatagram::unbound() {
        let _ = s.send_to(&payload, "/run/systemd/journal/socket");
    }
}

/// One entry in the journal's native protocol (systemd.journal-fields(7),
/// "Native Protocol"): the message as a binary field, so that any byte in
/// it is safe.
fn journal_payload(prog: &str, app_id: Option<&str>, msg: &str) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(b"PRIORITY=4\n");
    for (k, v) in [("SYSLOG_IDENTIFIER", Some(prog)), ("FLATNIX_APP_ID", app_id)] {
        if let Some(v) = v.filter(|v| !v.contains('\n')) {
            p.extend_from_slice(format!("{}={}\n", k, v).as_bytes());
        }
    }
    p.extend_from_slice(b"MESSAGE\n");
    p.extend_from_slice(&(msg.len() as u64).to_le_bytes());
    p.extend_from_slice(msg.as_bytes());
    p.push(b'\n');
    p
}

/// Writing to stdout without panicking. `print!` panics when stdout is a
/// closed pipe (`flatnix-run --help | head -1`) or a full disk, and the
/// release profile's `panic = "abort"` turns that into SIGABRT and a core
/// dump.
pub mod out {
    use std::io::{self, Write};

    /// The exit status after stdout turned out to be a closed pipe: 141
    /// (128 + SIGPIPE), what a shell reports for a program the signal
    /// killed, so `set -o pipefail` sees the same as with coreutils.
    pub const EXIT_BROKEN_PIPE: i32 = 141;

    /// Write all of `s` to stdout and flush it.
    pub fn write_stdout(s: &str) -> io::Result<()> {
        let mut o = io::stdout().lock();
        o.write_all(s.as_bytes())?;
        o.flush()
    }

    /// What a failed stdout write ends in: quietly `EXIT_BROKEN_PIPE` for a
    /// closed pipe, else `<tag>: stdout: <error>` and exit 1.
    pub fn exit_on_error(e: &io::Error) -> ! {
        if e.kind() == io::ErrorKind::BrokenPipe {
            std::process::exit(EXIT_BROKEN_PIPE);
        }
        crate::error(&format!("stdout: {}", e));
        std::process::exit(1);
    }

    /// `write_stdout`, exiting (`exit_on_error`) when it fails.
    pub fn print(s: &str) {
        if let Err(e) = write_stdout(s) {
            exit_on_error(&e);
        }
    }

    /// `print` with a newline appended.
    pub fn println(s: &str) {
        let mut line = String::with_capacity(s.len() + 1);
        line.push_str(s);
        line.push('\n');
        print(&line);
    }
}

/// Reports that the running unit test skipped (all or part of) its checks,
/// as a line `SKIPPED <test>: <reason>`. libtest captures `eprintln!` of a
/// passing test, so a plain `cargo test` would show nothing: this writes to
/// the stderr handle itself, which libtest does not capture (the
/// integration tests have the same in tests/common).
#[cfg(test)]
pub(crate) fn test_skip(reason: &str) {
    use std::io::Write;
    let t = std::thread::current();
    // one write, so that the line is not split by libtest's own output
    let line = format!("SKIPPED {}: {}\n", t.name().unwrap_or("?"), reason);
    let _ = std::io::stderr().write_all(line.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn debug_line_format() {
        // The lines tests/vm/test_benchprobe.py feeds vm-bench's parser.
        assert_eq!(
            debug_line("flatnix-run[org.gnome.TextEditor]", 14.0, "exec bwrap --args 3 -- app"),
            "flatnix-run[org.gnome.TextEditor]: debug: [  14.000ms] exec bwrap --args 3 -- app"
        );
        assert_eq!(
            debug_line("flatnix-run", 0.12, "start"),
            "flatnix-run: debug: [   0.120ms] start"
        );
    }

    #[test]
    fn journal_payload_format() {
        let mut want = b"PRIORITY=4\nSYSLOG_IDENTIFIER=flatnix-run\nFLATNIX_APP_ID=org.example.App\nMESSAGE\n".to_vec();
        want.extend_from_slice(&5u64.to_le_bytes());
        want.extend_from_slice(b"a\nb=c\n");
        assert_eq!(journal_payload("flatnix-run", Some("org.example.App"), "a\nb=c"), want);
        // no app ID yet, and a field value with a newline is left out
        let p = journal_payload("x\ny", None, "m");
        assert!(p.starts_with(b"PRIORITY=4\nMESSAGE\n"), "{:?}", p);
    }

    #[test]
    fn recorder_caps_and_counts() {
        let mut r = Recorder::default();
        r.push("first");
        assert_eq!(r.text(), "first\n");
        let big = "x".repeat(RECORD_CAP);
        r.push(&big);
        r.push("later");
        let t = r.text();
        assert!(t.starts_with("first\n"));
        assert!(!t.contains("xxx"), "a line past the cap was kept");
        assert!(
            t.ends_with("[2 more lines not kept: the log is capped at 256 KiB]\n"),
            "{}",
            t
        );
        assert!(t.len() < RECORD_CAP);
    }

    /// A name an app chose cannot send escape sequences to the terminal,
    /// hide text, or forge a line.
    #[test]
    fn messages_escape_control_characters() {
        let name = "a\u{1b}]0;owned\u{7}\u{202e}b\u{9b}31m\nflatnix: forged";
        let escaped = "a\\u{1b}]0;owned\\u{7}\\u{202e}b\\u{9b}31m";
        for l in [warn_line(name), debug_line("t", 1.0, name)] {
            assert!(l.ends_with(&format!("{}\\nflatnix: forged", escaped)), "{:?}", l);
            assert!(!l.chars().any(char::is_control), "{:?}", l);
        }
        assert!(error_line(name).ends_with(&format!("{}\\nflatnix: forged", escaped)));
        assert!(error_line("no file\nusage: x\n  y\n").ends_with("no file\nusage: x\n  y\n"));
        assert!(warn_line("caf\u{e9} \"~/x\"").ends_with("caf\u{e9} \"~/x\""));
    }

    #[test]
    fn debug_values() {
        for v in ["1", "true", "yes", "2", "on"] {
            assert!(debug_value_enabled(Some(OsStr::new(v))), "{}", v);
        }
        for v in ["0", "false", "FALSE", "no", "Off"] {
            assert!(!debug_value_enabled(Some(OsStr::new(v))), "{}", v);
        }
        assert!(!debug_value_enabled(Some(OsStr::new(""))));
        assert!(!debug_value_enabled(None));
    }
}
