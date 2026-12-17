# Fuzzing the launcher's parsers

[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) (libFuzzer) targets
for the parsers of `launcher/` that read data from files, the bus or other
programs. Each target checks properties, not just "no panic": round trips
(what a writer writes, its reader reads back), agreement with GLib, and
invariants of the parsed result.

```sh
just fuzz 60                        # every target for 60 s each (from the dev shell)
just fuzz 600 metadata finish_args  # some targets for 10 min each
nix develop .#fuzz -c launcher/fuzz/run.sh 60   # the same without just
just seccomp-sanitizers             # the seccomp generator under ASan/UBSan
```

`nix develop .#fuzz` (nix/fuzzshell.nix) has cargo-fuzz, the dev shell's
stable Rust with `RUSTC_BOOTSTRAP=1` (cargo-fuzz instruments with flags only
nightly accepts) and GLib. The targets run without a sanitizer (`-s none`):
they are safe Rust, and the stable compiler ships no sanitizer runtimes.
`run.sh` runs one target at a time, one process, at most 1 GiB
(`-rss_limit_mb=1024`). The corpus grows in `corpus/<target>`, crashes go to
`artifacts/<target>/` (both untracked) and are printed base64-encoded.

The weekly workflow `.github/workflows/fuzz.yml` runs every target for
3 minutes and `seccomp-sanitizers`; a crash fails it, and the log has the
input.

## Targets

| target | parser | properties |
|---|---|---|
| `keyfile` | `KeyFile::parse` (any text) | no panic; `to_data` parses back to the same groups, keys and values |
| `keyfile_roundtrip` | the typed setters, `to_data`, the getters | values read back (but for what GLib's format cannot carry: a leading form feed); escaping is GLib's byte for byte (`src/glib.rs`, a port of gkeyfile.c); names GLib refuses are not written |
| `keyfile_glib` | `KeyFile::parse` and the getters, against libglib | a file `g_key_file_load_from_data` loads has the same groups, keys and `get_string`/`get_string_list` results, failures included |
| `keyfile_write_glib` | the setters and `to_data`, against libglib | the output is `g_key_file_to_data`'s, byte for byte |
| `overrides_glib` | `overrides::check_keyfile_syntax` and `load_layer` (override files), against libglib | the check accepts exactly what `g_key_file_load_from_data` loads (Flatpak fails `flatpak run` on the rest), but non-ASCII locale tags, refused here; a loaded layer survives the context round trips |
| `metadata` | `Context::load_metadata` (override files, metadata) | the context survives `to_args` → finish-args, unflattened and flattened (`/.flatpak-info`) metadata, the profile form, and merging into an empty context or itself |
| `finish_args` | `parse_finish_args` (mostly well-formed options) | the same round trips |
| `filesystem` | `parse_filesystem` | the result is normalised (no `..`, `//`, `/`); `unparse_filesystem_flags` parses back to it |
| `profile` | `Profile::from_json` (seeded with docs/examples) | a valid profile serialises back to itself; its permissions survive the round trips |
| `shim_argv` | `shim::classify` and `parse_run_options` (`flatpak run …` argv) | a valid app ID; the app's arguments are the argv's tail and reach flatnix-run only after `--` |
| `dbus_message` | `dbus::parse_message` (bytes from the bus) | no panic, bounded recursion; the body matches its signature |
| `dbus_roundtrip` | `dbus::marshal_call` then `parse_message` | typed values of every D-Bus type (nested, variants) read back |
| `dbus_address` | `dbus::parse_address` | no panic; a fully %-escaped `unix:path=` gives its bytes back |
| `spawn_request` | Spawn's `request::parse`, `envfd::parse_block`, `expose::parse_mountinfo` | no panic; the payload argv is kept verbatim |

`keyfile_glib`, `keyfile_write_glib` and `overrides_glib` need feature
`glib` (libglib-2.0 through pkg-config; `run.sh` turns it on). The other
targets build anywhere.

## What the targets found

Found by running the targets, or while writing them and then confirmed by
them. Each bug has a regression test next to the code it fixes (marked
with the target that covers it):

- `keyfile.rs`: a list element ending in a backslash swallowed the next
  separator; `\;` was read as `;` outside lists; unknown escapes were kept
  instead of failing like GLib; tabs were always escaped (GLib escapes them
  only at the start); Unicode spaces were stripped around keys and values;
  the writer wrote group and key names GLib refuses (an empty key, a
  locale suffix GLib does not take), and names with a newline, which added
  lines to the file (an environment variable name ends up as a key of
  `/.flatpak-info`).
- `context`: `load_metadata` read a list GLib cannot interpret leniently
  (Flatpak fails the load); environment variable and `--add-policy` names
  that `/.flatpak-info` cannot hold were accepted (now refused by
  finish-args and profiles, dropped from metadata, also in the Python
  builder); a hidden path ending in `-reset` was written as `path:reset`,
  which does not parse; merging a permission whose bare name repeats after a
  conditional failed an assertion (also in the Python builder); an unknown
  permission name with a leading form feed (from metadata) sorted first
  and read back from `/.flatpak-info` as a real one (`\x0cx11` as `x11`),
  so entries with control characters are dropped on load.
- `overrides.rs`: the override syntax check took a locale suffix with
  combining marks that GLib refuses (`k[U+1924]=1`), so flatnix applied a
  file that makes `flatpak run` fail; locale tags are ASCII now. It also
  dropped a `\r` at the end of a last line without a newline, which GLib
  keeps (`[A] \r` is no group header there).
- `dbus.rs` (all found while writing the targets): nested
  variants recursed without bound (stack overflow), an array of empty
  structs never ended, a multibyte character after `%` in a bus address
  panicked, and a signature over 255 bytes was written with a truncated
  length.

Known limits that are not bugs: GLib's key-file format cannot carry a
string that starts with a form feed (the reader drops leading blanks and
there is no escape for it), nor a permission named `if`; Flatpak has the
same limits. The targets account for them.

## Adding a target

1. Put the check in `src/lib.rs` (a `pub fn` that panics when a property
   fails) and a two-line target in `fuzz_targets/`; add a `[[bin]]` to
   `Cargo.toml`.
2. Run it: `just fuzz 600 <target>`.
3. For every crash: fix the parser, add a unit test with the input next to
   the fix, and run the target again.
