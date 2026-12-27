// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The checks behind the fuzz targets (fuzz_targets/*.rs, README.md). Each
//! target hands its input to one function here; a function panics when a
//! parser panics or a property fails, which libFuzzer reports as a crash.

use arbitrary::{Arbitrary, Result as AResult, Unstructured};
use flatnix::context::{self, parse_filesystem, unparse_filesystem_flags, Context, FsMode, Policy};
use flatnix::dbus::{self, Value};
use flatnix::keyfile::{self, KeyFile};
use flatnix::profile::Profile;
use flatnix::shim::{self, Invocation};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

pub mod glib;
#[cfg(feature = "glib")]
pub mod glib_ffi;

// ---------------------------------------------------------------- keyfile

/// A key file's groups, each with its keys and their raw values.
type KeyFileShape = Vec<(String, Vec<(String, Option<String>)>)>;

/// Any text: the parser and the getters must not panic, and what
/// `to_data` writes must parse back to the same key file.
pub fn keyfile(data: &[u8]) {
    let Ok(s) = std::str::from_utf8(data) else { return };
    let kf = KeyFile::parse(s);
    for g in kf.groups() {
        for k in kf.keys(g) {
            let _ = kf.get_string(g, k);
            let _ = kf.get_string_list(g, k);
        }
    }
    // A raw value that ends in `\r` loses it: `to_data` ends the line with
    // `\n`, and a reader drops a `\r` before it (GLib's format does the same).
    let again = KeyFile::parse(&kf.to_data());
    let shape = |k: &KeyFile| -> KeyFileShape {
        k.groups()
            .map(|g| {
                let kv = k
                    .keys(g)
                    .into_iter()
                    .map(|key| {
                        (
                            key.to_string(),
                            k.get_string(g, key).map(|v| v.trim_end_matches('\r').to_string()),
                        )
                    })
                    .collect();
                (g.to_string(), kv)
            })
            .collect()
    };
    assert_eq!(
        shape(&kf),
        shape(&again),
        "to_data does not parse back\n{:?}",
        kf.to_data()
    );
}

#[derive(Arbitrary, Debug)]
pub enum KfValue {
    Str(String),
    List(Vec<String>),
    Bool(bool),
}

#[derive(Arbitrary, Debug)]
pub struct KfEntry {
    /// One of a few fixed group names, or `group`.
    pub group_sel: u8,
    pub group: String,
    pub key: String,
    pub value: KfValue,
}

const GROUPS: &[&str] = &["Application", "Context", "Environment", "Instance", "Policy x"];

/// Values set through the typed setters read back unchanged (where the
/// format can carry them, as in GLib), the escaping is GLib's byte for
/// byte, and names GLib refuses are not written.
pub fn keyfile_roundtrip(entries: Vec<KfEntry>) {
    let mut kf = KeyFile::new();
    // the model: (group, key) -> what the setter stored, in GLib's terms
    let mut model: Vec<((String, String), KfValue)> = Vec::new();
    for e in entries {
        let group = match GROUPS.get(e.group_sel as usize) {
            Some(g) => g.to_string(),
            None => e.group.clone(),
        };
        let valid = glib::is_group_name(&group) && glib::is_key_name(&e.key);
        match &e.value {
            KfValue::Str(s) => {
                assert_eq!(
                    keyfile::escape_value(s, false),
                    glib::escape(s, false),
                    "escape {:?}",
                    s
                );
                kf.set_string(&group, &e.key, s);
            }
            KfValue::List(l) => {
                for s in l {
                    assert_eq!(keyfile::escape_value(s, true), glib::escape(s, true), "escape {:?}", s);
                }
                kf.set_string_list(&group, &e.key, l);
            }
            KfValue::Bool(b) => kf.set_boolean(&group, &e.key, *b),
        }
        if valid {
            let k = (group, e.key.clone());
            model.retain(|(mk, _)| *mk != k);
            model.push((k, e.value));
        }
    }
    let data = kf.to_data();
    let back = KeyFile::parse(&data);
    // nothing but the valid entries
    let mut n = 0;
    for g in back.groups() {
        n += back.keys(g).len();
    }
    assert_eq!(n, model.len(), "keys in {:?}", data);
    for ((g, k), v) in &model {
        match v {
            KfValue::Str(s) => {
                let expect = glib::reads_back(s);
                assert_eq!(back.get_string(g, k).as_deref(), Some(expect.as_str()), "{:?}", data);
            }
            KfValue::List(l) => {
                let mut expect: Vec<String> = l.clone();
                if let Some(first) = expect.first_mut() {
                    *first = glib::reads_back(first);
                }
                assert_eq!(back.get_string_list(g, k), Some(expect), "{:?}", data);
            }
            KfValue::Bool(b) => {
                assert_eq!(
                    back.get_string(g, k).as_deref(),
                    Some(if *b { "true" } else { "false" })
                );
            }
        }
    }
}

/// [feature glib] A file libglib loads reads the same here: the same
/// groups and keys (but translations: GLib drops other locales'), and the
/// same `get_string` and `get_string_list` results, failures included.
#[cfg(feature = "glib")]
pub fn keyfile_glib(data: &[u8]) {
    let Ok(s) = std::str::from_utf8(data) else { return };
    if s.contains('\0') {
        return;
    }
    let Some(groups) = glib_ffi::load(s) else { return };
    let kf = KeyFile::parse(s);
    let mine: Vec<&str> = kf.groups().collect();
    let theirs: Vec<&str> = groups.iter().map(|(g, _)| g.as_str()).collect();
    assert_eq!(mine, theirs, "groups of {:?}", s);
    for (g, keys) in &groups {
        let mine: Vec<&str> = kf.keys(g).into_iter().filter(|k| !k.contains('[')).collect();
        let theirs: Vec<&str> = keys
            .iter()
            .map(|(k, _, _)| k.as_str())
            .filter(|k| !k.contains('['))
            .collect();
        assert_eq!(mine, theirs, "keys of [{}] in {:?}", g, s);
        for (k, string, list) in keys.iter().filter(|(k, _, _)| !k.contains('[')) {
            assert_eq!(&kf.get_string(g, k), string, "[{}] {} in {:?}", g, k, s);
            assert_eq!(&kf.get_string_list(g, k), list, "[{}] {} list in {:?}", g, k, s);
        }
    }
}

/// [feature glib] An override file: `overrides::check_keyfile_syntax`
/// accepts exactly what `g_key_file_load_from_data` loads (Flatpak's
/// `flatpak_load_override_keyfile`), so a file that stops `flatpak run`
/// stops the launch too, and no other; a loaded layer survives the
/// context round trips.
#[cfg(feature = "glib")]
pub fn overrides_glib(data: &[u8]) {
    let Ok(s) = std::str::from_utf8(data) else { return };
    if s.contains('\0') {
        return;
    }
    let mine = flatnix::overrides::check_keyfile_syntax(s);
    let glib = glib_ffi::load(s).is_some();
    // The one known difference, failing closed: a locale suffix with
    // non-ASCII letters, which GLib takes (keyfile::is_glib_key_name).
    let non_ascii_locale = matches!(&mine, Err(e) if e.contains("invalid key name")) && !s.is_ascii();
    if !(glib && non_ascii_locale) {
        assert_eq!(mine.is_ok(), glib, "{:?}: {:?}", s, mine);
    }
    let mut dropped = Vec::new();
    if let Ok(c) = flatnix::overrides::load_layer("f", s, &mut dropped) {
        context_roundtrips(&c);
    }
}

