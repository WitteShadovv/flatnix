// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `flatnix permissions <appId> [--nix]` (bin/flatnix.rs): an app's
//! effective permissions, each with the layer it comes from (the Flathub
//! entry, flatnix's base and overrides, your `apps.<name>` entries, an
//! override file at launch), and with `--nix` the Nix lines that change
//! them. It only reads: it prints the lines and the user pastes them
//! (docs/security-tradeoffs/04-identity-permissions-and-data.md 4.15).
//!
//! Where a grant comes from is recorded at build time only with
//! `permissionOrigins` (the profile's `match.layerGrants`): each grant is
//! attributed to the last layer that set it. Without the record, a profile
//! with a single layer is still attributed to it; otherwise the source is
//! unknown.

use std::collections::BTreeSet;
use std::ffi::OsString;

use crate::context::{self, unparse_filesystem_flags, Context, FsMode, Permissions, Policy};
use crate::profile::{ExtraBind, Profile};

/// What `flatnix permissions` asks for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub app_id: String,
    pub nix: bool,
}

/// Parse the arguments of `flatnix permissions`.
pub fn parse_args(args: &[OsString]) -> Result<Request, String> {
    let mut r = Request::default();
    let mut ids = vec![];
    let mut options_done = false;
    for a in args {
        let a = a
            .to_str()
            .ok_or_else(|| format!("flatnix permissions: argument {:?} is not valid UTF-8", a))?;
        match a {
            "--" if !options_done => options_done = true,
            "--nix" if !options_done => r.nix = true,
            s if s.starts_with('-') && !options_done => {
                return Err(format!(
                    "flatnix permissions: unknown option {} (the only option is --nix)",
                    s
                ))
            }
            s => ids.push(s.to_string()),
        }
    }
    match ids.as_slice() {
        [id] if crate::inspect::is_app_name(id) => r.app_id = id.clone(),
        [id] => {
            return Err(format!(
                "flatnix permissions: {:?} is not an app ID, package or program name",
                id
            ))
        }
        _ => return Err("flatnix permissions: expected one app ID".into()),
    }
    Ok(r)
}

/// One permission as a finish-arg (`--filesystem=home:ro`), and the one
/// that revokes it in `apps.<name>.permissions` (none for a restriction or
/// a grant that no finish-arg takes back).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub arg: String,
    pub revoke: Option<String>,
}

fn grant(arg: String, revoke: Option<String>) -> Grant {
    Grant { arg, revoke }
}

fn perm_grants(p: &Permissions, on: &str, off: &str, out: &mut Vec<Grant>) {
    for (name, perm) in &p.0 {
        // fallback-x11 goes with x11: a layer that resets x11 drops it
        // (Flatpak's merge), and the X11 policy, which makes an x11 grant
        // fallback-x11 after every layer, then has nothing to rewrite
        let target = if on == "socket" && name == "fallback-x11" {
            "x11"
        } else {
            name
        };
        let revoke = Some(format!("--{}={}", off, target));
        if perm.allowed {
            out.push(grant(format!("--{}={}", on, name), revoke));
        } else if !perm.conditionals.is_empty() {
            for c in &perm.conditionals {
                out.push(grant(format!("--{}-if={}:{}", on, name, c), revoke.clone()));
            }
        } else {
            out.push(grant(format!("--{}={}", off, name), None));
        }
    }
}

fn bus_grants(bus: &std::collections::BTreeMap<String, Policy>, prefix: &str, out: &mut Vec<Grant>) {
    for (name, p) in bus {
        let none = format!("--{}no-talk-name={}", prefix, name);
        let arg = match p {
            Policy::Own => format!("--{}own-name={}", prefix, name),
            Policy::Talk => format!("--{}talk-name={}", prefix, name),
            // no finish-arg grants `see` (Flathub metadata can)
            Policy::See => format!("--{}see-name={}", prefix, name),
            Policy::None => {
                out.push(grant(none, None));
                continue;
            }
        };
        out.push(grant(arg, Some(none)));
    }
}

