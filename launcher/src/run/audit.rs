// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Audit mode, first version (`FLATNIX_AUDIT=1`, "Audit mode" in
//! docs/troubleshooting.md; the trade-off is in
//! docs/security-tradeoffs/09-smaller-trade-offs.md).
//!
//! With `FLATNIX_AUDIT=1` the session bus proxy runs with `--log` and
//! writes its log into a pipe that the launcher reads while the sandbox
//! runs. The launcher records what the proxy refused and, when the sandbox
//! has exited, prints on stderr the permission lines that would have
//! allowed it. The app runs with exactly the sandbox it has without audit
//! mode: only the proxy's arguments gain `--log`, nothing is granted and
//! nothing is written.
//!
//! What the log can attribute without guessing (xdg-dbus-proxy's
//! flatpak-proxy.c, `print_outgoing_header`, `validate_arg0_name` and the
//! `HANDLE_HIDE`/`HANDLE_DENY` paths):
//!
//! * a message from the app to a well-known name it may not see:
//!   `C<n>: -> <name> call <iface>.<member> at <path>`, then `*HIDDEN*`.
//!   `--talk-name=<name>` allows it;
//! * `RequestName` of a name the app may not own: the call line,
//!   `Filtering message due to arg0 <name>, ...`, then `*HIDDEN*` or
//!   `*DENIED*`. `--own-name=<name>` allows it;
//! * `StartServiceByName` of a name the app may not talk to: the same
//!   lines. `--talk-name=<name>` allows it;
//! * a message to a name the app can see that is refused (`*DENIED*`
//!   without an arg0 line): its call rules refused the method, or the app
//!   has the name only at see level (`--see-name`), where every call is
//!   refused. The log does not say which, so no line is printed: a
//!   `--talk-name` would widen more than the call rules the app was given.
//!
//! A refused `NameHasOwner`/`GetNameOwner` is a lookup, not a use, and is
//! not recorded. Only the session bus is logged: the proxy serves every
//! bus from one process and its log does not name the bus of a line.
//!
//! The app chooses what it asks for, so it could use the report to talk the
//! user into a grant of its choosing. Names it must never be granted this
//! way are named with the reason instead of a line: host-escape names
//! (lib/data/escape-bus-names.json, security-tradeoffs 4.3), portal names
//! (their access comes from the portal options) and portal backends. Every
//! name is checked to be a valid D-Bus name before it is recorded, every
//! line read is bounded and the number of distinct entries is capped.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use crate::util;

/// The variable that turns audit mode on (`1`).
pub const ENV: &str = "FLATNIX_AUDIT";
/// The longest line of the proxy's log that is parsed; a longer line is
/// skipped (no line the parser uses comes near it: bus names have at most
/// 255 bytes, and interface and member names as many).
pub const MAX_LINE: usize = 4096;
/// The most distinct entries kept per kind; later ones are only counted.
pub const MAX_ENTRIES: usize = 128;
/// How long the launcher waits, after the sandbox has exited, for the
/// proxy to end its log (it exits when the sandbox closes its sync pipe).
const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

/// Whether `FLATNIX_AUDIT=1` asks for audit mode.
pub fn requested() -> bool {
    std::env::var_os(ENV).is_some_and(|v| v == "1")
}

/// Splits a byte stream into lines of at most `MAX_LINE` bytes; longer
/// lines are dropped whole.
#[derive(Default)]
pub struct Lines {
    buf: Vec<u8>,
    overlong: bool,
}

impl Lines {
    /// Feed `data`; `f` gets each complete line, without its newline.
    pub fn feed(&mut self, mut data: &[u8], f: &mut dyn FnMut(&[u8])) {
        while !data.is_empty() {
            let (chunk, rest, complete) = match data.iter().position(|b| *b == b'\n') {
                Some(i) => (&data[..i], &data[i + 1..], true),
                None => (data, &data[data.len()..], false),
            };
            data = rest;
            if !self.overlong {
                if self.buf.len() + chunk.len() > MAX_LINE {
                    self.overlong = true;
                    self.buf.clear();
                } else {
                    self.buf.extend_from_slice(chunk);
                }
            }
            if complete {
                if !self.overlong {
                    f(&self.buf);
                }
                self.buf.clear();
                self.overlong = false;
            }
        }
    }
}

