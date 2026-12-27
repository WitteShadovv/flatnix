// SPDX-License-Identifier: GPL-3.0-or-later
//
// Tests of run/notify.rs: the proxy-log parser, the message builder, the
// rate limit and the pipe reader.

use super::*;
use crate::run::proxy::PortalAccess;

fn blocks(log: &str) -> Vec<Block> {
    let mut p = LogParser::default();
    log.lines().filter_map(|l| p.line(l)).collect()
}

fn talk(n: &str) -> Block {
    Block {
        kind: Kind::Talk,
        name: n.into(),
    }
}

fn own(n: &str) -> Block {
    Block {
        kind: Kind::Own,
        name: n.into(),
    }
}

#[test]
fn refused_request_name_is_an_own_block() {
    // as xdg-dbus-proxy 0.1.x logs a RequestName for a name without a grant
    let log = "C5: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /org/freedesktop/DBus\n\
               Filtering message due to arg0 org.example.Item-2, policy: 0 (required 3)\n\
               *HIDDEN* (ping)\n";
    assert_eq!(blocks(log), vec![own("org.example.Item-2")]);
    // a name the app may see or talk to, but not own: DENIED
    let log = "C6: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /org/freedesktop/DBus\n\
               Filtering message due to arg0 org.example.Seen, policy: 2 (required 3)\n\
               *DENIED* (ping)\n";
    assert_eq!(blocks(log), vec![own("org.example.Seen")]);
}

#[test]
fn hidden_call_is_a_talk_block() {
    let log = "C7: -> org.example.Secret call org.example.Secret.Get at /\n*HIDDEN* (ping)\n";
    assert_eq!(blocks(log), vec![talk("org.example.Secret")]);
    // StartServiceByName and the like: talk on arg0
    let log = "C8: -> org.freedesktop.DBus call org.freedesktop.DBus.StartServiceByName at /\n\
               Filtering message due to arg0 org.example.Svc, policy: 0 (required 2)\n\
               *HIDDEN* (ping)\n";
    assert_eq!(blocks(log), vec![talk("org.example.Svc")]);
}

#[test]
fn what_no_single_grant_allows_is_not_a_block() {
    // a denied call to a visible name (call filter, portal rules)
    let log = "C2: -> org.freedesktop.portal.Desktop call org.freedesktop.portal.DynamicLauncher.Install at /org/freedesktop/portal/desktop\n\
               *DENIED* (ping)\n";
    assert!(blocks(log).is_empty());
    // a denied match rule
    let log = "C5: -> org.freedesktop.DBus call org.freedesktop.DBus.AddMatch at /\n*DENIED* (ping)\n";
    assert!(blocks(log).is_empty());
    // a hidden bus method without a name argument line
    let log = "C5: -> org.freedesktop.DBus call org.freedesktop.DBus.Foo at /\n*HIDDEN* (ping)\n";
    assert!(blocks(log).is_empty());
    // a signal, no destination
    let log = "C3: -> (no dest) signal org.example.Signal.Changed at /x\n*DENIED*\n";
    assert!(blocks(log).is_empty());
    // the proxy's own calls (negative serials)
    let log = "C-65532: -> org.freedesktop.DBus fake GetNameOwner for org.example.X\n*HIDDEN*\n";
    assert!(blocks(log).is_empty());
    // a rewritten GetNameOwner: arg0 filtered, then no verdict
    let log = "C9: -> org.freedesktop.DBus call org.freedesktop.DBus.GetNameOwner at /\n\
               Filtering message due to arg0 org.example.X, policy: 0 (required 1)\n\
               B9: <- org.freedesktop.DBus return error org.freedesktop.DBus.Error.NameHasNoOwner from C9\n\
               *REWRITTEN*\n";
    assert!(blocks(log).is_empty());
}

#[test]
fn a_verdict_belongs_only_to_the_message_right_before_it() {
    let log = "C7: -> org.example.Secret call org.example.Secret.Get at /\n\
               B8: <- org.example.Ok return from C6\n\
               *HIDDEN*\n\
               *HIDDEN* (ping)\n";
    assert!(blocks(log).is_empty());
}