/// [feature glib] The typed setters and `to_data` write what libglib's
/// write, byte for byte, for every name flatnix writes (it refuses more
/// names than GLib: `keyfile::is_key_name`).
#[cfg(feature = "glib")]
pub fn keyfile_write_glib(entries: Vec<KfEntry>) {
    let mut kf = KeyFile::new();
    let mut theirs: Vec<(String, String, &KfValue)> = Vec::new();
    for e in &entries {
        let group = match GROUPS.get(e.group_sel as usize) {
            Some(g) => g.to_string(),
            None => e.group.clone(),
        };
        let nul = |s: &str| s.contains('\0');
        let has_nul = nul(&group)
            || nul(&e.key)
            || match &e.value {
                KfValue::Str(s) => nul(s),
                KfValue::List(l) => l.iter().any(|s| nul(s)),
                KfValue::Bool(_) => false,
            };
        if has_nul || !keyfile::is_group_name(&group) || !keyfile::is_key_name(&e.key) {
            continue;
        }
        match &e.value {
            KfValue::Str(s) => kf.set_string(&group, &e.key, s),
            KfValue::List(l) => kf.set_string_list(&group, &e.key, l),
            KfValue::Bool(b) => kf.set_boolean(&group, &e.key, *b),
        }
        theirs.push((group, e.key.clone(), &e.value));
    }
    let bools = ["false".to_string(), "true".to_string()];
    let calls: Vec<(&str, &str, glib_ffi::Value)> = theirs
        .iter()
        .map(|(g, k, v)| {
            let v = match v {
                KfValue::Str(s) => glib_ffi::Value::Str(s),
                KfValue::List(l) => glib_ffi::Value::List(l),
                KfValue::Bool(b) => glib_ffi::Value::Str(&bools[*b as usize]),
            };
            (g.as_str(), k.as_str(), v)
        })
        .collect();
    assert_eq!(kf.to_data(), glib_ffi::write(&calls));
}

// ---------------------------------------------------------------- contexts

/// What a sandbox gets from a context: the evaluated permission bits (for
/// every outcome of the run-time conditions) and everything but hide
/// entries and `!` policy removals (`flatten`, as in /.flatpak-info).
#[derive(Debug, PartialEq)]
pub struct Flat {
    allowed: Vec<context::Allowed>,
    filesystems: Vec<(String, FsMode)>,
    persistent: Vec<String>,
    session_bus: BTreeMap<String, Policy>,
    system_bus: BTreeMap<String, Policy>,
    a11y_bus: BTreeMap<String, Policy>,
    env: BTreeMap<String, Option<String>>,
    generic_policy: BTreeMap<String, Vec<String>>,
    usb_enumerable: Vec<String>,
    usb_hidden: Vec<String>,
    dconf: BTreeMap<String, String>,
}

pub fn flat(c: &Context) -> Flat {
    let mut allowed = Vec::new();
    for bits in 0..4u32 {
        allowed.push(c.compute_allowed(&mut |cond| {
            if cond == context::CONDITION_HAS_WAYLAND {
                bits & 1 != 0
            } else {
                bits & 2 != 0
            }
        }));
    }
    let bus = |m: &BTreeMap<String, Policy>| {
        m.iter()
            .filter(|(_, p)| **p != Policy::None)
            .map(|(k, p)| (k.clone(), *p))
            .collect()
    };
    Flat {
        allowed,
        filesystems: {
            // the order of the exports is the paths' order, not the context's
            let mut v: Vec<_> = c
                .filesystems
                .iter()
                .filter(|(k, m)| *m != FsMode::None && k != "host-reset")
                .cloned()
                .collect();
            v.sort();
            v
        },
        persistent: c.persistent.clone(),
        session_bus: bus(&c.session_bus),
        system_bus: bus(&c.system_bus),
        a11y_bus: bus(&c.a11y_bus),
        env: c.env.clone(),
        generic_policy: c
            .generic_policy
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.iter().filter(|x| !x.starts_with('!')).cloned().collect::<Vec<_>>(),
                )
            })
            .filter(|(_, v)| !v.is_empty())
            .collect(),
        usb_enumerable: c.usb_enumerable.clone(),
        usb_hidden: c.usb_hidden.clone(),
        dconf: c.dconf.clone(),
    }
}

fn load(data: &str) -> Result<Context, String> {
    let mut c = Context::new();
    let mut dropped = Vec::new();
    c.load_metadata(&KeyFile::parse(data), &mut dropped)?;
    Ok(c)
}

/// The round trips a valid context must survive: `flatpak_context_to_args`
/// and back, the unflattened metadata and back (same context), the
/// flattened metadata (/.flatpak-info) and the profile form (same sandbox),
/// and merging into an empty context or into itself.
pub fn context_roundtrips(c: &Context) {
    // Metadata may name permissions and conditions Flatpak does not know
    // (kept, never true); finish-args and profiles refuse them, as Flatpak's
    // option parser does.
    let known = known_names(c);
    if known {
        let args = c.to_args();
        let mut back = context::parse_finish_args(&args).unwrap_or_else(|e| panic!("to_args {:?}: {}", args, e));
        // [X-DConf] is flatnix's own, not an option
        back.dconf = c.dconf.clone();
        // Bus policies without an option, in Flatpak too: `see`, and all but
        // `own` on the accessibility bus (`--a11y-own-name`).
        let mut want = flat(c);
        want.session_bus.retain(|_, p| *p != Policy::See);
        want.system_bus.retain(|_, p| *p != Policy::See);
        want.a11y_bus.retain(|_, p| *p == Policy::Own);
        assert_eq!(flat(&back), want, "to_args {:?}", args);
        assert_eq!(
            sorted(back.filesystems.clone()),
            sorted(without_reset(c)),
            "to_args {:?}",
            args
        );
    }

    // A permission named `if` cannot be written as a bare name (it reads
    // as a malformed `if:` entry), in Flatpak as here; a policy value
    // that starts with a form feed loses it (see `in_keyfile`).
    let writable = !c.shares.0.contains_key("if")
        && !c.sockets.0.contains_key("if")
        && !c.devices.0.contains_key("if")
        && !c.features.0.contains_key("if")
        && !c.generic_policy.values().flatten().any(|v| v.starts_with('\x0c'));
    if writable {
        let mut kf = KeyFile::new();
        c.save_metadata(false, &mut kf);
        let data = kf.to_data();
        let back = load(&data).unwrap_or_else(|e| panic!("metadata {:?}: {}", data, e));
        assert_eq!(flat(&back), in_keyfile(flat(c)), "metadata {:?}", data);

        let mut kf = KeyFile::new();
        c.save_metadata(true, &mut kf);
        let data = kf.to_data();
        let back = load(&data).unwrap_or_else(|e| panic!("flattened metadata {:?}: {}", data, e));
        assert_eq!(flat(&back), in_keyfile(flat(c)), "flattened metadata {:?}", data);
    }

    if known {
        let p = c.to_profile();
        let back = Context::from_profile(&p).unwrap_or_else(|e| panic!("profile {:?}: {}", p, e));
        assert_eq!(flat(&back), flat(c), "profile {:?}", p);
        let (mut p1, mut p2) = (back.to_profile(), p.clone());
        p1.context.filesystems.sort();
        p2.context.filesystems.sort();
        assert_eq!(p1, p2, "to_profile is not idempotent");
    }

    let mut m = Context::new();
    m.merge(c);
    assert_eq!(flat(&m), flat(c), "merge into empty");
    let mut m = c.clone();
    m.merge(c);
    assert_eq!(flat(&m), flat(c), "merge into itself");
}

