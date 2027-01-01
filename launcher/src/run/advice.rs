// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] What the launcher says when an app fails right after it started
//! (docs/troubleshooting.md, "When an app fails at start").
//!
//! The supervisor (supervise.rs) knows how the sandbox ended and how long
//! it ran. When an app ends within `WINDOW` with a non-zero status or of a
//! crash signal, the launcher
//!
//! * names the likely cause and the setting to try, in one line, when the
//!   end matches a generic signal (`classify`): death by SIGSYS (seccomp:
//!   32-bit system calls without the multiarch filter), the shell's
//!   "command not found" and "cannot execute" statuses, a prebuilt program
//!   whose loader or `#!` interpreter the sandbox does not have, or no X11
//!   display in a sandbox whose X11 policy turned the X11 grant into
//!   fallback-x11. Nothing
//!   here knows any app: only the exit status, the profile's own grants
//!   and the command's file header are read;
//! * writes the launcher's messages of that start, debug lines included,
//!   to `$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log` (0600, at most
//!   about `RECORD_CAP`), so that a bug report can carry them without a
//!   second run. The sandbox never sees `$XDG_RUNTIME_DIR/.flatnix`
//!   (`refused_xdg_run` in profile.rs), so the app cannot rewrite the file.
//!
//! The app's own output is not captured: it stays on the terminal or in
//! the journal, where it went before.

use std::os::fd::AsRawFd;
use std::time::Duration;

use crate::util;

/// How long after the start an end still counts as a failed start.
pub const WINDOW: Duration = Duration::from_secs(10);

/// Below `$XDG_RUNTIME_DIR` (real path), each 0700.
pub const LOG_DIR: [&str; 2] = [".flatnix", "last-failure"];

/// How the sandbox ended, as the launcher reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// bwrap's exit status. bwrap reports an app that died of signal N as
    /// 128+N.
    Exited(i32),
    /// The sandbox itself died of a signal.
    Signaled(i32),
}

impl End {
    /// The signal the app died of: a direct death, or a 128+N status.
    pub fn signal(self) -> Option<i32> {
        match self {
            End::Signaled(s) => Some(s),
            End::Exited(c) if (129..=128 + 64).contains(&c) => Some(c - 128),
            End::Exited(_) => None,
        }
    }

    fn describe(self) -> String {
        match (self, self.signal()) {
            (End::Exited(c), Some(s)) => format!("exited with status {} ({})", c, signal_name(s)),
            (End::Exited(c), None) => format!("exited with status {}", c),
            (End::Signaled(_), Some(s)) => format!("was killed by {}", signal_name(s)),
            (End::Signaled(s), None) => format!("was killed by signal {}", s),
        }
    }
}

/// Signals that mean the program crashed, as opposed to being asked to
/// stop (SIGTERM, SIGINT, SIGHUP, SIGKILL, SIGPIPE).
const CRASH_SIGNALS: &[libc::c_int] = &[
    libc::SIGSYS,
    libc::SIGSEGV,
    libc::SIGBUS,
    libc::SIGILL,
    libc::SIGFPE,
    libc::SIGABRT,
    libc::SIGTRAP,
];

fn signal_name(s: i32) -> String {
    let n = match s {
        libc::SIGSYS => "SIGSYS, Bad system call",
        libc::SIGSEGV => "SIGSEGV, Segmentation fault",
        libc::SIGBUS => "SIGBUS, Bus error",
        libc::SIGILL => "SIGILL, Illegal instruction",
        libc::SIGFPE => "SIGFPE, Floating point exception",
        libc::SIGABRT => "SIGABRT, Aborted",
        libc::SIGTRAP => "SIGTRAP, Trace/breakpoint trap",
        _ => return format!("signal {}", s),
    };
    n.to_string()
}

/// What the launcher knows about the launch, collected while it prepared
/// the sandbox.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub app_id: String,
    /// The real path of `$XDG_RUNTIME_DIR`.
    pub real_rt: String,
    /// A cli profile: only crash signals count; a tool's non-zero status
    /// is its own business.
    pub cli: bool,
    /// [+] The command is not the app's main program (`command.default`):
    /// `flatpak run --command=<cmd>`, a command line after `--` that names
    /// another program, a relaunch. Like a cli tool's, its non-zero status
    /// is its own business (it printed its own error), and nothing about
    /// the app's window or display applies to it: only crash signals count.
    pub chosen_command: bool,
    /// FHS mode: the package's FHS root is `/`.
    pub fhs: bool,
    /// The multiarch seccomp filter (32-bit system calls) is on.
    pub multiarch: bool,
    /// The sandbox has an X11 display (`DISPLAY` set).
    pub x11: bool,
    /// The sandbox has a Wayland socket.
    pub wayland: bool,
    /// The profile's X11 policy (`flatpak`, `wayland-preferred`, `deny`).
    pub x11_policy: String,
    /// The app holds an unconditional `fallback-x11` grant after the X11
    /// policy: it asked for X11 and gets it only without Wayland.
    pub fallback_x11: bool,
    /// The app's own permissions have `fallback-x11`: the X11 policy took
    /// nothing away, so its `flatpak` setting alone changes nothing.
    pub own_fallback_x11: bool,
    /// The launch environment names a display (`WAYLAND_DISPLAY`,
    /// `WAYLAND_SOCKET` or `DISPLAY`).
    pub host_display: bool,
    /// The program the sandbox runs (host path, in the store).
    pub command: String,
    /// [+] This launch created the app's `~/.var/app/<appId>` (notice.rs).
    pub first_start: bool,
    /// The app's writable grants that share nothing (userdirs.rs).
    pub lost: Vec<super::userdirs::Lost>,
    /// [+] The compositor offers a Wayland security context, but setting
    /// it up failed under `auto` (the reason): the app got no Wayland
    /// socket (docs/security-tradeoffs.md 2.3).
    pub wayland_context_failure: Option<String>,
}