/// A valid well-known bus name (`g_dbus_is_name`, not unique).
fn well_known(s: &str) -> bool {
    crate::context::verify_dbus_name(s) && !s.ends_with(".*")
}

/// An interface or member name as the log prints it: D-Bus element
/// characters and dots, bounded.
fn method_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 511 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

/// A message the app sent, from its log line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sent {
    /// The destination, if it is a well-known name (None: a unique name,
    /// no destination or the bus itself).
    dest: Option<String>,
    /// `<interface>.<member>`.
    method: String,
}

/// `C<serial>: -> <dest> call|signal <iface>.<member> at <path>`, with a
/// positive serial (the proxy's own messages have negative ones).
fn parse_sent(line: &str) -> Option<Sent> {
    let rest = line.strip_prefix('C')?;
    let (serial, rest) = rest.split_once(": -> ")?;
    if serial.is_empty() || !serial.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut it = rest.splitn(4, ' ');
    let dest = it.next()?;
    let kind = it.next()?;
    let method = it.next()?;
    let tail = it.next()?;
    if !matches!(kind, "call" | "signal") || !tail.starts_with("at ") || !method_ok(method) {
        return None;
    }
    let dest = (dest != "org.freedesktop.DBus" && well_known(dest)).then(|| dest.to_string());
    Some(Sent {
        dest,
        method: method.to_string(),
    })
}

/// `Filtering message due to arg0 <name>, policy: <n> (required <m>)`.
fn parse_arg0(line: &str) -> Option<String> {
    let rest = line.strip_prefix("Filtering message due to arg0 ")?;
    let (name, _) = rest.rsplit_once(", policy: ")?;
    well_known(name).then(|| name.to_string())
}

/// What one refused message lacked.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refusal {
    /// The name is hidden: `--talk-name`.
    Talk(String),
    /// `RequestName` refused: `--own-name`.
    Own(String),
    /// A visible name that refused the method (its call rules, or a
    /// see-only grant): no line.
    Filtered { name: String, method: String },
}

/// One recorded entry: how often, and the first method seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub count: u32,
    pub example: String,
}

/// The parsed refusals of one run.
#[derive(Debug, Default)]
pub struct Recorder {
    sent: Option<Sent>,
    arg0: Option<String>,
    entries: BTreeMap<Refusal, Seen>,
    /// Refusals not kept because `MAX_ENTRIES` was reached.
    pub overflow: u64,
}

impl Recorder {
    /// Parse one line of the proxy's log.
    pub fn line(&mut self, raw: &[u8]) {
        let Ok(line) = std::str::from_utf8(raw) else {
            self.reset();
            return;
        };
        if let Some(s) = parse_sent(line) {
            self.sent = Some(s);
            self.arg0 = None;
            return;
        }
        if self.sent.is_some() && self.arg0.is_none() {
            if let Some(n) = parse_arg0(line) {
                self.arg0 = Some(n);
                return;
            }
        }
        let hidden = matches!(line, "*HIDDEN*" | "*HIDDEN* (ping)");
        let denied = matches!(line, "*DENIED*" | "*DENIED* (ping)");
        if hidden || denied {
            if let Some(r) = self.refusal(hidden) {
                let method = self.sent.as_ref().map(|s| s.method.clone()).unwrap_or_default();
                self.add(r, method);
            }
        }
        self.reset();
    }