/// What a key file gives back of the strings in `f`: GLib's format has no
/// escape for a leading form feed, and the reader drops it
/// (`glib::reads_back`; the same in Flatpak's metadata). The accessibility
/// bus section is written and never read, as in Flatpak.
fn in_keyfile(mut f: Flat) -> Flat {
    f.a11y_bus.clear();
    for v in f.env.values_mut().flatten() {
        *v = glib::reads_back(v);
    }
    for v in f.dconf.values_mut() {
        *v = glib::reads_back(v);
    }
    f
}

/// Only permission names and conditions Flatpak knows, no `..` in a
/// persistent path (a profile refuses it, Flatpak's parsers do not; the
/// launcher creates persistent directories beneath the app's own) and no
/// policy value `!!...` (metadata can say it, `--remove-policy` cannot).
fn known_names(c: &Context) -> bool {
    if c.persistent.iter().any(|p| p.split('/').any(|x| x == "..")) {
        return false;
    }
    if c.generic_policy.values().flatten().any(|v| v.starts_with("!!")) {
        return false;
    }
    [
        (&c.shares, context::SHARES),
        (&c.sockets, context::SOCKETS),
        (&c.devices, context::DEVICES),
        (&c.features, context::FEATURES),
    ]
    .iter()
    .all(|(perms, names)| {
        perms.0.iter().all(|(n, p)| {
            names.contains(&n.as_str())
                && p.conditionals
                    .iter()
                    .all(|cond| context::CONDITIONS.contains(&context::parse_negated(cond).0))
        })
    })
}

fn sorted<T: Ord>(mut v: Vec<T>) -> Vec<T> {
    v.sort();
    v
}

/// The filesystems without the `host-reset` marker that `--nofilesystem=host:reset` adds.
fn without_reset(c: &Context) -> Vec<(String, FsMode)> {
    c.filesystems
        .iter()
        .filter(|(k, _)| k != "host-reset")
        .cloned()
        .collect()
}

/// A metadata or override key file (`flatpak_context_load_metadata`).
pub fn metadata(data: &[u8]) {
    let Ok(s) = std::str::from_utf8(data) else { return };
    let Ok(c) = load(s) else { return };
    context_roundtrips(&c);
}

/// Finish-args (`flatpak override` options). The generator emits mostly
/// well-formed options so that the round trips see real contexts.
#[derive(Debug)]
pub struct FinishArgs(pub Vec<String>);

const OPTS: &[&str] = &[
    "share",
    "unshare",
    "share-if",
    "socket",
    "nosocket",
    "socket-if",
    "device",
    "nodevice",
    "device-if",
    "allow",
    "disallow",
    "allow-if",
    "filesystem",
    "nofilesystem",
    "persist",
    "env",
    "unset-env",
    "own-name",
    "talk-name",
    "no-talk-name",
    "system-own-name",
    "system-talk-name",
    "system-no-talk-name",
    "a11y-own-name",
    "add-policy",
    "remove-policy",
    "usb",
    "nousb",
];

fn pick<'a>(u: &mut Unstructured, from: &[&'a str]) -> AResult<&'a str> {
    Ok(from[u.choose_index(from.len())?])
}

fn word(u: &mut Unstructured) -> AResult<String> {
    // short words from a small alphabet, sometimes arbitrary text
    if u.ratio(1, 4)? {
        return String::arbitrary(u);
    }
    let alphabet = b"ab.-_/~:\\!=;[] \n\t";
    let n = u.int_in_range(0..=8)?;
    let mut s = String::new();
    for _ in 0..n {
        s.push(alphabet[u.choose_index(alphabet.len())?] as char);
    }
    Ok(s)
}

impl<'a> Arbitrary<'a> for FinishArgs {
    fn arbitrary(u: &mut Unstructured<'a>) -> AResult<Self> {
        let mut v = Vec::new();
        let n = u.int_in_range(0..=12)?;
        for _ in 0..n {
            let opt = pick(u, OPTS)?;
            let names: &[&str] = match opt {
                "share" | "unshare" | "share-if" => context::SHARES,
                "socket" | "nosocket" | "socket-if" => context::SOCKETS,
                "device" | "nodevice" | "device-if" => context::DEVICES,
                _ => context::FEATURES,
            };
            let value = match opt {
                o if o.ends_with("-if") => {
                    let neg = if u.arbitrary()? { "!" } else { "" };
                    format!("{}:{}{}", pick(u, names)?, neg, pick(u, context::CONDITIONS)?)
                }
                "share" | "unshare" | "socket" | "nosocket" | "device" | "nodevice" | "allow" | "disallow" => {
                    pick(u, names)?.to_string()
                }
                "filesystem" | "nofilesystem" => {
                    let base = match u.int_in_range(0..=3)? {
                        0 => pick(u, context::SPECIAL_FILESYSTEMS)?.to_string(),
                        1 => format!("~/{}", word(u)?),
                        2 => format!("/{}", word(u)?),
                        _ => format!("xdg-download/{}", word(u)?),
                    };
                    let suffix = pick(u, &["", ":ro", ":rw", ":create", ":reset", ":x"])?;
                    format!("{}{}", base, suffix)
                }
                "own-name"
                | "talk-name"
                | "no-talk-name"
                | "system-own-name"
                | "system-talk-name"
                | "system-no-talk-name"
                | "a11y-own-name" => {
                    let star = if u.arbitrary()? { ".*" } else { "" };
                    format!("org.{}.x{}", word(u)?, star)
                }
                "add-policy" | "remove-policy" => format!("{}.{}={}", word(u)?, word(u)?, word(u)?),
                "usb" | "nousb" => pick(u, &["all", "cls:03:*", "vnd:046d", "dev:c52b", "vnd:046d+dev:c52b"])?.into(),
                "env" => format!("{}={}", word(u)?, word(u)?),
                _ => word(u)?,
            };
            v.push(format!("--{}={}", opt, value));
        }
        Ok(FinishArgs(v))
    }
}