impl Facts {
    /// Where the user sets a permission of this app.
    fn permissions_option(&self) -> String {
        match self.app_id.strip_prefix("org.flatnix.cli.").filter(|_| self.cli) {
            Some(n) => format!("cli.{}.permissions", n),
            None => "apps.<name>.permissions".to_string(),
        }
    }

    pub fn log_path(&self) -> String {
        format!("{}/{}/{}/{}.log", self.real_rt, LOG_DIR[0], LOG_DIR[1], self.app_id)
    }

    /// The status belongs to the program (a cli tool, a chosen command):
    /// only crash signals are failed starts, and no display hint applies.
    fn own_status(&self) -> bool {
        self.cli || self.chosen_command
    }
}

/// [+] Whether the command line's program `given` is the app's main
/// program, `command.default`'s first word `default0`. The same name, or
/// both resolve (`resolve`: `command.path` lookup of a bare name, the
/// normalized path of an absolute one, then its real path) to the same
/// file. Anything not shown to be the main program counts as chosen.
pub fn names_main_program(given: &str, default0: Option<&str>, resolve: impl Fn(&str) -> Option<String>) -> bool {
    let Some(d) = default0 else {
        return false;
    };
    given == d || resolve(given).is_some_and(|g| resolve(d).is_some_and(|d| g == d))
}

/// Whether `end`, `elapsed` after the start, is a failed start.
/// `own_status`: the program's non-zero status is its own business (a cli
/// tool, a chosen command), so only crash signals count.
pub fn is_failure(end: End, elapsed: Duration, own_status: bool) -> bool {
    if elapsed > WINDOW {
        return false;
    }
    match end.signal() {
        Some(s) => CRASH_SIGNALS.contains(&s),
        None => !own_status && end != End::Exited(0),
    }
}

/// What the command's file header says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Program {
    /// A 32-bit ELF program (i386, or x32).
    Bits32,
    /// A dynamically linked ELF program whose loader is outside the store.
    ForeignLoader(String),
    /// A script whose `#!` interpreter is outside the store (and not
    /// `/bin/sh` or `/usr/bin/env`, which every sandbox has).
    ForeignInterpreter(String),
    Other,
}

/// Classify the first bytes of a program file.
pub fn parse_program(head: &[u8]) -> Program {
    if let Some(rest) = head.strip_prefix(b"#!") {
        let line = rest.split(|b| *b == b'\n').next().unwrap_or_default();
        let line = String::from_utf8_lossy(line);
        let interp = line.split_whitespace().next().unwrap_or_default();
        if !interp.is_empty() && util::store_root(interp).is_none() && !["/bin/sh", "/usr/bin/env"].contains(&interp) {
            return Program::ForeignInterpreter(interp.to_string());
        }
        return Program::Other;
    }
    let Some(e) = elf(head) else {
        return Program::Other;
    };
    match e.interp {
        Some(i) if util::store_root(&i).is_none() => Program::ForeignLoader(i),
        _ if !e.bits64 => Program::Bits32,
        _ => Program::Other,
    }
}

struct Elf {
    bits64: bool,
    interp: Option<String>,
}

/// The class and `PT_INTERP` of a little-endian ELF file, from its first
/// bytes (the program headers follow the ELF header in practice).
fn elf(b: &[u8]) -> Option<Elf> {
    if b.len() < 52 || &b[..4] != b"\x7fELF" || b[5] != 1 {
        return None;
    }
    let u16_at = |o: usize| Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?) as usize);
    let u32_at = |o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize);
    let u64_at = |o: usize| Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?) as usize);
    let bits64 = match b[4] {
        1 => false,
        2 => true,
        _ => return None,
    };
    let (phoff, phentsize, phnum) = if bits64 {
        (u64_at(0x20)?, u16_at(0x36)?, u16_at(0x38)?)
    } else {
        (u32_at(0x1c)?, u16_at(0x2a)?, u16_at(0x2c)?)
    };
    let mut interp = None;
    for i in 0..phnum.min(64) {
        let ph = phoff.checked_add(i.checked_mul(phentsize)?)?;
        if u32_at(ph)? != 3 {
            continue; // PT_INTERP
        }
        let (off, size) = if bits64 {
            (u64_at(ph + 8)?, u64_at(ph + 0x20)?)
        } else {
            (u32_at(ph + 4)?, u32_at(ph + 0x10)?)
        };
        let raw = b.get(off..off.checked_add(size)?)?;
        let raw = raw.split(|c| *c == 0).next().unwrap_or_default();
        interp = Some(String::from_utf8_lossy(raw).into_owned());
        break;
    }
    Some(Elf { bits64, interp })
}