#[test]
fn unique_and_invalid_names_are_dropped() {
    for dest in [":1.42", "noDots", "org..x", "org.1x", "org.ex ample"] {
        let log = format!("C7: -> {} call a.B.C at /\n*HIDDEN* (ping)\n", dest);
        assert!(blocks(&log).is_empty(), "{}", dest);
    }
    // a name argument the app chose: anything but a bus name is dropped,
    // markup and Nix syntax included
    for name in ["org.x<b>", "org.x\"];", "org.${x}", "org.x&y", ""] {
        let log = format!(
            "C5: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /\n\
             Filtering message due to arg0 {}, policy: 0 (required 3)\n*HIDDEN* (ping)\n",
            name
        );
        assert!(blocks(&log).is_empty(), "{}", name);
    }
    assert!(!is_well_known_name(&format!("org.{}", "a".repeat(252))));
    assert!(is_well_known_name("org.kde.StatusNotifierItem-2-1"));
    assert!(is_well_known_name("com.example._x"));
}

#[test]
fn a_forged_line_gains_nothing_beyond_a_real_call() {
    // a name with a newline splits the log line: whatever follows parses
    // like a real message, and gets the same checks
    let log = "C5: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /\n\
               Filtering message due to arg0 org.a\n\
               C6: -> org.gnome.Shell call org.gnome.Shell.Eval at /\n\
               *HIDDEN* (ping)\n";
    let b = blocks(log);
    assert_eq!(b, vec![talk("org.gnome.Shell")]);
    assert_eq!(no_line(&b[0], PortalAccess::default()), Some(NoLine::HostEscape));
}

#[test]
fn host_escape_names_get_no_line() {
    let a = PortalAccess::default();
    for n in [
        "org.gnome.Shell",
        "org.gnome.Shell.Extensions",
        "org.freedesktop.systemd1",
        "org.kde.KWin",
        "org.freedesktop.Flatpak",
    ] {
        for b in [talk(n), own(n)] {
            assert_eq!(no_line(&b, a), Some(NoLine::HostEscape), "{}", n);
            let (_, body) = message("org.example.App", &b, no_line(&b, a));
            assert!(!body.contains("permissions ="), "{}", body);
            assert!(body.contains("4.3"), "{}", body);
        }
    }
    // a name that only starts with the same letters is not covered
    assert_eq!(no_line(&talk("org.gnome.ShellX"), a), None);
    // every name of the data table
    for n in crate::profile::escape_bus_names() {
        assert!(is_escape_name(n), "{}", n);
    }
}

#[test]
fn portal_names_the_settings_withhold_get_no_line() {
    let none = PortalAccess::default();
    assert_eq!(
        no_line(&talk("org.freedesktop.portal.Desktop"), none),
        Some(NoLine::Portal)
    );
    assert_eq!(
        no_line(&talk("org.freedesktop.portal.Flatpak"), none),
        Some(NoLine::Portal)
    );
    let (_, body) = message(
        "com.example.App",
        &talk("org.freedesktop.portal.Flatpak"),
        Some(NoLine::Portal),
    );
    assert!(body.contains("dynamicLauncher and spawn"), "{}", body);
}

#[test]
fn owning_a_portal_name_gets_no_line_whatever_the_settings() {
    // owning a portal's name lets the app stand in for the portal: no
    // setting grants that, so neither the line nor a pointer to the portal
    // settings is offered, also with both settings on
    let all = PortalAccess {
        dynamic_launcher: true,
        spawn: true,
    };
    for access in [PortalAccess::default(), all] {
        for n in [
            "org.freedesktop.portal.Desktop",
            "org.freedesktop.background.Monitor",
            "org.freedesktop.portal.Flatpak",
        ] {
            assert_eq!(no_line(&own(n), access), Some(NoLine::PortalOwn), "{} {:?}", n, access);
        }
    }
    // talking to them with the settings on is the settings' business: the
    // proxy does not hide these names then, so no block arises; a name
    // beside them is unaffected
    assert_eq!(no_line(&talk("org.freedesktop.portal.Desktop"), all), None);
    assert_eq!(no_line(&own("org.freedesktop.portal.DesktopX"), all), None);
    let b = own("org.freedesktop.portal.Desktop");
    let (_, body) = message("com.example.App", &b, Some(NoLine::PortalOwn));
    assert!(!body.contains("--own-name"), "{}", body);
    assert!(!body.contains("dynamicLauncher"), "{}", body);
    assert!(body.contains("stand in for"), "{}", body);
}

