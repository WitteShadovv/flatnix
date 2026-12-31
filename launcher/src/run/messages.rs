// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Text the launcher prints and decides nothing with: `flatnix-run`'s usage
//! and help, the rendering of a dry run (`--print-bwrap-args`), and the
//! wording of some warnings and debug lines of a launch. Every function
//! here takes what the core (run/mod.rs and the files it calls) already
//! decided and only formats it; none of them adds, removes or changes a
//! mount, socket, device, environment variable or bus rule
//! (docs/security-core.md).

use super::{DryRun, PrintFormat};
use crate::profile::Profile;
use crate::util;

/// `flatnix-run`'s usage, printed with every usage error.
pub const USAGE: &str = "usage:
  flatnix-run --profile <profile.json> [--file-forwarding] [--project <dir>] [--ephemeral] [--] [<cmd> [<arg>...]]
  flatnix-run --ephemeral [--] <appId> [<arg>...]
  flatnix-run --profile <profile.json> --print-bwrap-args[=lines|json] [--with-proxy] [--] [<cmd> [<arg>...]]
  flatnix-run --show-permissions [--file-access <path>] (--profile <profile.json> | <appId>)
  flatnix-run --file-access <path> (--profile <profile.json> | <appId>)
  flatnix-run --check-profile <profile.json>...
  flatnix-run --version | --help
";

// --help only: USAGE plus what a user debugging an app needs
// (docs/troubleshooting.md, "Debugging commands").
pub const HELP_EXTRA: &str = "
options:
  --profile <profile.json>         the app's profile (the wrappers pass it)
  --file-forwarding                export @@ ... @@ files via the document portal
  --project <dir>                  cli profiles: this launch's project directory
  --ephemeral                      a fresh, memory-backed ~/.var/app/<appId> for this
                                   run only, deleted at exit (not a security boundary)
  --print-bwrap-args[=lines|json]  print the bwrap argv instead of running
  --with-proxy                     with --print-bwrap-args: the proxy argv too
  --show-permissions               print the effective permissions (a keyfile)
  --file-access <path>             print hidden, read-only or read-write
  --check-profile <profile.json>   validate profiles and exit
  --version                        print the version and exit

environment:
  FLATNIX_DEBUG=1                         log every launcher decision to stderr
                                          (any value but empty, 0, false, no or off)
  FLATNIX_LOG_DBUS=session,system,a11y    log the D-Bus traffic the proxy filters
  FLATNIX_AUDIT=1                         at exit, print the permission lines for what
                                          the session bus proxy refused (grants nothing)

exit status:
  125  bad profile, bad command line or refused command
  126  sandbox setup failed (D-Bus proxy, instance directory, bwrap)
  127  command not found
  otherwise the app's own exit status (128+N when it died of signal N)

The full interface: docs/interfaces.md in the flatnix repository.
";

fn json_str(v: &[String]) -> serde_json::Value {
    serde_json::Value::Array(v.iter().map(|s| serde_json::Value::String(s.clone())).collect())
}

/// What `--print-bwrap-args` prints (docs/interfaces.md 2.2).
pub fn render_dry(d: &DryRun, format: Option<PrintFormat>, with_proxy: bool) -> String {
    match format {
        Some(PrintFormat::Json) => {
            let env: serde_json::Map<String, serde_json::Value> = d
                .env
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect();
            let landlock = match &d.landlock {
                Some(p) => serde_json::json!({
                    "abi": p.abi,
                    "scoped": super::landlock::scope_names(p.scoped),
                }),
                None => serde_json::Value::Null,
            };
            let j = serde_json::json!({
                "bwrap": json_str(&d.bwrap),
                "proxy": d.proxy.as_ref().map(|p| json_str(p)).unwrap_or(serde_json::Value::Null),
                "env": env,
                "landlock": landlock,
                "network": d.network.as_ref().map(|p| json_str(p)).unwrap_or(serde_json::Value::Null),
            });
            serde_json::to_string_pretty(&j).unwrap_or_default() + "\n"
        }
        _ => {
            let mut out = String::new();
            let mut line = |a: &str| {
                out.push_str(a);
                out.push('\n');
            };
            for a in &d.bwrap {
                line(a);
            }
            if with_proxy {
                line("----proxy----");
                for a in d.proxy.iter().flatten() {
                    line(a);
                }
            }
            out
        }
    }
}

