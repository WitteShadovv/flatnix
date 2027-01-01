// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Desktop notifications for blocked actions (`notifyBlocked`,
//! "Notifications for refused D-Bus names" in docs/configuration.md; the
//! trade-off is in
//! docs/security-tradeoffs/09-smaller-trade-offs.md).
//!
//! With `options.notifyBlocked` in the profile, the session bus proxy runs
//! with `--log` and writes its log into a pipe that the launcher reads
//! while it supervises the sandbox. From that log the launcher takes only
//! what it can attribute without guessing:
//!
//! * a `RequestName` (or another `org.freedesktop.DBus` call with a name
//!   as its first argument) that the proxy refused because the app may not
//!   own, talk to or see that name (`Filtering message due to arg0 ...`,
//!   then `*HIDDEN*` or `*DENIED*`);
//! * a method call to a well-known name the app may not even see
//!   (`*HIDDEN*`): the proxy hides the name, so a `--talk-name` grant is
//!   what it lacks.
//!
//! A call the proxy denied to a name the app can see (its call filter, the
//! portal rules) has no single grant that allows it, and gets no
//! notification. The proxy's log does not say which bus a line belongs to,
//! so only the session bus logs: with `FLATNIX_LOG_DBUS` set the log goes
//! to stdout as before and no notification is sent.
//!
//! The notification names the app, the refused name and, when one exists,
//! the line of Nix configuration that grants it. It never applies a grant.
//! The app chooses what it tries, so it could use the notification to talk
//! the user into a grant of its choosing: host-escape names
//! (lib/data/escape-bus-names.json, security-tradeoffs 4.3) and names the
//! portal settings withhold get no line to copy, only an explanation. Names
//! are validated as D-Bus bus names (the proxy's log could otherwise carry
//! anything the app put in a message), escaped for notification markup and
//! shortened. Each name is notified once per launch, at most
//! `MAX_PER_LAUNCH` times and not more often than every `MIN_INTERVAL`.

use std::collections::HashSet;
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

use crate::dbus::{Connection, Value};
use crate::util::{self, Error, Result};

/// The most notifications one launch sends.
pub const MAX_PER_LAUNCH: u32 = 5;
/// The shortest time between two notifications of one launch.
pub const MIN_INTERVAL: Duration = Duration::from_secs(5);
/// A bus name longer than this is shown shortened and gets no line.
pub const MAX_SHOWN_NAME: usize = 120;
/// The longest line read from the proxy's log; a longer line is dropped
/// (no line the parser uses is near it: bus names have at most 255 bytes).
const MAX_LINE: usize = 4096;
/// How long a notification may take before the launcher gives up on it.
const SEND_TIMEOUT: Duration = Duration::from_secs(1);
/// After this many failed sends the launcher stops trying.
const MAX_SEND_FAILURES: u32 = 2;
/// One read from the proxy's log.
const READ_CHUNK: usize = 16384;
/// The most reads one wake of the supervisor does: four times a default
/// pipe's capacity (64 KiB), so a wake normally drains the pipe, but a
/// proxy that writes as fast as the launcher reads cannot keep the
/// supervisor from its signals and children. poll wakes it again for the
/// rest.
const READS_PER_WAKE: usize = 16;

/// What the app lacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// `--talk-name`: a call to the name, or a request that needs it
    /// visible.
    Talk,
    /// `--own-name`: `RequestName`.
    Own,
}

impl Kind {
    fn verb(self) -> &'static str {
        match self {
            Kind::Talk => "talk to",
            Kind::Own => "own",
        }
    }

    fn finish_arg(self) -> &'static str {
        match self {
            Kind::Talk => "--talk-name",
            Kind::Own => "--own-name",
        }
    }
}

/// A refusal the launcher can attribute.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Block {
    pub kind: Kind,
    pub name: String,
}

/// Whether `s` is a valid well-known D-Bus bus name (not a unique `:1.x`
/// name): at most 255 bytes, two or more elements of `[A-Za-z0-9_-]`, no
/// element empty or starting with a digit.
pub fn is_well_known_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 255 || s.starts_with(':') {
        return false;
    }
    let mut n = 0;
    for el in s.split('.') {
        n += 1;
        let Some(first) = el.bytes().next() else { return false };
        if first.is_ascii_digit() {
            return false;
        }
        if !el.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return false;
        }
    }
    n >= 2
}

