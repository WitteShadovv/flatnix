// SPDX-License-Identifier: GPL-3.0-or-later
//
// Unit tests of audit mode (audit.rs): the proxy-log parser, the line
// splitter's bounds and the report.

use super::*;

fn record(log: &str) -> Recorder {
    let mut r = Recorder::default();
    let mut l = Lines::default();
    l.feed(log.as_bytes(), &mut |x| r.line(x));
    r
}

fn keys(r: &Recorder) -> Vec<Refusal> {
    r.entries().keys().cloned().collect()
}

// Lines as xdg-dbus-proxy 0.1.x prints them with --log.
const HIDDEN_CALL: &str = "C5: -> org.example.Service call org.example.Service.Frob at /org/example\n*HIDDEN* (ping)\n";
const OWN_REFUSED: &str =
    "C6: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /org/freedesktop/DBus\n\
Filtering message due to arg0 org.example.Name, policy: 0 (required 3)\n*HIDDEN* (ping)\n";

#[test]
fn a_call_to_a_hidden_name_asks_for_talk() {
    let r = record(HIDDEN_CALL);
    assert_eq!(keys(&r), vec![Refusal::Talk("org.example.Service".into())]);
    assert_eq!(r.entries().values().next().unwrap().example, "org.example.Service.Frob");
}

#[test]
fn a_refused_request_name_asks_for_own() {
    let r = record(OWN_REFUSED);
    assert_eq!(keys(&r), vec![Refusal::Own("org.example.Name".into())]);
    // a visible name the app may not own: DENIED, still own
    let r = record(&OWN_REFUSED.replace("*HIDDEN* (ping)", "*DENIED* (ping)"));
    assert_eq!(keys(&r), vec![Refusal::Own("org.example.Name".into())]);
}

#[test]
fn start_service_by_name_asks_for_talk() {
    let r = record(
        "C7: -> org.freedesktop.DBus call org.freedesktop.DBus.StartServiceByName at /org/freedesktop/DBus\n\
         Filtering message due to arg0 org.example.Svc, policy: 0 (required 2)\n*HIDDEN* (ping)\n",
    );
    assert_eq!(keys(&r), vec![Refusal::Talk("org.example.Svc".into())]);
}

#[test]
fn lookups_and_other_bus_calls_are_not_recorded() {
    // GetNameOwner of a hidden name: the reply is rewritten, no verdict line
    let r = record(
        "C8: -> org.freedesktop.DBus call org.freedesktop.DBus.GetNameOwner at /org/freedesktop/DBus\n\
         Filtering message due to arg0 org.example.X, policy: 0 (required 1)\n\
         C9: -> org.freedesktop.DBus call org.freedesktop.DBus.ReleaseName at /org/freedesktop/DBus\n\
         Filtering message due to arg0 org.example.Y, policy: 0 (required 3)\n*HIDDEN* (ping)\n\
         C10: -> org.freedesktop.DBus call org.freedesktop.DBus.AddMatch at /org/freedesktop/DBus\n*DENIED* (ping)\n\
         C11: -> org.freedesktop.DBus call org.freedesktop.DBus.BecomeMonitor at /org/freedesktop/DBus\n*DENIED* (ping)\n",
    );
    assert!(r.entries().is_empty(), "{:?}", keys(&r));
}

#[test]
fn a_denied_call_to_a_visible_name_is_filtered_not_granted() {
    let r = record(
        "C3: -> org.freedesktop.portal.Flatpak call org.freedesktop.portal.Flatpak.Spawn at /org/freedesktop/portal/Flatpak\n*DENIED* (ping)\n",
    );
    assert_eq!(
        keys(&r),
        vec![Refusal::Filtered {
            name: "org.freedesktop.portal.Flatpak".into(),
            method: "org.freedesktop.portal.Flatpak.Spawn".into()
        }]
    );
    let rep = report("org.example.App", &r);
    assert!(!rep.contains("--talk-name"), "{}", rep);
    assert!(rep.contains("call rules or a see-only grant"), "{}", rep);
}