/// [+] `command` for a message, if the user can run it. Only the modules
/// install `flatnix` and `flatnix-migrate`: with the library alone, or with the
/// module turned off, there is neither. The launcher names them through this
/// function alone, as the test below checks.
pub(crate) fn module_command(command: &str) -> Option<String> {
    let program = command.split(' ').next()?;
    let path = std::env::var("PATH").ok()?;
    path.split(':')
        .any(|d| d.starts_with('/') && util::is_executable(&format!("{}/{}", d, program)))
        .then(|| command.to_string())
}

/// The debug line of the argv a launch execs.
pub(crate) fn exec_line(argv: &[Vec<u8>]) -> String {
    format!(
        "exec {}",
        argv.iter()
            .map(|a| util::quote(&String::from_utf8_lossy(a)))
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// `items` joined with `, `, the first `max` of them and how many more.
pub(crate) fn capped_list(items: &[String], max: usize) -> String {
    let mut s = items.iter().take(max).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > max {
        s.push_str(&format!(" and {} more", items.len() - max));
    }
    s
}

/// [+] What a profile that a Flathub match or the user's `appId` gave the
/// ID of a Flatpak installed in one of `dirs` shares with it
/// (docs/security-tradeoffs.md 4.5), for one warning; None otherwise, and
/// for an ID that only the package claims (refused at launch instead, in
/// run/mod.rs).
pub fn same_id_flatpak_notice(profile: &Profile, dirs: &[String]) -> Option<String> {
    if profile.match_.source != "flathub" && profile.match_.method != "override" {
        return None;
    }
    let id = &profile.app_id;
    let dir = super::installed_flatpak(id, dirs)?;
    // a cli sandbox keeps its data in its own home, not ~/.var/app
    let data = if profile.cli.is_some() {
        String::new()
    } else {
        format!("~/.var/app/{}, ", id)
    };
    Some(format!(
        "app ID {id} is also the ID of the Flatpak installed in {dir}: the two share {data}\
         $XDG_RUNTIME_DIR/app/{id}, the portal permissions granted to either and the restrictions \
         of Flatpak's override files for {id}, and the document portal answers this app's file \
         access from that Flatpak's permissions. To keep them apart, set \
         security.flatnix.apps.<name>.appId (docs/security-tradeoffs.md 4.5)"
    ))
}

/// The warning after the D-Bus proxy died (supervise.rs): the buses it
/// served, from its socket names (`<bus>-bus-proxy-XXXXXX`,
/// proxy::ProxyArgs).
pub(crate) fn proxy_died_message(sockets: &[String]) -> String {
    let buses: Vec<&str> = sockets
        .iter()
        .filter_map(|s| s.rsplit('/').next()?.split_once("-bus-proxy-").map(|(b, _)| b))
        .collect();
    format!(
        "the D-Bus proxy exited while the app is running. The app has lost its bus connections ({}) \
         and cannot reconnect. It keeps running without bus access (it never falls back to the \
         host's bus). Restart the app to get its buses back.",
        if buses.is_empty() {
            "none".to_string()
        } else {
            buses.join(", ")
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command that is not there helps nobody: the lines of this directory
    /// that name one of the modules' commands ask `module_command` for it.
    #[test]
    fn commands_of_the_modules_are_named_only_where_they_exist() {
        const COMMANDS: [&str; 8] = [
            "flatnix-migrate",
            "flatnix check",
            "flatnix cves",
            "flatnix doctor",
            "flatnix info",
            "flatnix list",
            "flatnix permissions",
            "flatnix report",
        ];
        let mut found = 0;
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/run")).unwrap() {
            let path = f.unwrap().path();
            if path.to_str().unwrap().ends_with("_tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let code = text.split("\n#[cfg(test)]\nmod tests {").next().unwrap();
            for l in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                if COMMANDS.iter().any(|c| l.contains(c)) {
                    assert!(l.contains("module_command("), "{}: {}", path.display(), l);
                    found += 1;
                }
            }
        }
        assert!(found > 0);
    }

    #[test]
    fn proxy_death_message_names_the_buses() {
        let m = proxy_died_message(&[
            "/run/user/1000/.dbus-proxy/session-bus-proxy-AbC123".into(),
            "/run/user/1000/.dbus-proxy/a11y-bus-proxy-x-bus-proxy-Z".into(),
        ]);
        assert!(m.contains("(session, a11y)"), "{}", m);
        assert!(m.contains("never falls back"), "{}", m);
    }
}