/// A message from the app, as `--log` prints it (print_outgoing_header in
/// xdg-dbus-proxy's flatpak-proxy.c): `C<serial>: -> <dest> call
/// <interface>.<member> at <path>`. The proxy's own calls have negative
/// serials ("fake ...") and are not the app's.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Call {
    dest: String,
}

fn parse_call(line: &str) -> Option<Call> {
    let rest = line.strip_prefix('C')?;
    let (serial, rest) = rest.split_once(": -> ")?;
    if serial.is_empty() || !serial.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut it = rest.split(' ');
    let dest = it.next()?;
    if it.next()? != "call" {
        return None;
    }
    let _member = it.next()?;
    if it.next()? != "at" {
        return None;
    }
    let _path = it.next()?;
    if it.next().is_some() {
        return None;
    }
    Some(Call { dest: dest.to_string() })
}

/// `Filtering message due to arg0 <name>, policy: <p> (required <r>)`
/// (validate_arg0_name): the name and the policy the call required
/// (1 see, 2 talk, 3 own).
fn parse_arg0(line: &str) -> Option<(String, u8)> {
    let rest = line.strip_prefix("Filtering message due to arg0 ")?;
    let (name, rest) = rest.rsplit_once(", policy: ")?;
    let (_have, rest) = rest.split_once(" (required ")?;
    let required: u8 = rest.strip_suffix(')')?.parse().ok()?;
    Some((name.to_string(), required))
}

/// Reads the proxy's log line by line. A verdict belongs to the message
/// printed right before it (the proxy handles one message at a time); any
/// other line in between ends the message.
#[derive(Debug, Default)]
pub struct LogParser {
    call: Option<Call>,
    arg0: Option<(String, u8)>,
}

impl LogParser {
    pub fn line(&mut self, line: &str) -> Option<Block> {
        if let Some(c) = parse_call(line) {
            self.call = Some(c);
            self.arg0 = None;
            return None;
        }
        if self.call.is_some() && self.arg0.is_none() {
            if let Some(a) = parse_arg0(line) {
                self.arg0 = Some(a);
                return None;
            }
        }
        let call = self.call.take();
        let arg0 = self.arg0.take();
        let hidden = line.starts_with("*HIDDEN*");
        if !hidden && !line.starts_with("*DENIED*") {
            return None;
        }
        let call = call?;
        let block = if call.dest == "org.freedesktop.DBus" {
            // a bus method with a name argument: RequestName (own),
            // StartServiceByName and the like (talk or see)
            let (name, required) = arg0?;
            let kind = match required {
                3 => Kind::Own,
                1 | 2 => Kind::Talk,
                _ => return None,
            };
            Block { kind, name }
        } else if hidden && arg0.is_none() {
            // the name is not even visible: it lacks a talk grant
            Block {
                kind: Kind::Talk,
                name: call.dest,
            }
        } else {
            // denied by the call filter of a name the app can see: no
            // single grant allows it
            return None;
        };
        is_well_known_name(&block.name).then_some(block)
    }
}

/// Why a block gets no line to copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoLine {
    /// The name runs code or injects input on the host
    /// (lib/data/escape-bus-names.json).
    HostEscape,
    /// A portal name that the portal settings withhold
    /// (`dynamicLauncher`, `spawn`).
    Portal,
    /// Owning a portal's name: the app would stand in for the portal. No
    /// setting grants that.
    PortalOwn,
    /// The name is longer than `MAX_SHOWN_NAME`.
    TooLong,
}

/// Whether `name` is, or lies below, a host-escape name (or is a
/// KDBusService instance name of one, `profile::bus_name_covers`).
pub fn is_escape_name(name: &str) -> bool {
    crate::profile::escape_bus_names()
        .iter()
        .any(|e| crate::profile::bus_name_covers(name, e))
}

/// Why `b` gets no Nix line, if it does not.
pub fn no_line(b: &Block, access: super::proxy::PortalAccess) -> Option<NoLine> {
    if is_escape_name(&b.name) {
        return Some(NoLine::HostEscape);
    }
    // every portal name, whatever the settings allow the app to call there
    if b.kind == Kind::Own
        && super::proxy::covered_portal_names(&b.name, super::proxy::PortalAccess::default()).is_some()
    {
        return Some(NoLine::PortalOwn);
    }
    if super::proxy::covered_portal_names(&b.name, access).is_some() {
        return Some(NoLine::Portal);
    }
    if b.name.len() > MAX_SHOWN_NAME {
        return Some(NoLine::TooLong);
    }
    None
}