/// The permissions of `ctx` as finish-args, in Flatpak's order
/// (`flatpak_context_to_args`), each with its revoking finish-arg.
pub fn grants(ctx: &Context) -> Vec<Grant> {
    let mut out = vec![];
    perm_grants(&ctx.shares, "share", "unshare", &mut out);
    perm_grants(&ctx.sockets, "socket", "nosocket", &mut out);
    perm_grants(&ctx.devices, "device", "nodevice", &mut out);
    perm_grants(&ctx.features, "allow", "disallow", &mut out);
    for (k, v) in &ctx.env {
        match v {
            Some(v) => out.push(grant(format!("--env={}={}", k, v), Some(format!("--unset-env={}", k)))),
            None => out.push(grant(format!("--unset-env={}", k), None)),
        }
    }
    for p in &ctx.persistent {
        out.push(grant(format!("--persist={}", p), None));
    }
    for (k, m) in &ctx.filesystems {
        if k == "host-reset" {
            continue;
        }
        let path = unparse_filesystem_flags(k, FsMode::ReadWrite);
        if *m == FsMode::None {
            out.push(grant(format!("--nofilesystem={}", path), None));
        } else {
            out.push(grant(
                format!("--filesystem={}", unparse_filesystem_flags(k, *m)),
                Some(format!("--nofilesystem={}", path)),
            ));
        }
    }
    bus_grants(&ctx.session_bus, "", &mut out);
    bus_grants(&ctx.system_bus, "system-", &mut out);
    for (k, p) in &ctx.a11y_bus {
        if *p == Policy::Own {
            out.push(grant(format!("--a11y-own-name={}", k), None));
        }
    }
    for (key, vals) in &ctx.generic_policy {
        for v in vals {
            match v.strip_prefix('!') {
                Some(r) => out.push(grant(format!("--remove-policy={}={}", key, r), None)),
                None => out.push(grant(
                    format!("--add-policy={}={}", key, v),
                    Some(format!("--remove-policy={}={}", key, v)),
                )),
            }
        }
    }
    for q in &ctx.usb_enumerable {
        out.push(grant(format!("--usb={}", q), Some(format!("--nousb={}", q))));
    }
    for q in &ctx.usb_hidden {
        out.push(grant(format!("--nousb={}", q), None));
    }
    out
}

/// `apps.<name>.extraBinds` entries (no finish-arg revokes them).
pub fn bind_grants(binds: &[ExtraBind]) -> Vec<Grant> {
    binds
        .iter()
        .map(|b| {
            let mut s = format!("extraBinds: {}", b.src);
            if let Some(d) = &b.dest {
                s.push_str(&format!(" -> {}", d));
            }
            s.push_str(&format!(" ({}", b.mode));
            if b.optional {
                s.push_str(", optional");
            }
            if b.create {
                s.push_str(", create");
            }
            s.push(')');
            grant(s, None)
        })
        .collect()
}

/// Where a grant comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The last layer that set it (`match.layers` names).
    Layer(String),
    /// Recorded, but no layer set it as it is: a build-time adjustment.
    Build,
    /// Not in the profile: an override file applied at launch.
    Launch,
    /// The profile does not record the layers' grants.
    Unknown,
}

/// What a layer is, for people.
pub fn label(layer: &str) -> String {
    if layer.starts_with("flathub:") {
        "Flathub".into()
    } else if layer == "strict" {
        "flatnix strict base".into()
    } else if layer == "empty" {
        "empty base (replacePermissions)".into()
    } else if layer.starts_with("nix-overrides:") {
        "flatnix overrides".into()
    } else if layer == "nix-narrowed" {
        "flatnix narrowing (strictness = narrowed)".into()
    } else if let Some(k) = layer.strip_prefix("module:apps.") {
        format!("your config (apps.{})", nix_attr(k))
    } else if let Some(m) = layer.strip_prefix("policy:x11=") {
        format!("flatnix X11 policy ({})", m)
    } else {
        format!("flatnix ({})", layer)
    }
}