#[test]
fn message_carries_the_nix_line() {
    let b = own("org.kde.StatusNotifierItem-other-2");
    let (summary, body) = message("com.example.App", &b, None);
    assert_eq!(summary, "com.example.App: D-Bus access refused");
    assert!(
        body.contains(
            "security.flatnix.apps.\"com.example.App\".permissions = [ \"--own-name=org.kde.StatusNotifierItem-other-2\" ];"
        ),
        "{}",
        body
    );
    assert!(body.contains("never adds it"), "{}", body);
    let (_, body) = message("com.example.App", &talk("org.example.Svc"), None);
    assert!(body.contains("\"--talk-name=org.example.Svc\""), "{}", body);
}

#[test]
fn long_names_are_shortened_and_get_no_line() {
    let long = format!("org.{}", "a".repeat(200));
    let b = talk(&long);
    assert!(is_well_known_name(&long));
    assert_eq!(no_line(&b, PortalAccess::default()), Some(NoLine::TooLong));
    let (_, body) = message("com.example.App", &b, Some(NoLine::TooLong));
    assert!(!body.contains(&long));
    assert!(body.contains('\u{2026}'));
    assert_eq!(shorten("abcdef", 4).chars().count(), 4);
    assert_eq!(shorten("abc", 4), "abc");
}

#[test]
fn markup_is_escaped() {
    assert_eq!(escape_markup("a<b>&c"), "a&lt;b&gt;&amp;c");
    let (summary, body) = message("x<y", &talk("org.example.A"), None);
    assert!(summary.starts_with("x&lt;y"));
    assert!(!body.contains('<'));
}

#[test]
fn limiter_once_per_name_spaced_and_capped() {
    let mut l = Limiter::default();
    let t0 = Instant::now();
    assert!(l.allow(&talk("org.a.A"), t0));
    // the same name never again
    assert!(!l.allow(&talk("org.a.A"), t0 + MIN_INTERVAL * 10));
    // another one only after the interval
    assert!(!l.allow(&talk("org.a.B"), t0 + MIN_INTERVAL / 2));
    assert!(l.allow(&talk("org.a.B"), t0 + MIN_INTERVAL));
    // the same name with another kind is another block
    assert!(l.allow(&own("org.a.B"), t0 + MIN_INTERVAL * 2));
    let mut t = t0 + MIN_INTERVAL * 2;
    let mut sent = 3;
    for i in 0..20 {
        t += MIN_INTERVAL;
        if l.allow(&talk(&format!("org.c.N{}", i)), t) {
            sent += 1;
        }
    }
    assert_eq!(sent, MAX_PER_LAUNCH);
}

#[derive(Default)]
struct Recorder {
    sent: Vec<(String, String)>,
    fail: bool,
}

impl Sink for Recorder {
    fn send(&mut self, summary: &str, body: &str) -> bool {
        self.sent.push((summary.into(), body.into()));
        !self.fail
    }
}

#[test]
fn watch_reads_lines_across_chunks_and_notifies_once() {
    let (r, w) = log_pipe().unwrap();
    let mut lw = LogWatch::new(r, "com.example.App", PortalAccess::default(), Recorder::default());
    let log = b"C5: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /\n\
                Filtering message due to arg0 org.example.Item, policy: 0 (required 3)\n\
                *HIDDEN* (ping)\n";
    // in two writes, split inside a line
    let (a, b) = log.split_at(40);
    util::write_all(w.as_raw_fd(), a).unwrap();
    assert!(lw.on_readable());
    assert!(lw.sink().sent.is_empty());
    util::write_all(w.as_raw_fd(), b).unwrap();
    assert!(lw.on_readable());
    // the same refusal again: no second notification
    util::write_all(w.as_raw_fd(), log).unwrap();
    assert!(lw.on_readable());
    assert_eq!(lw.sink().sent.len(), 1);
    assert!(lw.sink().sent[0].1.contains("--own-name=org.example.Item"));
    drop(w);
    wait_for_hangup(lw.raw_fd());
    assert!(!lw.on_readable(), "EOF ends the watch");
}

/// Waits until no copy of the pipe's write end is left. The tests run in
/// threads of one process: a child that another test forks has a copy until
/// it runs its program or exits.
fn wait_for_hangup(fd: std::os::fd::RawFd) {
    let mut pfd = libc::pollfd {
        fd,
        events: 0,
        revents: 0,
    };
    // SAFETY: one valid pollfd.
    let n = unsafe { libc::poll(&mut pfd, 1, 30_000) };
    assert!(n == 1 && pfd.revents & libc::POLLHUP != 0, "the pipe is still open");
}