/// `parse_program` of the file at `path` (Other if it cannot be read).
pub fn inspect_program(path: &str) -> Program {
    use std::io::Read;
    let mut head = Vec::with_capacity(16 * 1024);
    match std::fs::File::open(path) {
        Ok(f) => {
            let _ = f.take(16 * 1024).read_to_end(&mut head);
            parse_program(&head)
        }
        Err(_) => Program::Other,
    }
}

/// The likely cause and the setting to try.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advice {
    pub cause: String,
    pub try_: String,
}

/// The advice for a failed start, from generic signals only. `program` is
/// what `inspect_program` says about `f.command`.
pub fn classify(end: End, f: &Facts, program: &Program) -> Option<Advice> {
    let perms = f.permissions_option();
    let a = |cause: String, try_: String| Some(Advice { cause, try_ });
    if end.signal() == Some(libc::SIGSYS) {
        if f.multiarch {
            return a(
                "seccomp allows 32-bit system calls here, so the system call was refused by another \
                 filter: an x32 program, or a seccomp sandbox of the app's own"
                    .into(),
                "run it with FLATNIX_DEBUG=1 and see docs/troubleshooting.md".into(),
            );
        }
        let cause = if *program == Program::Bits32 && !f.fhs {
            format!(
                "seccomp killed {}, a 32-bit program: 32-bit system calls need the multiarch filter",
                f.command
            )
        } else {
            "seccomp killed it, most likely in a 32-bit program it runs: 32-bit system calls need the \
             multiarch filter"
                .into()
        };
        return a(
            cause,
            format!("{} = [ \"--allow=multiarch\" ] if that program must run", perms),
        );
    }
    // a crash says nothing about the program's file, but toolkits also
    // crash when they find no display
    let crashed = end.signal().is_some();
    if !f.fhs && !crashed {
        match program {
            Program::ForeignLoader(l) => {
                return a(
                    format!(
                        "{} is a prebuilt program whose loader {} is not in the sandbox, which has \
                         only Nix store paths",
                        f.command, l
                    ),
                    "package it with autoPatchelfHook, or run it from a buildFHSEnv package (FHS mode)".into(),
                )
            }
            Program::ForeignInterpreter(i) => {
                return a(
                    format!(
                        "{} is a script whose interpreter {} is not in the sandbox, which has only Nix \
                         store paths, /bin/sh and /usr/bin/env",
                        f.command, i
                    ),
                    "point its #! line at a store path (patchShebangs), or use FHS mode".into(),
                )
            }
            _ => {}
        }
    }
    match end {
        End::Exited(127) => {
            return a(
                "a program it runs was not found in the sandbox (status 127: \"command not found\" \
                 or a missing loader)"
                    .into(),
                if f.fhs {
                    "add the package that provides it to the FHS root (targetPkgs)".into()
                } else {
                    "add the program's package to the app's dependencies. Prebuilt programs that \
                     expect /usr or /lib paths need FHS mode"
                        .into()
                },
            )
        }
        End::Exited(126) => {
            return a(
                "a program it runs could not be executed in the sandbox (status 126)".into(),
                "check that it is executable and built for this machine. Prebuilt programs need FHS mode".into(),
            )
        }
        _ => {}
    }
    // a cli tool or a chosen command has no window to open: the display
    // hints are about the app's main program only
    if f.own_status() {
        return None;
    }
    if !f.x11 && !f.wayland {
        if let Some(e) = &f.wayland_context_failure {
            return a(
                format!(
                    "if it is a graphical app, it had no display: the compositor's Wayland security \
                     context failed ({}), so it got no Wayland socket{}",
                    e,
                    if f.fallback_x11 {
                        ", and its fallback-x11 grant gave it no X11 because the session has Wayland"
                    } else {
                        ""
                    }
                ),
                "check that the compositor works and that $XDG_RUNTIME_DIR is writable and not full, or set \
                 wayland.securityContext = \"off\" to use the raw socket (docs/security-tradeoffs.md 2.3)"
                    .into(),
            );
        }
        if !f.host_display {
            return a(
                "the sandbox had no display: no Wayland socket and no X11 display".into(),
                "start the app from a graphical session (WAYLAND_DISPLAY or DISPLAY set)".into(),
            );
        }
        return a(
            format!(
                "if it is a graphical app, it had no display: its grants (wayland, x11, fallback-x11) \
                 gave it none in this session (X11 policy: {})",
                f.x11_policy
            ),
            "check its socket grants (docs/apps.md, \"Apps that need X11\")".into(),
        );
    }
    // a Wayland-only app lost nothing, and `deny` is the user's choice (it
    // removes fallback-x11 too)
    if !f.x11 && f.fallback_x11 && f.own_fallback_x11 {
        return a(
            "if it printed \"cannot open display\" or \"Missing X server\", it needs X11, which its \
             fallback-x11 grant gives it only in a session without Wayland"
                .into(),
            "apps.<name>.x11 = \"flatpak\" and apps.<name>.permissions = [ \"--socket=x11\" \
             \"--nosocket=fallback-x11\" ] (docs/apps.md, \"Apps that need X11\")"
                .into(),
        );
    }
    if !f.x11 && f.fallback_x11 && f.x11_policy != "flatpak" {
        return a(
            format!(
                "if it printed \"cannot open display\" or \"Missing X server\", it needs X11, which the \
                 X11 policy ({}) does not give it",
                f.x11_policy
            ),
            "apps.<name>.x11 = \"flatpak\" (docs/apps.md, \"Apps that need X11\")".into(),
        );
    }
    None
}