pub fn finish_args(a: FinishArgs) {
    let Ok(c) = context::parse_finish_args(&a.0) else {
        return;
    };
    context_roundtrips(&c);
}

/// One filesystem token: what `unparse_filesystem_flags` writes parses back
/// to the same location and mode, and the result is normalised.
pub fn filesystem(data: &[u8]) {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let Ok(s) = std::str::from_utf8(rest) else { return };
    let negated = first & 1 != 0;
    let Ok((fs, mode)) = parse_filesystem(s, negated) else {
        return;
    };
    assert!(
        !fs.contains("/../") && !fs.ends_with("/..") && fs != "/",
        "{:?} -> {:?}",
        s,
        fs
    );
    assert!(!fs.contains("//"), "{:?} -> {:?}", s, fs);
    let (token, neg) = if mode == FsMode::None {
        (unparse_filesystem_flags(&fs, FsMode::ReadWrite), true)
    } else {
        (unparse_filesystem_flags(&fs, mode), false)
    };
    assert_eq!(
        parse_filesystem(&token, neg).map_err(|e| e.msg),
        Ok((fs.clone(), mode)),
        "{:?} -> {:?} -> {:?}",
        s,
        fs,
        token
    );
}

// ---------------------------------------------------------------- profile

/// A profile: serialising a valid one gives it back; its permissions
/// survive the context round trips.
pub fn profile(data: &[u8]) {
    let Ok(s) = std::str::from_utf8(data) else { return };
    let Ok(p) = Profile::from_json(s) else { return };
    let json = serde_json::to_string(&p).unwrap();
    assert_eq!(Profile::from_json(&json).as_ref(), Ok(&p), "{}", json);
    let c = Context::from_profile(&p.permissions).expect("validate() accepted the permissions");
    context_roundtrips(&c);
}

// ---------------------------------------------------------------- shim

/// A profile for `parse_run_options` and `flatnix_run_argv` (an example
/// profile, with the a11y bus and the document portal as `options` says).
fn shim_profile(options: u8) -> flatnix::profile::Profile {
    static BASE: std::sync::OnceLock<flatnix::profile::Profile> = std::sync::OnceLock::new();
    let mut p = BASE
        .get_or_init(|| {
            flatnix::profile::Profile::from_json(include_str!(
                "../../../docs/examples/org.gnome.TextEditor.profile.json"
            ))
            .expect("example profile")
        })
        .clone();
    p.options.a11y_bus = options & 1 != 0;
    p.options.document_portal = options & 2 != 0;
    p
}

/// A `flatpak` argv (without argv[0]; the input's NUL-separated words,
/// any bytes): `shim::classify` must not panic; a `run` it accepts names a
/// valid app id right before the app's arguments, which are the argv's
/// tail, and every option before it starts with `-`. What
/// `parse_run_options` accepts gives a flatnix-run argv of `--profile P
/// --` then the command, then the app's arguments, untouched: nothing the
/// caller passes can become an option of flatnix-run.
pub fn shim_argv(data: &[u8]) {
    let Some((&options, rest)) = data.split_first() else {
        return;
    };
    let argv: Vec<OsString> = rest
        .split(|b| *b == 0)
        .map(|w| OsString::from_vec(w.to_vec()))
        .collect();
    match shim::classify(&argv) {
        Invocation::Run(r) => {
            assert!(context::is_valid_app_id(&r.app_id), "{:?}", r.app_id);
            assert!(argv.ends_with(&r.args), "{:?} {:?}", argv, r.args);
            let app_ref = &argv[argv.len() - r.args.len() - 1];
            let id = app_ref.as_bytes().split(|b| *b == b'/').next().unwrap();
            assert_eq!(id, r.app_id.as_bytes(), "{:?}", argv);
            assert!(argv.iter().any(|a| a == "run"), "{:?}", argv);
            assert!(
                r.options.iter().all(|o| o.as_bytes().starts_with(b"-")),
                "{:?}",
                r.options
            );
            let profile = shim_profile(options);
            let Ok(opts) = shim::parse_run_options(&r, &profile) else {
                return;
            };
            if let Some(c) = &opts.command {
                assert!(shim::check_command(c).is_ok() && !c.starts_with('-'), "{:?}", c);
            }
            let out = shim::flatnix_run_argv("/p.json", &opts, &r.args, &profile);
            assert_eq!(out[..3], ["--profile", "/p.json", "--"], "{:?}", out);
            assert!(out.ends_with(&r.args), "{:?}", out);
            let program: Vec<OsString> = match &opts.command {
                Some(c) => vec![c.into()],
                None if r.args.is_empty() => vec![],
                None => profile.command.default.iter().map(OsString::from).collect(),
            };
            assert_eq!(out[3..out.len() - r.args.len()], program[..], "{:?}", out);
        }
        Invocation::Ps(rest) | Invocation::Kill(rest) | Invocation::List(rest) | Invocation::Info(rest) => {
            assert!(argv.ends_with(&rest), "{:?} {:?}", argv, rest)
        }
        Invocation::Other => {}
    }
}

// ---------------------------------------------------------------- gshell

/// An application id for `gshell_glib`'s `Exec` lines, and ids that must not
/// match it (a prefix, an extension, another app).
const EXEC_APP: &str = "org.example.App";
const OTHER_APPS: &[&str] = &["org.example.Ap", "org.example.App.x", "org.example.Other"];