#[test]
fn a_call_to_a_see_only_name_gets_no_line() {
    // xdg-dbus-proxy 0.1.9 (get_dbus_method_handler): a call to a name the
    // app has only at SEE level is DENIED without an arg0 line. The report
    // must not claim no line could help; it prints none, and says the
    // refusal may come from a see-only grant.
    let r = record("C4: -> org.example.S call org.example.S.Frob at /x\n*DENIED* (ping)\n");
    assert_eq!(
        keys(&r),
        vec![Refusal::Filtered {
            name: "org.example.S".into(),
            method: "org.example.S.Frob".into()
        }]
    );
    let rep = report("org.example.App", &r);
    assert!(!rep.contains("\"--"), "{}", rep);
    assert!(!rep.contains("no single permission line"), "{}", rep);
    assert!(rep.contains("see-only grant"), "{}", rep);
}

#[test]
fn verdicts_without_ping_are_recorded() {
    // a call with NO_REPLY_EXPECTED gets the verdict without "(ping)"
    let r = record(
        "C4: -> org.example.H call org.example.H.Frob at /x\n*HIDDEN*\n\
         C5: -> org.example.S call org.example.S.Frob at /x\n*DENIED*\n",
    );
    assert_eq!(
        keys(&r),
        vec![
            Refusal::Talk("org.example.H".into()),
            Refusal::Filtered {
                name: "org.example.S".into(),
                method: "org.example.S.Frob".into()
            }
        ]
    );
}

#[test]
fn own_names_outside_the_app_id_are_marked() {
    let own = |n: &str| OWN_REFUSED.replace("org.example.Name", n);
    let log = format!(
        "{}{}{}",
        own("org.example.App.Helper"),
        own("org.example.App"),
        own("org.freedesktop.Notifications")
    );
    let rep = report("org.example.App", &record(&log));
    let line = |n: &str| {
        rep.lines()
            .find(|l| l.contains(&format!("\"--own-name={}\"", n)))
            .unwrap_or_else(|| panic!("{} missing:\n{}", n, rep))
            .to_string()
    };
    assert!(!line("org.example.App.Helper").contains("CHECK"), "{}", rep);
    assert!(!line("org.example.App").contains("CHECK"), "{}", rep);
    assert!(line("org.freedesktop.Notifications").contains("CHECK"), "{}", rep);
    // a name that only starts with the app ID's letters is outside it
    let rep = report("org.example.App", &record(&own("org.example.AppX")));
    assert!(rep.contains("CHECK"), "{}", rep);
}

#[test]
fn the_report_ends_with_a_marker() {
    let rep = report("org.example.App", &record(HIDDEN_CALL));
    assert!(
        rep.trim_end()
            .lines()
            .last()
            .unwrap()
            .starts_with("end of the flatnix audit of org.example.App"),
        "{}",
        rep
    );
}

#[test]
fn the_proxys_own_and_unrelated_lines_do_not_attribute() {
    let r = record(
        // fake calls of the proxy (negative serial), replies, a unique name,
        // no destination, a verdict without a call, incoming messages
        "C-1: -> org.freedesktop.DBus fake GetNameOwner for org.example.A\n*HIDDEN*\n\
         C4: -> org.example.B return from B2\n*DENIED*\n\
         C5: -> :1.42 call org.example.C.Frob at /x\n*HIDDEN* (ping)\n\
         C6: -> (no dest) signal org.example.D.Changed at /x\n*HIDDEN*\n\
         *HIDDEN*\n\
         B3: <- org.example.E call org.example.E.Frob at /x\n*SKIPPED*\n\
         C7: -> org.example.F call org.example.F.Frob at /x\nsomething else\n*HIDDEN*\n",
    );
    assert!(r.entries().is_empty(), "{:?}", keys(&r));
}