/// `&`, `<` and `>` as entities (the notification spec's body markup is a
/// subset of XML; servers without markup show the text as it is). Valid
/// bus names and app IDs contain none of them; this is defence in depth.
pub fn escape_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// `s` cut to `max` characters, with an ellipsis when cut.
pub fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// The Nix line that grants `b` to app `app_id`.
pub fn nix_line(app_id: &str, b: &Block) -> String {
    format!(
        "security.flatnix.apps.\"{}\".permissions = [ \"{}={}\" ];",
        app_id,
        b.kind.finish_arg(),
        b.name
    )
}

/// Summary and body of the notification for `b`.
pub fn message(app_id: &str, b: &Block, why: Option<NoLine>) -> (String, String) {
    let app = escape_markup(&shorten(app_id, MAX_SHOWN_NAME));
    let name = escape_markup(&shorten(&b.name, MAX_SHOWN_NAME));
    let summary = format!("{}: D-Bus access refused", app);
    let head = format!("The sandbox did not let {} {} {}.", app, b.kind.verb(), name);
    let body = match why {
        None => format!(
            "{}\n\nIf the app needs it, add this line to your configuration and rebuild:\n\n{}\n\n\
             flatnix never adds it for you. Grant it only if you trust the app with this name.",
            head,
            escape_markup(&nix_line(app_id, b))
        ),
        Some(NoLine::HostEscape) => format!(
            "{}\n\nThis name can run programs or inject input outside the sandbox, so no grant is \
             suggested. See \"Host-escape grants\" in docs/security-tradeoffs (4.3).",
            head
        ),
        Some(NoLine::Portal) => format!(
            "{}\n\nThis portal name is governed by the dynamicLauncher and spawn settings, not by \
             a bus grant. See docs/configuration.md.",
            head
        ),
        Some(NoLine::PortalOwn) => format!(
            "{}\n\nThis is the name of a desktop portal: owning it would let the app stand in for the \
             portal, so no grant is suggested.",
            head
        ),
        Some(NoLine::TooLong) => format!("{}\n\nThe name is too long to show in full.", head),
    };
    (summary, body)
}

/// Once per name and kind, at most `MAX_PER_LAUNCH`, at least
/// `MIN_INTERVAL` apart.
#[derive(Debug, Default)]
pub struct Limiter {
    seen: HashSet<Block>,
    sent: u32,
    last: Option<Instant>,
}

impl Limiter {
    /// Whether `b` may be notified now; records it if so.
    pub fn allow(&mut self, b: &Block, now: Instant) -> bool {
        if self.seen.contains(b) || self.sent >= MAX_PER_LAUNCH {
            return false;
        }
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < MIN_INTERVAL)
        {
            return false;
        }
        self.seen.insert(b.clone());
        self.sent += 1;
        self.last = Some(now);
        true
    }
}

/// Where notifications go.
pub trait Sink {
    /// Send one; false if it failed.
    fn send(&mut self, summary: &str, body: &str) -> bool;
}

/// `org.freedesktop.Notifications.Notify` on the host's session bus (the
/// launcher's own, never the sandbox's).
#[derive(Default)]
pub struct Desktop {
    conn: Option<Connection>,
}

impl Sink for Desktop {
    fn send(&mut self, summary: &str, body: &str) -> bool {
        if self.conn.is_none() {
            match Connection::session(false) {
                Ok(c) => self.conn = Some(c),
                Err(e) => {
                    crate::debug(&format!("notifyBlocked: no session bus: {}", e.message));
                    return false;
                }
            }
        }
        let Some(c) = self.conn.as_mut() else { return false };
        let r = c.call(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            vec![
                Value::Str("flatnix".into()),
                Value::U32(0),
                Value::Str("dialog-warning".into()),
                Value::Str(summary.into()),
                Value::Str(body.into()),
                Value::Array("s".into(), vec![]),
                Value::Array("{sv}".into(), vec![]),
                Value::I32(-1),
            ],
            vec![],
            SEND_TIMEOUT,
        );
        match r {
            Ok(_) => true,
            Err(e) => {
                crate::debug(&format!("notifyBlocked: Notify failed: {}: {}", e.name, e.message));
                // a timed-out reply may still arrive: start afresh
                self.conn = None;
                false
            }
        }
    }
}