    fn refusal(&self, hidden: bool) -> Option<Refusal> {
        let sent = self.sent.as_ref()?;
        if let Some(n) = &self.arg0 {
            return match sent.method.as_str() {
                "org.freedesktop.DBus.RequestName" => Some(Refusal::Own(n.clone())),
                "org.freedesktop.DBus.StartServiceByName" => Some(Refusal::Talk(n.clone())),
                _ => None,
            };
        }
        let dest = sent.dest.clone()?;
        Some(if hidden {
            Refusal::Talk(dest)
        } else {
            Refusal::Filtered {
                name: dest,
                method: sent.method.clone(),
            }
        })
    }

    fn add(&mut self, r: Refusal, method: String) {
        if let Some(s) = self.entries.get_mut(&r) {
            s.count = s.count.saturating_add(1);
            return;
        }
        if self.entries.len() >= MAX_ENTRIES {
            self.overflow = self.overflow.saturating_add(1);
            return;
        }
        self.entries.insert(
            r,
            Seen {
                count: 1,
                example: method,
            },
        );
    }

    fn reset(&mut self) {
        self.sent = None;
        self.arg0 = None;
    }

    /// The recorded refusals, sorted.
    pub fn entries(&self) -> &BTreeMap<Refusal, Seen> {
        &self.entries
    }
}

/// Why a name gets no permission line, or None.
pub fn withheld(name: &str) -> Option<String> {
    if let Some(n) = crate::profile::escape_bus_name(name) {
        return Some(format!(
            "host-escape name (the service behind {} runs code or injects input on the host for its caller, see \
             docs/security-tradeoffs/04-identity-permissions-and-data.md, 4.3)",
            n
        ));
    }
    if name == "org.freedesktop.portal" || name.starts_with("org.freedesktop.portal.") {
        return Some(
            "portal name (reachable already, but which portal calls are allowed comes from the portal options, \
             docs/configuration.md)"
                .to_string(),
        );
    }
    if name.starts_with("org.freedesktop.impl.portal.") {
        return Some("portal backend (an app reaches it only through the portal, which asks the user)".to_string());
    }
    None
}

fn times(n: u32) -> String {
    if n == 1 {
        "once".to_string()
    } else {
        format!("{} times", n)
    }
}

/// The report printed when the sandbox has exited.
pub fn report(app_id: &str, rec: &Recorder) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut held: Vec<String> = Vec::new();
    let mut filtered: Vec<String> = Vec::new();
    for (r, s) in rec.entries() {
        match r {
            Refusal::Talk(n) | Refusal::Own(n) => {
                let (arg, what) = match r {
                    Refusal::Own(_) => ("--own-name", "RequestName"),
                    _ => ("--talk-name", s.example.as_str()),
                };
                match withheld(n) {
                    Some(why) => held.push(format!("  {} ({}, refused {}): {}", n, arg, times(s.count), why)),
                    None if matches!(r, Refusal::Own(_)) && !own_subtree(app_id, n) => lines.push(format!(
                        "    \"{}={}\"  # {} refused {}. CHECK: not under {}, owning it lets the app answer \
                         as that service to every program that calls it",
                        arg,
                        n,
                        what,
                        times(s.count),
                        app_id
                    )),
                    None => lines.push(format!("    \"{}={}\"  # {} refused {}", arg, n, what, times(s.count))),
                }
            }
            Refusal::Filtered { name, method } => {
                filtered.push(format!("  {} {} (refused {})", name, method, times(s.count)))
            }
        }
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "flatnix audit of {}: what the session bus proxy refused in this run",
        app_id
    );
    if lines.is_empty() && held.is_empty() && filtered.is_empty() {
        let _ = writeln!(out, "  nothing was refused.");
    }
    if !lines.is_empty() {
        let _ = writeln!(
            out,
            "Permission lines that would have allowed it. Read each one before you add it, because the \
             app chose what it asked for. The key can be the package name or the app ID \
             (apps.<name>.permissions):"
        );
        let _ = writeln!(out, "  security.flatnix.apps.\"{}\".permissions = [", app_id);
        for l in &lines {
            let _ = writeln!(out, "{}", l);
        }
        let _ = writeln!(out, "  ];");
    }
    if !held.is_empty() {
        let _ = writeln!(out, "Not suggested, on purpose:");
        for l in &held {
            let _ = writeln!(out, "{}", l);
        }
    }
    if !filtered.is_empty() {
        let _ = writeln!(
            out,
            "Not suggested: the name is visible to the app, and its call rules or a see-only grant refused \
             these (the log does not say which, so no line is printed):"
        );
        for l in &filtered {
            let _ = writeln!(out, "{}", l);
        }
    }
    if rec.overflow > 0 {
        let _ = writeln!(
            out,
            "  {} more refusals not listed (more than {} distinct entries).",
            rec.overflow, MAX_ENTRIES
        );
    }
    let _ = writeln!(
        out,
        "This covers only what this run did: a feature you did not use is missing. Not recorded: the \
         system and accessibility buses, files, the network (docs/troubleshooting.md#audit-mode)."
    );
    let _ = writeln!(
        out,
        "end of the flatnix audit of {} (printed after the sandbox exited, text the app printed is above it)",
        app_id
    );
    out
}