/// [+] The advice when nothing else matched and SELinux may have refused
/// bwrap a step of the sandbox: SELinux enforcing (`enforce`, the text of
/// `/sys/fs/selinux/enforce`), the launcher in a confined domain (its
/// `context`, as `/proc/self/attr/current` holds it; unknown counts as
/// confined) and status 1, the status bwrap exits with when a step fails.
/// The app may exit with 1 itself, so it is a hint, as every advice.
pub fn selinux_advice(end: End, enforce: Option<&str>, context: Option<&str>) -> Option<Advice> {
    use crate::doctor::{is_confined_type, selinux_mode, selinux_type, SelinuxMode};
    if end != End::Exited(1) || selinux_mode(enforce) != Some(SelinuxMode::Enforcing) {
        return None;
    }
    let ty = context.and_then(selinux_type);
    if ty.is_some_and(|t| !is_confined_type(t)) {
        return None;
    }
    Some(Advice {
        cause: format!(
            "SELinux is enforcing{}: if bwrap printed \"Permission denied\" or \"Operation not permitted\", \
             the policy refused it a step of the sandbox",
            ty.map(|t| format!(" and the launcher runs in {}", t))
                .unwrap_or_default()
        ),
        try_: format!(
            "`sudo ausearch -m avc -c bwrap` or `sudo selinux-why` lists the denials ({})",
            crate::doctor::SELINUX_DOCS
        ),
    })
}

/// Write the log of a failed start (atomically, mode 0600). Returns its
/// path.
pub fn write_log(f: &Facts, contents: &[u8]) -> util::Result<String> {
    let d = crate::spawn::record::open_private_dir(&f.real_rt, &LOG_DIR, true)?;
    let name = format!("{}.log", f.app_id);
    // SAFETY: getpid has no preconditions.
    let tmp = format!(".{}.{}.tmp", f.app_id, unsafe { libc::getpid() });
    let err = |e: std::io::Error| util::Error::setup(format!("{}: {}", f.log_path(), e));
    let fd = util::openat_fd(
        d.as_raw_fd(),
        &tmp,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0o600,
    )
    .map_err(err)?;
    let written = util::write_all(fd.as_raw_fd(), contents);
    drop(fd);
    let (ct, cn) = (util::cstr(&tmp)?, util::cstr(&name)?);
    // SAFETY: valid dirfd and C strings.
    if written.is_err() || unsafe { libc::renameat(d.as_raw_fd(), ct.as_ptr(), d.as_raw_fd(), cn.as_ptr()) } != 0 {
        let e = written.err().unwrap_or_else(std::io::Error::last_os_error);
        // SAFETY: valid dirfd and C string.
        unsafe { libc::unlinkat(d.as_raw_fd(), ct.as_ptr(), 0) };
        return Err(err(e));
    }
    Ok(f.log_path())
}

/// The log's text: what ended how, the advice, then the launcher's
/// messages of this start.
pub fn log_text(f: &Facts, end: End, elapsed: Duration, advice: Option<&Advice>, messages: &str) -> String {
    let mut s = format!(
        "flatnix-run {}: failed start of {}\nend: the app {} {:.1} s after the start\ncommand: {}\n",
        crate::VERSION,
        f.app_id,
        end.describe(),
        elapsed.as_secs_f64(),
        f.command
    );
    if let Some(a) = advice {
        s.push_str(&format!("likely cause: {}\ntry: {}\n", a.cause, a.try_));
    }
    s.push_str("--- launcher messages (the app's own output is not included) ---\n");
    s.push_str(messages);
    s
}