/// [feature glib] The input's first NUL-separated part is a command line:
/// `gshell::parse_argv` gives what `g_shell_parse_argv` gives, failures
/// included (an empty line apart from other errors). The other parts are
/// words: quoted with `g_shell_quote` and joined, they parse back to
/// themselves. A portal-style `Exec` line made of them (`flatpak run
/// [OPTIONS] APP [WORDS]`, with a field code inserted) matches the argv of
/// its words for APP only (`shim::exec_matches`), and stops matching when
/// the field code is filled in with a file.
#[cfg(feature = "glib")]
pub fn gshell_glib(data: &[u8]) {
    let mut parts = data.split(|b| *b == 0);
    let line = parts.next().unwrap_or_default();
    if let Ok(s) = std::str::from_utf8(line) {
        match (flatnix::gshell::parse_argv(s), glib_ffi::shell_parse_argv(line)) {
            (Ok(mine), Ok(theirs)) => {
                let mine: Vec<&[u8]> = mine.iter().map(|w| w.as_bytes()).collect();
                assert_eq!(mine, theirs, "{:?}", s);
            }
            (Err(e), Err(code)) => assert_eq!(
                e.starts_with("text was empty"),
                code == glib_ffi::SHELL_ERROR_EMPTY_STRING,
                "{:?}: {} / GShellError {}",
                s,
                e,
                code
            ),
            (mine, theirs) => panic!("{:?}: {:?} / GLib {:?}", s, mine, theirs),
        }
    }
    let words: Vec<String> = parts.filter_map(|w| String::from_utf8(w.to_vec()).ok()).collect();
    if words.is_empty() {
        return;
    }
    let quoted = |ws: &[String]| {
        ws.iter()
            .map(|w| glib_ffi::shell_quote(w))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(
        flatnix::gshell::parse_argv(&quoted(&words)),
        Ok(words.clone()),
        "{:?}",
        words
    );

    // the Exec line: options are the leading words that look like ones
    if words.iter().any(|w| w.contains('\x01')) {
        return;
    }
    let n_opts = words
        .iter()
        .take_while(|w| w.starts_with('-') && !w.contains('%'))
        .count();
    let (opts, app_words) = words.split_at(n_opts);
    let code_at = data.len() % (app_words.len() + 1);
    let code = ["%u", "%f", "%U", "%F"][data.len() % 4];
    let mut tail: Vec<String> = app_words.to_vec();
    tail.insert(code_at, code.to_string());
    let exec_for = |app: &str| {
        let mut w: Vec<String> = vec!["flatpak".into(), "run".into()];
        w.extend(opts.iter().cloned());
        w.push(app.into());
        w.extend(tail.iter().cloned());
        quoted(&w)
    };
    let argv_for = |app: &str, tail: &[String]| -> Vec<OsString> {
        let mut a: Vec<OsString> = vec!["run".into()];
        a.extend(opts.iter().map(OsString::from));
        a.push(app.into());
        a.extend(tail.iter().map(OsString::from));
        a
    };
    let exec = exec_for(EXEC_APP);
    // the words themselves; the field code as nothing, or as an empty word
    let mut dropped = tail.clone();
    dropped.remove(code_at);
    let mut empty = tail.clone();
    empty[code_at] = String::new();
    for t in [&tail, &dropped, &empty] {
        assert!(
            shim::exec_matches(&exec, EXEC_APP, &argv_for(EXEC_APP, t)),
            "{:?} {:?}",
            exec,
            t
        );
    }
    let mut filled = tail.clone();
    filled[code_at] = "/tmp/\x01filled".into();
    assert!(
        !shim::exec_matches(&exec, EXEC_APP, &argv_for(EXEC_APP, &filled)),
        "{:?} {:?}",
        exec,
        filled
    );
    let argv_app = argv_for(EXEC_APP, &tail);
    for other in OTHER_APPS {
        let argv_other = argv_for(other, &tail);
        for (line, app, argv) in [
            (&exec, *other, &argv_other),
            (&exec, *other, &argv_app),
            (&exec, EXEC_APP, &argv_other),
            (&exec_for(other), EXEC_APP, &argv_app),
        ] {
            assert!(
                !shim::exec_matches(line, app, argv),
                "{:?} for {} with {:?}",
                line,
                app,
                argv
            );
        }
    }
}

// ---------------------------------------------------------------- D-Bus

/// Bytes from the bus: no panic; a parsed body matches its signature.
pub fn dbus_message(data: &[u8]) {
    let Ok(Some((m, total, _))) = dbus::parse_message(data) else {
        return;
    };
    assert!(total <= data.len());
    let sig: String = m.body.iter().map(|v| v.signature()).collect();
    assert_eq!(sig, m.signature);
}

/// A D-Bus type (no empty structs; dict entries only in arrays).
#[derive(Debug, Clone)]
enum Ty {
    Basic(u8),
    Array(Box<Ty>),
    Dict(u8, Box<Ty>),
    Struct(Vec<Ty>),
    Variant,
}

const BASIC: &[u8] = b"ybnqiuxtdsogh";

impl Ty {
    fn sig(&self) -> String {
        match self {
            Ty::Basic(c) => (*c as char).to_string(),
            Ty::Array(t) => format!("a{}", t.sig()),
            Ty::Dict(k, v) => format!("a{{{}{}}}", *k as char, v.sig()),
            Ty::Struct(v) => format!("({})", v.iter().map(Ty::sig).collect::<String>()),
            Ty::Variant => "v".into(),
        }
    }

    fn gen(u: &mut Unstructured, depth: u32) -> AResult<Ty> {
        let max = if depth >= 4 { 0 } else { 4 };
        Ok(match u.int_in_range(0..=max)? {
            0 => Ty::Basic(BASIC[u.choose_index(BASIC.len())?]),
            1 => Ty::Array(Box::new(Ty::gen(u, depth + 1)?)),
            2 => Ty::Dict(BASIC[u.choose_index(BASIC.len())?], Box::new(Ty::gen(u, depth + 1)?)),
            3 => {
                let n = u.int_in_range(1..=3)?;
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(Ty::gen(u, depth + 1)?);
                }
                Ty::Struct(v)
            }
            _ => Ty::Variant,
        })
    }
}

fn gen_sig(u: &mut Unstructured) -> AResult<String> {
    let mut s = String::new();
    for _ in 0..u.int_in_range(0..=3)? {
        s.push_str(&Ty::gen(u, 2)?.sig());
    }
    Ok(s)
}

fn gen_value(u: &mut Unstructured, t: &Ty, depth: u32) -> AResult<Value> {
    Ok(match t {
        Ty::Basic(c) => match c {
            b'y' => Value::Byte(u.arbitrary()?),
            b'b' => Value::Bool(u.arbitrary()?),
            b'n' => Value::I16(u.arbitrary()?),
            b'q' => Value::U16(u.arbitrary()?),
            b'i' => Value::I32(u.arbitrary()?),
            b'u' => Value::U32(u.arbitrary()?),
            b'x' => Value::I64(u.arbitrary()?),
            b't' => Value::U64(u.arbitrary()?),
            b'd' => Value::Double(u.arbitrary()?),
            b's' => Value::Str(String::arbitrary(u)?.replace('\0', "")),
            b'o' => Value::Path(String::arbitrary(u)?.replace('\0', "")),
            b'g' => Value::Sig(gen_sig(u)?),
            _ => Value::Fd(u.arbitrary()?),
        },
        Ty::Array(e) => {
            let mut items = Vec::new();
            for _ in 0..u.int_in_range(0..=3)? {
                items.push(gen_value(u, e, depth + 1)?);
            }
            Value::Array(e.sig(), items)
        }
        Ty::Dict(k, v) => {
            let mut items = Vec::new();
            for _ in 0..u.int_in_range(0..=3)? {
                let kv = gen_value(u, &Ty::Basic(*k), depth + 1)?;
                let vv = gen_value(u, v, depth + 1)?;
                items.push(Value::DictEntry(Box::new(kv), Box::new(vv)));
            }
            Value::Array(format!("{{{}{}}}", *k as char, v.sig()), items)
        }
        Ty::Struct(ts) => {
            let mut items = Vec::new();
            for t in ts {
                items.push(gen_value(u, t, depth + 1)?);
            }
            Value::Struct(items)
        }
        Ty::Variant => {
            let inner = if depth >= 6 {
                Ty::Basic(b'u')
            } else {
                Ty::gen(u, depth + 1)?
            };
            Value::Variant(Box::new(gen_value(u, &inner, depth + 1)?))
        }
    })
}