#[test]
fn a_wake_reads_a_bounded_amount() {
    // a chatty proxy must not keep the supervisor in one read loop: a wake
    // reads at most a few chunks and returns to poll, which wakes it again
    let (r, w) = log_pipe().unwrap();
    let mut lw = LogWatch::new(r, "com.example.App", PortalAccess::default(), Recorder::default());
    let line = b"C1: -> org.example.A call a.B.C at /\n";
    let mut data = Vec::new();
    while data.len() < 3 * READ_CHUNK {
        data.extend_from_slice(line);
    }
    util::write_all(w.as_raw_fd(), &data).unwrap();
    assert!(lw.read_some(1));
    let mut pfd = libc::pollfd {
        fd: lw.raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd.
    assert_eq!(
        unsafe { libc::poll(&mut pfd, 1, 0) },
        1,
        "the rest waits for the next wake"
    );
    assert!(lw.on_readable());
    // SAFETY: as above.
    assert_eq!(unsafe { libc::poll(&mut pfd, 1, 0) }, 0, "a full wake drains the pipe");
}

#[test]
fn watch_drops_overlong_lines_and_stops_after_failures() {
    let (r, _w) = log_pipe().unwrap();
    let mut lw = LogWatch::new(
        r,
        "com.example.App",
        PortalAccess::default(),
        Recorder {
            fail: true,
            ..Default::default()
        },
    );
    // a long line is cut: it neither parses nor grows the buffer
    let mut long = b"C7: -> org.example.A call a.B.C at /".to_vec();
    long.extend(std::iter::repeat_n(b'x', 3 * MAX_LINE));
    long.extend_from_slice(b"\n*HIDDEN* (ping)\n");
    lw.feed(&long);
    assert!(lw.sink().sent.is_empty());
    assert!(lw.buf.is_empty());
    // failed sends: after MAX_SEND_FAILURES, no more tries
    for i in 0..5 {
        lw.limiter = Limiter::default();
        lw.feed(format!("C7: -> org.example.N{} call a.B.C at /\n*HIDDEN* (ping)\n", i).as_bytes());
    }
    assert_eq!(lw.sink().sent.len(), MAX_SEND_FAILURES as usize);
}

#[test]
fn recorded_log_excerpt() {
    // lines of a real capture (tests/apps/testdata/proxy-log-recorded.txt):
    // the proxy's own calls, replies, signals, and one hidden Ping
    let log = "C-65532: -> org.freedesktop.DBus fake GetNameOwner for org.freedesktop.portal.Fcitx\n\
               B-1: <- org.freedesktop.DBus return from C-65532\n\
               *SKIPPED*\n\
               C2: -> all signal org.a11y.atspi.Event.Object.StateChanged at /org/gtk/application/unknown/a11y/f013ca5a\n\
               C5: -> org.a11y.atspi.Registry call org.a11y.atspi.Socket.Embed at /org/a11y/atspi/accessible/root\n\
               C12: -> org.flatnix.HostSecret call org.freedesktop.DBus.Peer.Ping at /\n\
               *HIDDEN* (ping)\n\
               B44: <- :1.2 call org.freedesktop.DBus.Properties.Set at /org/a11y/atspi/accessible/root\n\
               B45: <- :1.2 return from C5\n";
    assert_eq!(blocks(log), vec![talk("org.flatnix.HostSecret")]);
}

/// File managers and terminals whose D-Bus API runs programs, and
/// KDBusService instance names, are never offered as a permission line.
#[test]
fn file_manager_and_terminal_names_get_no_line() {
    let a = PortalAccess::default();
    for n in [
        "org.gnome.Nautilus",
        "org.Nemo",
        "org.xfce.FileManager",
        "org.xfce.Thunar",
        "org.gnome.Terminal",
        "org.kde.konsole",
        "org.kde.konsole-4242",
        "org.kde.yakuake",
        "org.gnome.Ptyxis",
        "org.gnome.Console",
    ] {
        assert!(is_escape_name(n), "{}", n);
        assert_eq!(no_line(&talk(n), a), Some(NoLine::HostEscape), "{}", n);
    }
    assert!(!is_escape_name("org.kde.konsole-x"));
    assert!(!is_escape_name("org.freedesktop.FileManager1"));
}