#[test]
fn names_the_app_chose_are_validated() {
    // the log echoes what the app sent; an invalid name is ignored
    for dest in [
        "org",
        "org..x",
        "org.1x",
        "org.ex ample",
        "org.x.*",
        &format!("org.{}", "a".repeat(300)),
    ] {
        let r = record(&format!("C1: -> {} call a.b.C at /x\n*HIDDEN*\n", dest));
        assert!(r.entries().is_empty(), "{:?}: {:?}", dest, keys(&r));
    }
    let r = record(
        "C1: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /\n\
         Filtering message due to arg0 org.x; rm -rf, policy: 0 (required 3)\n*HIDDEN*\n",
    );
    assert!(r.entries().is_empty(), "{:?}", keys(&r));
    // a method with characters a member cannot have
    let r = record("C1: -> org.example.S call org.example.S.F\u{1b}[2J at /x\n*HIDDEN*\n");
    assert!(r.entries().is_empty(), "{:?}", keys(&r));
}

#[test]
fn host_escape_and_portal_names_get_no_line() {
    let r = record(
        "C1: -> org.kde.KWin call org.kde.kwin.Scripting.loadScript at /Scripting\n*HIDDEN* (ping)\n\
         C2: -> org.gnome.Shell.Extensions call org.gnome.Shell.Extensions.InstallRemoteExtension at /x\n*HIDDEN* (ping)\n\
         C3: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /\n\
         Filtering message due to arg0 org.freedesktop.Flatpak, policy: 0 (required 3)\n*HIDDEN* (ping)\n\
         C4: -> org.freedesktop.impl.portal.desktop.gtk call org.freedesktop.impl.portal.Screenshot.Screenshot at /x\n*HIDDEN* (ping)\n\
         C5: -> org.freedesktop.portal.Desktop call org.freedesktop.portal.X.Y at /x\n*HIDDEN* (ping)\n",
    );
    assert_eq!(r.entries().len(), 5);
    let rep = report("org.example.App", &r);
    assert!(!rep.contains("\"--"), "a line was suggested:\n{}", rep);
    assert!(!rep.contains("permissions = ["), "{}", rep);
    for n in [
        "org.kde.KWin",
        "org.gnome.Shell.Extensions",
        "org.freedesktop.Flatpak",
        "org.freedesktop.impl.portal.desktop.gtk",
        "org.freedesktop.portal.Desktop",
    ] {
        assert!(rep.contains(&format!("  {} (", n)), "{} not named:\n{}", n, rep);
    }
    assert!(rep.contains("4.3"), "{}", rep);
}

#[test]
fn every_escape_name_is_withheld() {
    for n in crate::profile::escape_bus_names() {
        assert!(withheld(n).is_some(), "{}", n);
        assert!(withheld(&format!("{}.Sub", n)).is_some(), "{}.Sub", n);
    }
    assert!(withheld("org.example.Service").is_none());
    // a name that only starts with the same letters
    assert!(withheld("org.freedesktop.portalx.Y").is_none());
}

#[test]
fn the_report_prints_the_lines_once_with_counts() {
    let log = format!("{}{}{}", HIDDEN_CALL, HIDDEN_CALL, OWN_REFUSED);
    let rep = report("org.example.App", &record(&log));
    assert!(
        rep.contains("security.flatnix.apps.\"org.example.App\".permissions = ["),
        "{}",
        rep
    );
    assert_eq!(rep.matches("\"--talk-name=org.example.Service\"").count(), 1, "{}", rep);
    assert!(rep.contains("org.example.Service.Frob refused 2 times"), "{}", rep);
    assert!(
        rep.contains("\"--own-name=org.example.Name\"  # RequestName refused once"),
        "{}",
        rep
    );
    assert!(rep.contains("only what this run did"), "{}", rep);
}

#[test]
fn an_empty_run_says_so_with_the_caveat() {
    let rep = report("org.example.App", &Recorder::default());
    assert!(rep.contains("nothing was refused"), "{}", rep);
    assert!(rep.contains("only what this run did"), "{}", rep);
}