fn origin_label(o: &Origin) -> String {
    match o {
        Origin::Layer(l) => label(l),
        Origin::Build => "flatnix (build-time adjustment)".into(),
        Origin::Launch => "override file (at launch)".into(),
        Origin::Unknown => "?".into(),
    }
}

/// An app's permissions with their origins, and what `--nix` needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub app_id: String,
    pub package: String,
    pub layers: Vec<String>,
    /// The profile records the layers' grants (`permissionOrigins`).
    pub recorded: bool,
    pub rows: Vec<(Grant, Origin)>,
    /// In the profile, but taken away at launch by an override file.
    pub removed_at_launch: Vec<String>,
    /// The option the snippet sets (`security.flatnix.apps.<name>.permissions`).
    pub option: String,
    /// The layer of `option`, when the profile records it.
    pub own_layer: Option<String>,
    /// Its entries as written, when recorded.
    pub current: Option<Vec<String>>,
    /// Other `apps.<name>` entries that set permissions: (option, entries).
    pub others: Vec<(String, Vec<String>)>,
}

/// `name` as a Nix attribute name: bare when it is an identifier, else quoted.
pub fn nix_attr(name: &str) -> String {
    let b = name.as_bytes();
    let ident = !b.is_empty()
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'\'' | b'-'))
        && !matches!(
            name,
            "if" | "then" | "else" | "assert" | "with" | "let" | "in" | "rec" | "inherit" | "or"
        );
    if ident {
        name.to_string()
    } else {
        nix_string(name)
    }
}

/// Whether `s` is a Nix attribute path (`a.b."c d".e`: identifiers and
/// string literals without interpolation, joined by dots), as the builder
/// records an option; else it names a flatnix.lib function's argument
/// ("flatnix.lib.wrapPackage argument permissions").
pub fn is_attr_path(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    loop {
        if b.get(i) == Some(&b'"') {
            i += 1;
            loop {
                match b.get(i) {
                    None => return false,
                    Some(b'"') => break,
                    Some(b'\\') => i += 2,
                    Some(b'$') if b.get(i + 1) == Some(&b'{') => return false,
                    Some(_) => i += 1,
                }
            }
            i += 1;
        } else {
            let start = i;
            while b
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'\'' | b'-'))
            {
                i += 1;
            }
            if i == start || !(b[start].is_ascii_alphabetic() || b[start] == b'_') {
                return false;
            }
        }
        match b.get(i) {
            None => return true,
            Some(b'.') => i += 1,
            Some(_) => return false,
        }
    }
}