/// After the sandbox ended: on a failed start, print the advice and keep
/// the log. `forwarded`: the launcher passed a stop signal to the sandbox
/// (^C, SIGTERM), so the end was asked for.
pub fn after_exit(f: &Facts, end: End, elapsed: Duration, forwarded: bool) {
    if forwarded || !is_failure(end, elapsed, f.own_status()) {
        if f.chosen_command && end != End::Exited(0) && !forwarded {
            // the status passes through unchanged; the command printed
            // its own error, so nothing goes to the terminal
            crate::debug(&format!("chosen command {} ended: {:?}, no advice", f.command, end));
        }
        return;
    }
    let program = inspect_program(&f.command);
    let advice = classify(end, f, &program).or_else(|| {
        let read = |p: &str| std::fs::read_to_string(p).ok();
        selinux_advice(
            end,
            read("/sys/fs/selinux/enforce").as_deref(),
            crate::doctor::own_selinux_context(&read).as_deref(),
        )
    });
    crate::debug(&format!(
        "failed start: {:?} after {:?}, program {:?}, advice {:?}",
        end, elapsed, program, advice
    ));
    let messages = crate::recorded_messages().unwrap_or_default();
    let log = write_log(f, log_text(f, end, elapsed, advice.as_ref(), &messages).as_bytes());
    let head = format!(
        "the app {} {:.1} s after the start",
        end.describe(),
        elapsed.as_secs_f64()
    );
    let line = match &advice {
        Some(a) => format!("{}. Likely cause: {}. Try: {}.", head, a.cause, a.try_),
        None => format!("{}.", head),
    };
    crate::error(&line);
    // [+] without a terminal on stderr (started from a menu) the line goes
    // to the journal under the launcher's name as well:
    // `journalctl -t flatnix-run` finds it whatever caught the app's stderr
    let tty = {
        use std::io::IsTerminal;
        std::io::stderr().is_terminal()
    };
    if !tty {
        crate::journal(&format!("flatnix-run[{}]: {}", f.app_id, line));
    }
    match &log {
        Ok(p) => crate::error(&format!("launcher log of this start: {}", p)),
        Err(e) => crate::warn(&format!("launcher log not written: {}", e)),
    }
    // [+] started from a menu, the lines above reach only the journal: a
    // desktop notification names `flatnix doctor` (notice.rs). Not for a
    // cli tool, whose caller sees its status.
    if !f.cli {
        super::notice::notify_failed_start(&f.real_rt, &f.app_id, log.as_deref().ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn facts() -> Facts {
        Facts {
            app_id: "org.example.App".into(),
            real_rt: "/run/user/1000".into(),
            wayland: true,
            host_display: true,
            x11_policy: "wayland-preferred".into(),
            command: "/nix/store/00000000000000000000000000000000-app/bin/app".into(),
            ..Facts::default()
        }
    }

    fn sigsys() -> End {
        End::Exited(128 + libc::SIGSYS)
    }

    /// A minimal little-endian ELF header with one PT_INTERP.
    fn elf_bytes(bits64: bool, interp: Option<&str>) -> Vec<u8> {
        let mut b = vec![0u8; 512];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = if bits64 { 2 } else { 1 };
        b[5] = 1;
        let (phoff, phentsize) = if bits64 { (64usize, 56usize) } else { (52, 32) };
        if bits64 {
            b[0x20..0x28].copy_from_slice(&(phoff as u64).to_le_bytes());
            b[0x36..0x38].copy_from_slice(&(phentsize as u16).to_le_bytes());
            b[0x38..0x3a].copy_from_slice(&1u16.to_le_bytes());
        } else {
            b[0x1c..0x20].copy_from_slice(&(phoff as u32).to_le_bytes());
            b[0x2a..0x2c].copy_from_slice(&(phentsize as u16).to_le_bytes());
            b[0x2c..0x2e].copy_from_slice(&1u16.to_le_bytes());
        }
        if let Some(i) = interp {
            let off = 300usize;
            b[off..off + i.len()].copy_from_slice(i.as_bytes());
            let ty = 3u32.to_le_bytes();
            b[phoff..phoff + 4].copy_from_slice(&ty);
            if bits64 {
                b[phoff + 8..phoff + 16].copy_from_slice(&(off as u64).to_le_bytes());
                b[phoff + 0x20..phoff + 0x28].copy_from_slice(&((i.len() + 1) as u64).to_le_bytes());
            } else {
                b[phoff + 4..phoff + 8].copy_from_slice(&(off as u32).to_le_bytes());
                b[phoff + 0x10..phoff + 0x14].copy_from_slice(&((i.len() + 1) as u32).to_le_bytes());
            }
        }
        b
    }

    const STORE_LD: &str = "/nix/store/00000000000000000000000000000000-glibc/lib/ld-linux-x86-64.so.2";

    #[test]
    fn signal_of_an_end() {
        assert_eq!(sigsys().signal(), Some(libc::SIGSYS));
        assert_eq!(End::Signaled(libc::SIGSEGV).signal(), Some(libc::SIGSEGV));
        assert_eq!(End::Exited(1).signal(), None);
        assert_eq!(End::Exited(128).signal(), None);
        assert_eq!(End::Exited(255).signal(), None);
    }

    /// [+] `flatpak run --command=false <appId>` and `--command=sh -c
    /// 'exit 3'`: a chosen command that ends non-zero at once printed its
    /// own error. It is no failed start, and never gets the X11 or display
    /// advice of the app's main program; a crash still counts.
    #[test]
    fn a_chosen_command_keeps_its_own_status() {
        let x = Facts {
            fallback_x11: true,
            chosen_command: true,
            ..facts()
        };
        for code in [1, 3, 2, 126, 127] {
            assert!(!is_failure(End::Exited(code), S, x.own_status()), "{}", code);
        }
        assert_eq!(classify(End::Exited(1), &x, &Program::Other), None);
        let none = Facts {
            wayland: false,
            host_display: false,
            chosen_command: true,
            ..facts()
        };
        assert!(!is_failure(End::Exited(1), S, none.own_status()));
        assert_eq!(classify(End::Exited(1), &none, &Program::Other), None);
        // the main program with the same facts still gets the X11 hint
        let main = Facts {
            chosen_command: false,
            ..x.clone()
        };
        assert!(is_failure(End::Exited(1), S, main.own_status()));
        assert!(classify(End::Exited(1), &main, &Program::Other).is_some_and(|a| a.try_.contains("x11")));
        // a crash of the chosen command is still a failed start, and
        // SIGSYS still names the multiarch filter
        assert!(is_failure(sigsys(), S, x.own_status()));
        assert!(is_failure(End::Signaled(libc::SIGSEGV), S, x.own_status()));
        assert!(classify(sigsys(), &x, &Program::Other).is_some_and(|a| a.try_.contains("multiarch")));
    }

    #[test]
    fn main_program_of_a_command_line() {
        let app = "/nix/store/00000000000000000000000000000000-app/bin/app";
        let resolve = |c: &str| -> Option<String> {
            match c {
                "app" | "/nix/store/00000000000000000000000000000000-app/bin/app" => Some(app.into()),
                "false" => Some("/nix/store/11111111111111111111111111111111-coreutils/bin/false".into()),
                _ => None,
            }
        };
        assert!(names_main_program(app, Some(app), resolve));
        assert!(names_main_program("app", Some(app), resolve));
        assert!(names_main_program(app, Some("app"), resolve));
        assert!(!names_main_program("false", Some(app), resolve));
        assert!(!names_main_program("sh", Some(app), resolve));
        // nothing resolves: not shown to be the main program
        assert!(!names_main_program("x", Some("y"), |_| None));
        assert!(!names_main_program("app", None, resolve));
    }

    #[test]
    fn which_ends_are_failed_starts() {
        assert!(is_failure(End::Exited(1), S, false));
        assert!(is_failure(sigsys(), S, false));
        assert!(is_failure(End::Signaled(libc::SIGSEGV), S, false));
        assert!(!is_failure(End::Exited(0), S, false));
        // asked to stop, not a crash
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGKILL, libc::SIGPIPE] {
            assert!(!is_failure(End::Exited(128 + s), S, false), "{}", s);
            assert!(!is_failure(End::Signaled(s), S, false), "{}", s);
        }
        // too late to be a failed start
        assert!(!is_failure(sigsys(), WINDOW + S, false));
        // a cli tool's status is its own; its crash is not
        assert!(!is_failure(End::Exited(1), S, true));
        assert!(!is_failure(End::Exited(127), S, true));
        assert!(is_failure(sigsys(), S, true));
    }

    #[test]
    fn programs_are_classified_from_their_header() {
        assert_eq!(parse_program(&elf_bytes(true, Some(STORE_LD))), Program::Other);
        assert_eq!(parse_program(&elf_bytes(true, None)), Program::Other);
        assert_eq!(
            parse_program(&elf_bytes(
                false,
                Some("/nix/store/00000000000000000000000000000000-glibc/lib/ld-linux.so.2")
            )),
            Program::Bits32
        );
        assert_eq!(parse_program(&elf_bytes(false, None)), Program::Bits32);
        assert_eq!(
            parse_program(&elf_bytes(true, Some("/lib64/ld-linux-x86-64.so.2"))),
            Program::ForeignLoader("/lib64/ld-linux-x86-64.so.2".into())
        );
        assert_eq!(
            parse_program(&elf_bytes(false, Some("/lib/ld-linux.so.2"))),
            Program::ForeignLoader("/lib/ld-linux.so.2".into())
        );
        assert_eq!(
            parse_program(b"#!/usr/bin/python3 -u\nprint()\n"),
            Program::ForeignInterpreter("/usr/bin/python3".into())
        );
        assert_eq!(
            parse_program(b"#! /bin/bash\n"),
            Program::ForeignInterpreter("/bin/bash".into())
        );
        assert_eq!(parse_program(b"#!/bin/sh\n"), Program::Other);
        assert_eq!(parse_program(b"#!/usr/bin/env python3\n"), Program::Other);
        let store_sh = format!("#!{}\n", "/nix/store/00000000000000000000000000000000-bash/bin/bash");
        assert_eq!(parse_program(store_sh.as_bytes()), Program::Other);
        // truncated or foreign headers are not guessed at
        assert_eq!(parse_program(b"\x7fELF"), Program::Other);
        assert_eq!(parse_program(&elf_bytes(true, Some(STORE_LD))[..60]), Program::Other);
        assert_eq!(parse_program(b""), Program::Other);
    }

    #[test]
    fn sigsys_without_multiarch_names_multiarch() {
        let a = classify(sigsys(), &facts(), &Program::Other).unwrap();
        assert!(a.cause.contains("seccomp") && a.cause.contains("32-bit"), "{:?}", a);
        assert!(
            a.try_.contains("apps.<name>.permissions = [ \"--allow=multiarch\" ]"),
            "{:?}",
            a
        );
        // the command itself is 32-bit: named
        let a = classify(End::Signaled(libc::SIGSYS), &facts(), &Program::Bits32).unwrap();
        assert!(a.cause.contains("-app/bin/app, a 32-bit program"), "{:?}", a);
        // a cli profile names its own option
        let f = Facts {
            cli: true,
            app_id: "org.flatnix.cli.tool".into(),
            ..facts()
        };
        let a = classify(sigsys(), &f, &Program::Other).unwrap();
        assert!(a.try_.starts_with("cli.tool.permissions = "), "{:?}", a);
    }

    #[test]
    fn sigsys_with_multiarch_does_not_suggest_it() {
        let f = Facts {
            multiarch: true,
            ..facts()
        };
        let a = classify(sigsys(), &f, &Program::Bits32).unwrap();
        assert!(!a.try_.contains("multiarch"), "{:?}", a);
        assert!(a.try_.contains("FLATNIX_DEBUG=1"), "{:?}", a);
    }

    #[test]
    fn other_crash_signals_get_no_guess() {
        for s in [libc::SIGSEGV, libc::SIGABRT, libc::SIGILL] {
            assert_eq!(classify(End::Exited(128 + s), &facts(), &Program::Other), None);
        }
    }

    #[test]
    fn missing_programs_point_at_packaging_or_fhs() {
        let a = classify(End::Exited(127), &facts(), &Program::Other).unwrap();
        assert!(a.cause.contains("not found"), "{:?}", a);
        assert!(a.try_.contains("FHS mode"), "{:?}", a);
        let f = Facts { fhs: true, ..facts() };
        let a = classify(End::Exited(127), &f, &Program::Other).unwrap();
        assert!(a.try_.contains("targetPkgs"), "{:?}", a);
        let a = classify(End::Exited(126), &facts(), &Program::Other).unwrap();
        assert!(a.cause.contains("126"), "{:?}", a);
        // bwrap's own execvp failure is status 1: the header tells
        let l = Program::ForeignLoader("/lib64/ld-linux-x86-64.so.2".into());
        let a = classify(End::Exited(1), &facts(), &l).unwrap();
        assert!(
            a.cause.contains("/lib64/ld-linux-x86-64.so.2") && a.try_.contains("autoPatchelfHook"),
            "{:?}",
            a
        );
        let i = Program::ForeignInterpreter("/usr/bin/python3".into());
        let a = classify(End::Exited(1), &facts(), &i).unwrap();
        assert!(a.try_.contains("patchShebangs"), "{:?}", a);
        // in FHS mode the root has its own loader and interpreters
        assert!(classify(End::Exited(1), &f, &l).is_none_or(|a| !a.try_.contains("autoPatchelfHook")));
    }

    #[test]
    fn display_hints() {
        // X11 policy turned the app's X11 grant into fallback-x11: the
        // per-app x11 option
        let x = Facts {
            fallback_x11: true,
            ..facts()
        };
        let a = classify(End::Exited(1), &x, &Program::Other).unwrap();
        assert!(a.cause.contains("cannot open display"), "{:?}", a);
        assert!(a.try_.contains("x11 = \"flatpak\""), "{:?}", a);
        // the app has X11, or the policy is Flatpak's: nothing to say
        let f = Facts { x11: true, ..x.clone() };
        assert_eq!(classify(End::Exited(1), &f, &Program::Other), None);
        let f = Facts {
            x11_policy: "flatpak".into(),
            ..x.clone()
        };
        assert_eq!(classify(End::Exited(1), &f, &Program::Other), None);
        // no display at all, and none in the launch environment either
        let f = Facts {
            wayland: false,
            host_display: false,
            ..facts()
        };
        let a = classify(End::Exited(1), &f, &Program::Other).unwrap();
        assert!(a.cause.contains("no display"), "{:?}", a);
        assert!(a.try_.contains("graphical session"), "{:?}", a);
        // cli tools: no display hints
        let f = Facts {
            cli: true,
            wayland: false,
            ..facts()
        };
        assert_eq!(classify(End::Exited(1), &f, &Program::Other), None);
    }

    /// [+] Toolkits that abort without a display (Electron's X11 backend
    /// ends with SIGSEGV after "Missing X server") get the display hints a
    /// plain non-zero status gets, and only those: a crash says nothing
    /// about the program's file or a missing command.
    #[test]
    fn a_crash_without_a_display_gets_the_display_hint() {
        let x = Facts {
            fallback_x11: true,
            ..facts()
        };
        let foreign = Program::ForeignInterpreter("/usr/bin/python3".into());
        for end in [
            End::Signaled(libc::SIGSEGV),
            End::Exited(139),
            End::Exited(128 + libc::SIGTRAP),
        ] {
            let a = classify(end, &x, &foreign).unwrap();
            assert!(a.cause.contains("Missing X server"), "{:?}", a);
            assert!(a.try_.contains("x11 = \"flatpak\""), "{:?}", a);
            // the app has the display it was granted: a crash of its own
            assert_eq!(classify(end, &facts(), &foreign), None);
        }
        let f = Facts {
            wayland: false,
            host_display: false,
            ..facts()
        };
        let a = classify(End::Exited(134), &f, &Program::Other).unwrap();
        assert!(a.try_.contains("graphical session"), "{:?}", a);
        // the policy took nothing away: its setting alone would not help
        let own = Facts {
            own_fallback_x11: true,
            ..x
        };
        let a = classify(End::Exited(139), &own, &foreign).unwrap();
        assert!(a.try_.contains("--socket=x11"), "{:?}", a);
    }

    /// [+] A failed Wayland security context (auto) is the cause named,
    /// not the app's grants.
    #[test]
    fn failed_wayland_context_is_the_cause() {
        let f = Facts {
            wayland: false,
            fallback_x11: true,
            x11_policy: "flatpak".into(),
            wayland_context_failure: Some("wayland roundtrip: Protocol error".into()),
            ..facts()
        };
        let a = classify(End::Exited(1), &f, &Program::Other).unwrap();
        assert!(
            a.cause
                .contains("Wayland security context failed (wayland roundtrip: Protocol error)"),
            "{:?}",
            a
        );
        assert!(a.cause.contains("fallback-x11 grant gave it no X11"), "{:?}", a);
        assert!(!a.try_.contains("socket grants"), "{:?}", a);
        assert!(a.try_.contains("wayland.securityContext = \"off\""), "{:?}", a);
        let f = Facts {
            fallback_x11: false,
            ..f
        };
        let a = classify(End::Exited(1), &f, &Program::Other).unwrap();
        assert!(!a.cause.contains("fallback-x11"), "{:?}", a);
    }

    #[test]
    fn wayland_only_apps_get_no_x11_hint() {
        // granted only wayland: the policy removed nothing, so switching
        // it to flatpak would not help
        assert_eq!(classify(End::Exited(1), &facts(), &Program::Other), None);
        // x11 = "deny" removed both grants: the user chose that, no hint
        let f = Facts {
            x11_policy: "deny".into(),
            ..facts()
        };
        assert_eq!(classify(End::Exited(1), &f, &Program::Other), None);
    }

    #[test]
    fn no_display_in_the_sandbox_but_on_the_host_is_not_a_session_problem() {
        // the host has a display; the sandbox got none (no grant, or the
        // policy removed X11): do not send the user to a graphical session
        let f = Facts {
            wayland: false,
            x11_policy: "deny".into(),
            ..facts()
        };
        let a = classify(End::Exited(1), &f, &Program::Other).unwrap();
        assert!(!a.try_.contains("graphical session"), "{:?}", a);
        assert!(a.cause.contains("grants"), "{:?}", a);
    }

    #[test]
    fn a_forwarded_stop_writes_no_log() {
        let d = std::env::temp_dir().join(format!("flatnix-advice-fwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        let f = Facts {
            real_rt: d.to_str().unwrap().into(),
            ..facts()
        };
        after_exit(&f, End::Exited(1), S, true);
        let left = d.join(".flatnix").exists();
        let _ = std::fs::remove_dir_all(&d);
        assert!(!left);
    }

    #[test]
    fn selinux_hint_only_for_status_1_under_enforcing_confinement() {
        let staff = Some("staff_u:staff_r:staff_t:s0-s0:c0.c1023\0");
        let a = selinux_advice(End::Exited(1), Some("1\n"), staff).unwrap();
        assert!(
            a.cause
                .contains("SELinux is enforcing and the launcher runs in staff_t"),
            "{:?}",
            a
        );
        assert!(a.try_.contains("sudo ausearch -m avc -c bwrap"), "{:?}", a);
        assert!(a.try_.contains("selinux-why"), "{:?}", a);
        // an unreadable context still gets the hint, without a domain
        let a = selinux_advice(End::Exited(1), Some("1"), None).unwrap();
        assert!(a.cause.starts_with("SELinux is enforcing: "), "{:?}", a);
        // an AppArmor label in attr/current is no SELinux context
        assert!(selinux_advice(End::Exited(1), Some("1"), Some("unconfined\n")).is_some());
        // permissive, disabled (no selinuxfs), unconfined, another status
        assert_eq!(selinux_advice(End::Exited(1), Some("0\n"), staff), None);
        assert_eq!(selinux_advice(End::Exited(1), None, staff), None);
        let unconfined = Some("unconfined_u:unconfined_r:unconfined_t:s0-s0:c0.c1023");
        assert_eq!(selinux_advice(End::Exited(1), Some("1"), unconfined), None);
        assert_eq!(selinux_advice(End::Exited(2), Some("1"), staff), None);
        assert_eq!(selinux_advice(End::Exited(0), Some("1"), staff), None);
        assert_eq!(selinux_advice(sigsys(), Some("1"), staff), None);
    }

    #[test]
    fn log_is_private_and_replaced() {
        let d = std::env::temp_dir().join(format!("flatnix-advice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        let f = Facts {
            real_rt: d.to_str().unwrap().into(),
            ..facts()
        };
        let a = classify(sigsys(), &f, &Program::Other);
        let text = log_text(&f, sigsys(), S, a.as_ref(), "flatnix-run[org.example.App]: debug: x\n");
        let p = write_log(&f, text.as_bytes()).unwrap();
        assert_eq!(p, format!("{}/.flatnix/last-failure/org.example.App.log", d.display()));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        for dir in [".flatnix", ".flatnix/last-failure"] {
            let m = std::fs::metadata(d.join(dir)).unwrap().permissions().mode() & 0o777;
            assert_eq!(m, 0o700, "{}", dir);
        }
        let got = std::fs::read_to_string(&p).unwrap();
        assert!(
            got.contains("exited with status 159 (SIGSYS, Bad system call) 1.0 s after the start"),
            "{}",
            got
        );
        assert!(
            got.contains("try: apps.<name>.permissions = [ \"--allow=multiarch\" ]"),
            "{}",
            got
        );
        assert!(got.ends_with("debug: x\n"), "{}", got);
        // the next failed start replaces it; no temporary file is left
        write_log(&f, b"second").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "second");
        let names: Vec<_> = std::fs::read_dir(d.join(".flatnix/last-failure"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(names.len(), 1);
        // a symlinked directory is refused
        let d2 = d.join("rt2");
        std::fs::create_dir(&d2).unwrap();
        std::os::unix::fs::symlink(&d, d2.join(".flatnix")).unwrap();
        let f2 = Facts {
            real_rt: d2.to_str().unwrap().into(),
            ..facts()
        };
        assert!(write_log(&f2, b"x").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