/// Whether `name` is the app ID or below it (`<app_id>.<more>`): a name
/// the app owns as itself, not one other programs know as a service.
fn own_subtree(app_id: &str, name: &str) -> bool {
    name == app_id || name.strip_prefix(app_id).is_some_and(|r| r.starts_with('.'))
}

/// Audit mode as prepared for a launch: the read end of the proxy's log
/// pipe, read once the sandbox has started (`start`).
pub struct Pending {
    pub app_id: String,
    pub log: OwnedFd,
    /// `FLATNIX_LOG_DBUS` also asks for the session bus log: the raw log
    /// goes on to stdout, where the proxy would have written it.
    pub echo: bool,
}

/// Audit mode while the sandbox runs: a thread reads the proxy's log.
pub struct Running {
    app_id: String,
    rec: Arc<Mutex<Recorder>>,
    done: mpsc::Receiver<()>,
}

impl Pending {
    /// Start reading the log. Called after the sandbox's process has been
    /// forked, so that no fork happens while the thread runs.
    pub fn start(self) -> Running {
        let rec = Arc::new(Mutex::new(Recorder::default()));
        let (tx, done) = mpsc::channel();
        let r = rec.clone();
        let Pending { app_id, log, echo } = self;
        let spawned = std::thread::Builder::new().name("audit".into()).spawn(move || {
            read_log(&log, echo, &r);
            let _ = tx.send(());
        });
        // No reader: the proxy's writes to the pipe fail with EPIPE. It
        // keeps SIGPIPE ignored with a log pipe (proxy::start), so this
        // costs the report, not the app's session bus.
        if let Err(e) = spawned {
            crate::warn(&format!("audit: cannot read the D-Bus proxy's log: {}", e));
        }
        Running { app_id, rec, done }
    }
}

fn read_log(fd: &OwnedFd, echo: bool, rec: &Mutex<Recorder>) {
    let mut lines = Lines::default();
    let mut buf = vec![0u8; 16384];
    loop {
        // SAFETY: valid buffer of buf.len() bytes, our fd.
        let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n < 0 && util::errno() == libc::EINTR {
            continue;
        }
        if n <= 0 {
            break;
        }
        let data = &buf[..n as usize];
        if echo {
            let _ = util::write_all(1, data);
        }
        if let Ok(mut r) = rec.lock() {
            lines.feed(data, &mut |l| r.line(l));
        }
    }
}

impl Running {
    /// Wait briefly for the proxy to end its log, then print the report.
    pub fn finish(self) {
        let complete = self.done.recv_timeout(DRAIN_TIMEOUT).is_ok();
        let text = match self.rec.lock() {
            Ok(r) => report(&self.app_id, &r),
            Err(_) => return,
        };
        let mut e = std::io::stderr().lock();
        use std::io::Write;
        let _ = e.write_all(text.as_bytes());
        if !complete {
            let _ = e.write_all(b"  (the D-Bus proxy was still running: its last lines may be missing)\n");
        }
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