/// `s` as a Nix string literal (`"`, `\` and `${` escaped).
pub fn nix_string(s: &str) -> String {
    let mut out = String::from("\"");
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A recorded layer's grants (its own, as finish-args, and its binds); a
/// record the launcher could not read counts as setting nothing.
fn layer_args(p: &crate::profile::ProfilePermissions) -> BTreeSet<String> {
    let mut s: BTreeSet<String> = match Context::from_profile(p) {
        Ok(c) => grants(&c).into_iter().map(|g| g.arg).collect(),
        Err(_) => BTreeSet::new(),
    };
    s.extend(bind_grants(&p.extra_binds).into_iter().map(|g| g.arg));
    s
}

/// The view of the profile `p`; `launch` is what a launch applies
/// (run::info::launch_context), when it could be told.
pub fn view(p: &Profile, launch: Option<&Context>) -> Result<View, String> {
    let base = Context::from_profile(&p.permissions)?;
    let binds = bind_grants(&p.permissions.extra_binds);
    let mut built: Vec<Grant> = grants(&base);
    built.extend(binds.iter().cloned());
    let built_args: BTreeSet<&str> = built.iter().map(|g| g.arg.as_str()).collect();
    let mut now: Vec<Grant> = match launch {
        Some(c) => grants(c),
        None => grants(&base),
    };
    now.extend(binds);
    let now_args: BTreeSet<&str> = now.iter().map(|g| g.arg.as_str()).collect();

    let recorded_layers = p.match_.layer_grants.as_deref();
    let sets: Vec<(&str, BTreeSet<String>)> = recorded_layers
        .unwrap_or_default()
        .iter()
        .map(|l| (l.layer.as_str(), layer_args(&l.permissions)))
        .collect();
    let single = match p.match_.layers.as_slice() {
        [one] if recorded_layers.is_none() => Some(one.clone()),
        _ => None,
    };
    let rows = now
        .iter()
        .map(|g| {
            let o = if !built_args.contains(g.arg.as_str()) {
                Origin::Launch
            } else if recorded_layers.is_some() {
                sets.iter()
                    .rev()
                    .find(|(_, s)| s.contains(&g.arg))
                    .map(|(l, _)| Origin::Layer(l.to_string()))
                    .unwrap_or(Origin::Build)
            } else if let Some(l) = &single {
                Origin::Layer(l.clone())
            } else {
                Origin::Unknown
            };
            (g.clone(), o)
        })
        .collect();
    let removed_at_launch = built
        .iter()
        .filter(|g| !now_args.contains(g.arg.as_str()))
        .map(|g| g.arg.clone())
        .collect();

    // the entry the snippet replaces: the last apps.<name> layer that set
    // permissions (it wins over the earlier ones), else apps.<pname>
    let mine: Vec<_> = recorded_layers
        .unwrap_or_default()
        .iter()
        .filter(|l| l.layer.starts_with("module:apps.") && l.args.as_ref().is_some_and(|a| !a.is_empty()))
        .collect();
    let fallback_key = p.match_.package.pname.clone().unwrap_or_else(|| p.app_id.clone());
    let fallback = format!("security.flatnix.apps.{}.permissions", nix_attr(&fallback_key));
    let option_of = |l: &crate::profile::LayerGrant| {
        l.option
            .clone()
            .unwrap_or_else(|| format!("apps.{}.permissions", nix_attr(&l.layer["module:apps.".len()..])))
    };
    let (option, own_layer, current, others) = match mine.split_last() {
        Some((last, rest)) => (
            option_of(last),
            Some(last.layer.clone()),
            last.args.clone(),
            rest.iter()
                .map(|l| (option_of(l), l.args.clone().unwrap_or_default()))
                .collect(),
        ),
        None if recorded_layers.is_some() => (fallback, None, Some(vec![]), vec![]),
        None => (fallback, None, None, vec![]),
    };
    Ok(View {
        app_id: p.app_id.clone(),
        package: p.match_.package.name.clone(),
        layers: p.match_.layers.clone(),
        recorded: recorded_layers.is_some(),
        rows,
        removed_at_launch,
        option,
        own_layer,
        current,
        others,
    })
}

/// Text that came from a profile, for a terminal line.
fn t(s: &str) -> String {
    context::for_terminal(s, 300)
}

/// A Nix string of the snippet, safe on a terminal (a control character
/// in a value is shown escaped, never sent to the terminal).
fn ns(s: &str) -> String {
    context::for_terminal(&nix_string(s), 4096)
}

const NOT_RECORDED: &str = "where each grant comes from is not recorded in this build. Set \
security.flatnix.permissionOrigins = true and rebuild to see it";

/// The table `flatnix permissions` prints.
pub fn format_text(v: &View) -> String {
    let mut out = format!("{} ({})\n", t(&v.app_id), t(&v.package));
    out.push_str(&format!("layers: {}\n", t(&v.layers.join(", "))));
    if !v.recorded
        && !v
            .rows
            .iter()
            .all(|(_, o)| matches!(o, Origin::Layer(_) | Origin::Launch))
    {
        out.push_str(&format!("note: {}\n", NOT_RECORDED));
    }
    out.push('\n');
    let width = v
        .rows
        .iter()
        .map(|(g, _)| t(&g.arg).chars().count())
        .max()
        .unwrap_or(0)
        .min(56);
    if v.rows.is_empty() {
        out.push_str("  (no permissions)\n");
    }
    for (g, o) in &v.rows {
        let a = t(&g.arg);
        let pad = width.saturating_sub(a.chars().count());
        out.push_str(&format!("  {}{}  {}\n", a, " ".repeat(pad), t(&origin_label(o))));
    }
    if !v.removed_at_launch.is_empty() {
        out.push_str("\ntaken away at launch by an override file:\n");
        for a in &v.removed_at_launch {
            out.push_str(&format!("  {}\n", t(a)));
        }
    }
    out.push_str(&format!(
        "\n`flatnix permissions {} --nix` prints the Nix lines that change them.\n",
        t(&v.app_id)
    ));
    out
}

/// What `flatnix permissions --nix` prints: the option's list, with the
/// current entries and, commented out, the finish-arg that revokes each
/// other grant. Uncommenting a line and rebuilding takes the grant away.
pub fn format_nix(v: &View) -> String {
    let mut out = format!("# flatnix permissions {} --nix\n", t(&v.app_id));
    out.push_str(
        "# Paste into your configuration and rebuild. A line that is commented out\n\
         # revokes a grant the app has now: uncomment the ones you do not want.\n",
    );
    let path = is_attr_path(&v.option);
    if !path {
        // a flatnix.lib function's own argument: no attribute path
        out.push_str(&format!("# Set by: {}\n", t(&v.option)));
    }
    for (opt, args) in &v.others {
        out.push_str(&format!(
            "# {} also sets: {}\n",
            t(opt),
            args.iter().map(|a| ns(a)).collect::<Vec<_>>().join(" ")
        ));
    }
    if v.current.is_none() {
        out.push_str(&format!(
            "# Your current entries of this option are not shown: {}.\n# Keep them in the list. If they sit under another key (the app ID),\n# merge these lines into that entry instead.\n",
            NOT_RECORDED
        ));
    }
    let attr = if path { t(&v.option) } else { "permissions".to_string() };
    out.push_str(&format!("{} = [\n", attr));
    for a in v.current.iter().flatten() {
        out.push_str(&format!("  {}\n", ns(a)));
    }
    // revoke lines, grouped by origin in the order of the table
    let mut groups: Vec<(String, Vec<String>)> = vec![];
    let mut seen = BTreeSet::new();
    for (g, o) in &v.rows {
        let Some(r) = &g.revoke else { continue };
        if matches!(o, Origin::Launch) {
            continue;
        }
        if let (Origin::Layer(l), Some(own)) = (o, &v.own_layer) {
            if l == own {
                continue;
            }
        }
        if v.current.as_ref().is_some_and(|c| c.contains(r)) || !seen.insert(r.clone()) {
            continue;
        }
        let name = origin_label(o);
        match groups.iter_mut().find(|(n, _)| *n == name) {
            Some((_, rs)) => rs.push(r.clone()),
            None => groups.push((name, vec![r.clone()])),
        }
    }
    for (name, rs) in &groups {
        let from = if name == "?" {
            "source not recorded".to_string()
        } else {
            name.clone()
        };
        out.push_str(&format!("  # from {}\n", t(&from)));
        for r in rs {
            out.push_str(&format!("  # {}\n", ns(r)));
        }
    }
    out.push_str("];\n");
    if v.rows.iter().any(|(_, o)| matches!(o, Origin::Launch)) || !v.removed_at_launch.is_empty() {
        out.push_str("# Some permissions come from override files read at launch. This list does not change them.\n");
    }
    out
}

#[cfg(test)]
#[path = "permview_tests.rs"]
mod tests;