/// The launch's notifier: the read end of the proxy's log pipe, the
/// parser, the limiter and the sink.
pub struct LogWatch<S: Sink = Desktop> {
    fd: OwnedFd,
    buf: Vec<u8>,
    /// Dropping the rest of a line longer than `MAX_LINE`.
    skipping: bool,
    parser: LogParser,
    limiter: Limiter,
    sink: S,
    failures: u32,
    app_id: String,
    access: super::proxy::PortalAccess,
}

impl<S: Sink> LogWatch<S> {
    pub fn new(fd: OwnedFd, app_id: &str, access: super::proxy::PortalAccess, sink: S) -> Self {
        LogWatch {
            fd,
            buf: Vec::new(),
            skipping: false,
            parser: LogParser::default(),
            limiter: Limiter::default(),
            sink,
            failures: 0,
            app_id: app_id.to_string(),
            access,
        }
    }

    pub fn raw_fd(&self) -> i32 {
        self.fd.as_raw_fd()
    }

    /// Read what the proxy wrote (the fd is non-blocking) and act on each
    /// complete line, at most `READS_PER_WAKE` reads. False once the proxy
    /// closed its end.
    pub fn on_readable(&mut self) -> bool {
        self.read_some(READS_PER_WAKE)
    }

    /// `on_readable` with at most `max_reads` reads (EINTR aside).
    pub fn read_some(&mut self, max_reads: usize) -> bool {
        let mut chunk = [0u8; READ_CHUNK];
        let mut reads = 0;
        loop {
            if reads >= max_reads {
                return true;
            }
            // SAFETY: valid buffer, our fd.
            let n = unsafe {
                libc::read(
                    self.fd.as_raw_fd(),
                    chunk.as_mut_ptr() as *mut libc::c_void,
                    chunk.len(),
                )
            };
            if n == 0 {
                return false;
            }
            if n < 0 {
                return match util::errno() {
                    libc::EINTR => continue,
                    libc::EAGAIN => true,
                    _ => false,
                };
            }
            reads += 1;
            self.feed(&chunk[..n as usize]);
        }
    }

    /// Split `data` into lines (a partial line waits for the rest).
    pub fn feed(&mut self, data: &[u8]) {
        for part in data.split_inclusive(|b| *b == b'\n') {
            let complete = part.last() == Some(&b'\n');
            let part = if complete { &part[..part.len() - 1] } else { part };
            if !self.skipping {
                let room = MAX_LINE.saturating_sub(self.buf.len());
                if part.len() > room {
                    self.buf.extend_from_slice(&part[..room]);
                    self.skipping = true;
                } else {
                    self.buf.extend_from_slice(part);
                }
            }
            if complete {
                // a cut line is not parsed: it only ends the message
                // before it
                let line = if self.skipping {
                    String::new()
                } else {
                    String::from_utf8_lossy(&self.buf).into_owned()
                };
                self.buf.clear();
                self.skipping = false;
                self.line(&line);
            }
        }
    }

    fn line(&mut self, line: &str) {
        let Some(b) = self.parser.line(line) else { return };
        if self.failures >= MAX_SEND_FAILURES || !self.limiter.allow(&b, Instant::now()) {
            return;
        }
        let why = no_line(&b, self.access);
        crate::debug(&format!(
            "notifyBlocked: refused: {} {} ({})",
            b.kind.verb(),
            b.name,
            match why {
                None => nix_line(&self.app_id, &b),
                Some(w) => format!("no line: {:?}", w),
            }
        ));
        let (summary, body) = message(&self.app_id, &b, why);
        if !self.sink.send(&summary, &body) {
            self.failures += 1;
        }
    }

    #[cfg(test)]
    pub fn sink(&self) -> &S {
        &self.sink
    }
}

/// The pipe for the proxy's stdout: (read end, non-blocking, close-on-exec;
/// write end, non-blocking, close-on-exec until the proxy's child makes it
/// its stdout). Non-blocking on both sides: the proxy drops log lines
/// rather than wait for a launcher that does not read, so a stopped or
/// killed launcher never stalls the app's bus.
pub fn log_pipe() -> Result<(OwnedFd, OwnedFd)> {
    let mut p = [0 as libc::c_int; 2];
    // SAFETY: p is a valid 2-element array.
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } < 0 {
        return Err(Error::setup(format!("pipe: {}", std::io::Error::last_os_error())));
    }
    use std::os::fd::FromRawFd;
    // SAFETY: fresh fds from pipe2.
    Ok(unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) })
}

#[cfg(test)]
#[path = "notify_tests.rs"]
mod tests;