#[derive(Debug)]
pub struct DbusCall {
    serial: u32,
    dest: Option<String>,
    path: String,
    iface: Option<String>,
    member: String,
    body: Vec<Value>,
    nfds: u32,
}

impl<'a> Arbitrary<'a> for DbusCall {
    fn arbitrary(u: &mut Unstructured<'a>) -> AResult<Self> {
        let s = |u: &mut Unstructured<'a>| -> AResult<String> { Ok(String::arbitrary(u)?.replace('\0', "")) };
        let mut body = Vec::new();
        for _ in 0..u.int_in_range(0..=4)? {
            let t = Ty::gen(u, 0)?;
            body.push(gen_value(u, &t, 0)?);
        }
        Ok(DbusCall {
            serial: u.arbitrary()?,
            dest: if u.arbitrary()? { Some(s(u)?) } else { None },
            path: s(u)?,
            iface: if u.arbitrary()? { Some(s(u)?) } else { None },
            member: s(u)?,
            body,
            nfds: u.int_in_range(0..=3)?,
        })
    }
}

/// What `marshal_call` writes, `parse_message` reads back.
pub fn dbus_roundtrip(c: DbusCall) {
    let Ok(data) = dbus::marshal_call(
        c.serial,
        c.dest.as_deref(),
        &c.path,
        c.iface.as_deref(),
        &c.member,
        &c.body,
        c.nfds,
    ) else {
        return;
    };
    let (m, total, nfds) = dbus::parse_message(&data)
        .unwrap_or_else(|e| panic!("{}: {:?}", e, c))
        .expect("complete message");
    assert_eq!(total, data.len());
    assert_eq!(nfds, c.nfds);
    assert_eq!(m.msg_type, dbus::METHOD_CALL);
    assert_eq!(m.serial, c.serial);
    assert_eq!(m.path.as_deref(), Some(c.path.as_str()));
    assert_eq!(m.interface, c.iface);
    assert_eq!(m.member.as_deref(), Some(c.member.as_str()));
    assert_eq!(m.destination, c.dest);
    // Debug: NaN compares equal to itself, -0.0 differs from 0.0
    assert_eq!(format!("{:?}", m.body), format!("{:?}", c.body));
}

/// A bus address: no panic, and a `unix:path=` with every byte
/// %-escaped gives the bytes back.
pub fn dbus_address(data: &[u8]) {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = dbus::parse_address(s);
        // most inputs miss the prefix: give it
        let _ = dbus::parse_address(&format!("unix:path={}", s));
    }
    if data.is_empty() {
        return;
    }
    let esc: String = data.iter().map(|b| format!("%{:02x}", b)).collect();
    assert_eq!(
        dbus::parse_address(&format!("unix:path={}", esc)),
        Some((false, data.to_vec()))
    );
}

// ---------------------------------------------------------------- spawn

/// flatpak-portal's `flatpak run` argv, the --env-fd block and a
/// mountinfo: no panic, and a parsed request keeps the payload verbatim.
pub fn spawn_request(args: Vec<Vec<u8>>, block: &[u8]) {
    let _ = flatnix::spawn::route(true, &args);
    if let Ok(r) = flatnix::spawn::request::parse(&args) {
        assert!(args.ends_with(&r.args), "{:?} {:?}", args, r.args);
    }
    let _ = flatnix::spawn::envfd::parse_block(block);
    let _ = flatnix::spawn::expose::parse_mountinfo(block);
}

// ---------------------------------------------------------------- dconf

/// A dconf database (GVDB file, any bytes) as the user's and as a system
/// database: walking every directory, value and lock of it neither
/// panics nor exceeds the reader's limits, and every value read
/// serialises back to a value equal to it (normal form).
pub fn gvdb(data: &[u8]) {
    use flatnix::dconf::{self, Engine, Read, Source};
    use flatnix::gvariant;
    if let Some(db) = flatnix::gvdb::Gvdb::new(data.to_vec()) {
        let root = db.root();
        for name in db.names(&root).unwrap_or_default() {
            if let Some((ty, v)) = db.get_value(&root, &name) {
                let bytes = gvariant::serialise(&ty, &v, false);
                assert_eq!(gvariant::from_data(&ty, &bytes, false).as_ref(), Some(&v), "{:?}", name);
                let _ = gvariant::print(&ty, &v, true);
            }
        }
    }
    let e = Engine {
        sources: vec![
            Source::new(true, Some(data.to_vec())),
            Source::new(false, Some(data.to_vec())),
        ],
    };
    let _ = e.read("/a/b", Read::Default);
    let _ = dconf::data_for_app(&e, "a", &["/".to_string(), "/a/b".to_string()], Some("/a/"));
}

/// [feature glib] A type string (up to the first NUL) and data: the type
/// parser accepts exactly GLib's valid definite types, and the data reads
/// here exactly when GLib calls it normal form and serialises the value to
/// the same bytes, printed as `g_variant_print(v, TRUE)` prints it, in
/// both byte orders' encodings.
#[cfg(feature = "glib")]
pub fn gvariant_glib(data: &[u8]) {
    use flatnix::gvariant::{self, Type};
    let Some(nul) = data.iter().position(|&b| b == 0) else {
        return;
    };
    let Ok(t) = std::str::from_utf8(&data[..nul]) else {
        return;
    };
    let body = &data[nul + 1..];
    let ty = Type::parse(t);
    assert_eq!(ty.is_some(), glib_ffi::variant_type_is_definite(t), "type {:?}", t);
    let Some(ty) = ty else { return };
    assert_eq!(ty.type_string(), t);
    let mine = gvariant::from_data(&ty, body, cfg!(target_endian = "big"));
    let glib = glib_ffi::variant_normal_print(t, body);
    // GLib's check also passes a few byte strings its serialiser never
    // writes (an empty tuple whose framing offset is missing): this reader
    // refuses those
    let printed = glib.and_then(|(canonical, printed)| canonical.then_some(printed));
    assert_eq!(mine.is_some(), printed.is_some(), "normal form of {} {:?}", t, body);
    if let (Some(v), Some(printed)) = (mine, printed) {
        assert_eq!(gvariant::print(&ty, &v, true), printed, "print of {} {:?}", t, body);
        // the other byte order's encoding of the same value reads back to it
        let other = !cfg!(target_endian = "big");
        let swapped = gvariant::serialise(&ty, &v, other);
        assert_eq!(gvariant::from_data(&ty, &swapped, other), Some(v));
    }
}

// ---------------------------------------------------------------- audit