#[test]
fn entries_are_capped() {
    let mut log = String::new();
    for i in 0..(MAX_ENTRIES + 10) {
        log.push_str(&format!(
            "C{}: -> org.example.S{} call a.b.C at /x\n*HIDDEN*\n",
            i + 1,
            i
        ));
    }
    let r = record(&log);
    assert_eq!(r.entries().len(), MAX_ENTRIES);
    assert_eq!(r.overflow, 10);
    assert!(report("a.b", &r).contains("10 more refusals not listed"));
}

#[test]
fn lines_are_bounded_and_split_across_reads() {
    let mut got: Vec<Vec<u8>> = Vec::new();
    let mut l = Lines::default();
    let long = vec![b'x'; MAX_LINE + 1];
    l.feed(b"ab", &mut |x| got.push(x.to_vec()));
    l.feed(b"c\nd", &mut |x| got.push(x.to_vec()));
    l.feed(&long, &mut |x| got.push(x.to_vec()));
    l.feed(b"\n", &mut |x| got.push(x.to_vec()));
    l.feed(&vec![b'y'; MAX_LINE], &mut |x| got.push(x.to_vec()));
    l.feed(b"\nz\n", &mut |x| got.push(x.to_vec()));
    // "d" + the overlong line is dropped whole; a line of exactly MAX_LINE
    // is kept
    assert_eq!(got, vec![b"abc".to_vec(), vec![b'y'; MAX_LINE], b"z".to_vec()]);
}

#[test]
fn a_split_record_is_still_parsed() {
    let mut r = Recorder::default();
    let mut l = Lines::default();
    for b in HIDDEN_CALL.as_bytes().chunks(3) {
        l.feed(b, &mut |x| r.line(x));
    }
    assert_eq!(keys(&r), vec![Refusal::Talk("org.example.Service".into())]);
}

#[test]
fn invalid_utf8_resets_the_state() {
    let mut r = Recorder::default();
    r.line(b"C5: -> org.example.Service call org.example.Service.Frob at /x");
    r.line(b"\xff\xfe");
    r.line(b"*HIDDEN*");
    assert!(r.entries().is_empty());
}

#[test]
fn a_log_of_xdg_dbus_proxy_0_1_9() {
    // captured from xdg-dbus-proxy 0.1.9 (--filter --log) for three
    // clients: a call to a hidden name, RequestName of a name it may not
    // own, GetNameOwner of a hidden name
    let log = "C1: -> org.freedesktop.DBus call org.freedesktop.DBus.Hello at /org/freedesktop/DBus
B1: <- org.freedesktop.DBus return from C1
B2: <- org.freedesktop.DBus signal org.freedesktop.DBus.NameAcquired at /org/freedesktop/DBus
C2: -> org.example.Service call org.example.Service.Frob at /org/example
*HIDDEN* (ping)
B3: <- (no sender) return from C2
*REWRITTEN*
C1: -> org.freedesktop.DBus call org.freedesktop.DBus.Hello at /org/freedesktop/DBus
B1: <- org.freedesktop.DBus return from C1
B2: <- org.freedesktop.DBus signal org.freedesktop.DBus.NameAcquired at /org/freedesktop/DBus
C2: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /org/freedesktop/DBus
Filtering message due to arg0 org.example.Name, policy: 0 (required 3)
*HIDDEN* (ping)
B3: <- (no sender) return from C2
*REWRITTEN*
C1: -> org.freedesktop.DBus call org.freedesktop.DBus.Hello at /org/freedesktop/DBus
B1: <- org.freedesktop.DBus return from C1
B2: <- org.freedesktop.DBus signal org.freedesktop.DBus.NameAcquired at /org/freedesktop/DBus
C2: -> org.freedesktop.DBus call org.freedesktop.DBus.GetNameOwner at /org/freedesktop/DBus
Filtering message due to arg0 org.example.X, policy: 0 (required 1)
B3: <- (no sender) return from C2
*REWRITTEN*
";
    let r = record(log);
    assert_eq!(
        keys(&r),
        vec![
            Refusal::Talk("org.example.Service".into()),
            Refusal::Own("org.example.Name".into())
        ]
    );
}