/// The D-Bus proxy's log as audit mode reads it (any bytes, in any
/// chunks): no panic; every recorded name is a valid bus name and the
/// entries stay within their cap; a name withheld from the report is
/// never printed as a permission line.
pub fn audit_log(data: &[u8]) {
    use flatnix::run::audit::{report, withheld, Lines, Recorder, Refusal, MAX_ENTRIES};
    let mut rec = Recorder::default();
    let mut lines = Lines::default();
    // the first byte picks the chunk size, as reads split the pipe
    let (step, rest) = match data.split_first() {
        Some((b, r)) => (usize::from(*b % 64) + 1, r),
        None => return,
    };
    for c in rest.chunks(step) {
        lines.feed(c, &mut |l| {
            assert!(l.len() <= flatnix::run::audit::MAX_LINE);
            rec.line(l)
        });
    }
    assert!(rec.entries().len() <= MAX_ENTRIES);
    let rep = report("org.example.App", &rec);
    for r in rec.entries().keys() {
        let name = match r {
            Refusal::Talk(n) | Refusal::Own(n) => n,
            Refusal::Filtered { name, .. } => name,
        };
        assert!(flatnix::context::verify_dbus_name(name), "{:?}", name);
        assert!(!name.ends_with(".*"));
        if withheld(name).is_some() {
            assert!(!rep.contains(&format!("-name={}\"", name)), "{}", rep);
        }
    }
    // nothing from the log reaches the report but validated names and
    // methods: no control characters
    assert!(!rep.bytes().any(|b| b < 0x20 && b != b'\n'), "{:?}", rep);
}

// ---------------------------------------------------------------- x11

/// An Xauthority file (any bytes) and `$DISPLAY` (the same bytes as text):
/// no panic; the entries read write back to the bytes they were read from;
/// a parsed display names its number and host as they appear in the value;
/// and no cookie is passed on for another host than the display's.
pub fn x11(data: &[u8]) {
    use flatnix::run::x11::{self, FAMILY_INTERNET6, FAMILY_LOCAL, FAMILY_WILD};
    use flatnix::run::x11tcp;

    let entries = x11::parse_xauthority(data);
    let mut out = Vec::new();
    for e in &entries {
        x11::write_xauth_entry(e, &mut out);
    }
    assert!(data.starts_with(&out), "entries do not write back to their bytes");
    assert_eq!(x11::parse_xauthority(&out), entries);

    let display = String::from_utf8_lossy(data);
    let nodename = "host";
    let _ = x11tcp::local_tcp_display(Some(&display), nodename);
    let Ok(pd) = x11::parse_display(&display) else {
        assert_eq!(x11tcp::local_tcp_display(Some(&display), nodename), None);
        return;
    };
    assert!(
        !pd.display_nr.is_empty() && pd.display_nr.bytes().all(|c| c.is_ascii_digit()),
        "{:?}",
        pd
    );
    assert!(display.contains(&format!(":{}", pd.display_nr)), "{:?}", pd);
    match pd.family {
        FAMILY_LOCAL => {
            assert_eq!(pd.x11_socket, Some(format!("/tmp/.X11-unix/X{}", pd.display_nr)));
            assert_eq!(pd.remote_host, None);
            assert_eq!(x11tcp::local_tcp_display(Some(&display), nodename), None);
        }
        FAMILY_INTERNET6 => {
            let h = pd.remote_host.as_deref().expect("an IPv6 display has a host");
            assert!(display.starts_with(&format!("[{}]:{}", h, pd.display_nr)), "{:?}", pd);
        }
        FAMILY_WILD => {
            let h = pd.remote_host.as_deref().expect("a TCP display has a host");
            assert!(display.starts_with(&format!("{}:{}", h, pd.display_nr)), "{:?}", pd);
        }
        f => panic!("family {}", f),
    }
    if let Some(n) = x11tcp::local_tcp_display(Some(&display), nodename) {
        assert!(n <= x11tcp::display_of(*x11tcp::X11_TCP_PORTS.end()));
        assert_eq!(n.to_string().parse::<u64>(), pd.display_nr.parse::<u64>());
    }

    // flatpak_run_add_x11_args: which cookies go into the sandbox
    let remote = pd.remote_host.as_deref();
    for xa in &entries {
        if !x11::should_propagate(xa, pd.family, remote, nodename, &pd.display_nr, None) {
            continue;
        }
        if !xa.number.is_empty() {
            assert_eq!(xa.number, pd.display_nr.as_bytes(), "a cookie for another display");
        }
        if xa.family == FAMILY_LOCAL {
            assert_eq!(xa.address, nodename.as_bytes(), "a local cookie of another host");
        } else if xa.family != FAMILY_WILD {
            assert_eq!(
                Some(xa.address.as_slice()),
                remote.map(str::as_bytes),
                "a cookie of another host"
            );
        }
    }
}

/// A `/proc/net/tcp{,6}` row as the kernel prints it (`%08X` per host-order
/// 32-bit word of the address, `%04X` for the port, then the state).
pub fn proc_net_tcp_row(a: &std::net::SocketAddr) -> String {
    let words: Vec<u8> = match a.ip() {
        std::net::IpAddr::V4(v4) => v4.octets().to_vec(),
        std::net::IpAddr::V6(v6) => v6.octets().to_vec(),
    };
    let ip: String = words
        .chunks(4)
        .map(|w| format!("{:08X}", u32::from_ne_bytes([w[0], w[1], w[2], w[3]])))
        .collect();
    format!(
        "   0: {}:{:04X} 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000 0 1 1 0 100 0 0 10 0",
        ip,
        a.port()
    )
}

/// A `/proc/net/tcp` or `tcp6` table (any text): every listener found is
/// on an X11 port, at most one per row, and a listener printed back as a
/// row reads back as itself.
pub fn x11_tcp(data: &[u8]) {
    use flatnix::run::x11tcp;
    let Ok(table) = std::str::from_utf8(data) else { return };
    let found = x11tcp::listeners(table);
    assert!(found.len() <= table.lines().count().saturating_sub(1));
    for a in &found {
        assert!(x11tcp::X11_TCP_PORTS.contains(&a.port()), "{}", a);
        let row = proc_net_tcp_row(a);
        assert_eq!(x11tcp::listeners(&format!("header\n{}\n", row)), vec![*a], "{}", row);
    }
}

// ---------------------------------------------------------------- pulse

/// `PULSE_SERVER` (any text), as flatpak_run_parse_pulse_server reads it:
/// the first space-separated server (after a `{machine}` prefix) that is a
/// unix socket or a TCP address decides; nothing else does.
pub fn pulse_server(data: &[u8]) {
    let Ok(value) = std::str::from_utf8(data) else { return };
    let got = flatnix::run::sockets::parse_pulse_server(value);
    let mut want = (None, false);
    for w in value.split(' ') {
        let w = match w.strip_prefix('{') {
            Some(r) => match r.split_once('}') {
                Some((_, rest)) => rest,
                None => continue,
            },
            None => w,
        };
        if let Some(p) = w.strip_prefix("unix:") {
            want = (Some(p.to_string()), false);
            break;
        }
        if w.starts_with('/') {
            want = (Some(w.to_string()), false);
            break;
        }
        if w.starts_with("tcp:") {
            want = (None, true);
            break;
        }
    }
    assert_eq!(got, want, "{:?}", value);
    if let Some(s) = &got.0 {
        assert!(!s.contains(' '), "{:?}", s);
    }
}

// ---------------------------------------------------------------- qt

/// A Qt plugin binary (any bytes): no panic and bounded work; the metadata
/// read is of a Qt major version host theming handles, with lower-case
/// keys; every qtbase path found is in the bytes, and is a qtbase store
/// path with a version.
pub fn qt_plugin(data: &[u8]) {
    use flatnix::run::qttheme;
    if let Some(m) = qttheme::parse_plugin_meta(data) {
        assert!((5..=7).contains(&m.major), "{:?}", m);
        for k in &m.keys {
            assert_eq!(*k, k.to_lowercase(), "{:?}", m);
        }
    }
    let store = "/nix/store";
    for p in qttheme::linked_qtbase(data, store) {
        assert!(p.starts_with("/nix/store/"), "{}", p);
        assert!(
            data.windows(p.len()).any(|w| w == p.as_bytes()),
            "{} is not in the binary",
            p
        );
        assert!(qttheme::qtbase_version(&p).is_some(), "{}", p);
    }
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = qttheme::qtbase_version(s);
    }
}

/// A Qt plugin's configuration file (any text): `ini_values` gives short,
/// non-empty one-line values; `rewrite_conf_paths` keeps the lines, changes
/// nothing when nothing moves, and moves only absolute paths below the
/// host directory (and those `resolve` maps).
pub fn qt_conf(data: &[u8]) {
    use flatnix::run::qttheme;
    let Ok(text) = std::str::from_utf8(data) else { return };
    for v in qttheme::ini_values(text) {
        assert!(!v.is_empty() && v.len() <= 256, "{:?}", v);
        assert!(!v.contains('\n'), "{:?}", v);
    }
    // a directory onto itself and no resolver: nothing changes
    let same = qttheme::rewrite_conf_paths(text, "/h", "/h", &mut |_| None);
    assert!(same.is_none() || same.as_deref() == Some(text), "{:?}", same);
    // below /h moves to /s; anything resolve is asked about stays
    let mut asked = Vec::new();
    let moved = qttheme::rewrite_conf_paths(text, "/h", "/s", &mut |p| {
        asked.push(p.to_string());
        None
    });
    for p in &asked {
        assert!(p.starts_with('/'), "{:?}", p);
    }
    let Some(moved) = moved else { return };
    assert_ne!(moved, text);
    assert_eq!(moved.matches('\n').count(), text.matches('\n').count());
    // moving back restores the text where /s was not there before
    if !text.contains("/s") {
        let back = qttheme::rewrite_conf_paths(&moved, "/s", "/h", &mut |_| None);
        assert_eq!(back.as_deref(), Some(text), "{:?}", moved);
    }
}

// ---------------------------------------------------------------- permdiff

/// Two permissions manifests (`[old, new]` as JSON; anything else is
/// compared with itself): a manifest has no changes against itself; the
/// report and its JSON form do not panic; store-path normalisation is
/// idempotent; and comparing the other way round swaps added and removed
/// apps, and widened and narrowed ones (an app with a change of unknown
/// direction is widened both ways).
pub fn permdiff(data: &[u8]) {
    use flatnix::permdiff as pd;
    if let Ok(s) = std::str::from_utf8(data) {
        let n = pd::normalize_store_paths(s);
        assert_eq!(pd::normalize_store_paths(&n), n);
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(data) else {
        return;
    };
    let (a, b) = match v.as_array().map(Vec::as_slice) {
        Some([a, b]) => (a.clone(), b.clone()),
        _ => (v.clone(), v.clone()),
    };
    for m in [&a, &b] {
        assert!(pd::diff(m, m).is_empty(), "{} differs from itself", m);
    }
    let fwd = pd::diff(&a, &b);
    let _ = pd::format(&fwd);
    let _ = pd::to_json(&fwd);
    if data.windows(b"eolRebasedFrom".len()).any(|w| w == b"eolRebasedFrom") {
        return; // a rename is one-way
    }
    let back = pd::diff(&b, &a);
    let unknown = |x: &pd::AppDiff| x.changes.iter().any(|c| c.dir == pd::Dir::Unknown);
    let mirrored = |x: &pd::AppDiff, y: &pd::AppDiff| {
        if unknown(x) || unknown(y) {
            x.widened() && y.widened()
        } else {
            x.widened() == y.narrowed() && x.narrowed() == y.widened()
        }
    };
    // An app ID change of one package (`id_changed`) pairs the two keys in
    // one record under the new key; the other way round it is the reverse
    // change, when the pairing holds that way too (the `unsandboxed` list
    // is the new manifest's). Both directions agree on its widening, and
    // the keys it involves are left out of the comparison below.
    let mut paired: BTreeSet<String> = BTreeSet::new();
    for (d, other) in [(&fwd, &back), (&back, &fwd)] {
        for x in d.iter().filter(|x| x.id_changed) {
            let from = x.renamed_from.clone().expect("an ID change names the old key");
            if let Some(y) = other
                .iter()
                .find(|y| y.id_changed && y.key == from && y.renamed_from.as_deref() == Some(x.key.as_str()))
            {
                assert!(mirrored(x, y), "{}: {:?} / {:?}", x.key, x.changes, y.changes);
            }
            paired.insert(from);
            paired.insert(x.key.clone());
        }
    }
    let by_key = |d: &[pd::AppDiff]| -> BTreeMap<String, pd::AppDiff> {
        d.iter()
            .filter(|x| !paired.contains(&x.key))
            .map(|x| (x.key.clone(), x.clone()))
            .collect()
    };
    let (f, r) = (by_key(&fwd), by_key(&back));
    assert_eq!(f.keys().collect::<Vec<_>>(), r.keys().collect::<Vec<_>>());
    for (k, x) in &f {
        let y = &r[k];
        match x.kind {
            // the other way, a removed app is unsandboxed when its package
            // is in the other manifest's `unsandboxed` list
            pd::Kind::Added => assert!(matches!(y.kind, pd::Kind::Removed | pd::Kind::Unsandboxed), "{}", k),
            pd::Kind::Removed | pd::Kind::Unsandboxed => assert_eq!(y.kind, pd::Kind::Added, "{}", k),
            pd::Kind::Changed => {
                assert_eq!(y.kind, pd::Kind::Changed, "{}", k);
                assert!(mirrored(x, y), "{}: {:?} / {:?}", k, x.changes, y.changes);
            }
        }
    }
}
