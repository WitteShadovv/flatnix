# Fuzzing the launcher's parsers

These are [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) (libFuzzer)
targets for the parsers in `launcher/` that read data from files, the bus
or other programs. Each target checks properties, not only the absence of
panics: round trips (what a writer writes, its reader reads back),
agreement with GLib, and invariants of the parsed result.

```sh
just fuzz 60                        # every target for 60 s each (from the dev shell)
just fuzz 600 metadata finish_args  # some targets for 10 min each
nix develop .#fuzz -c launcher/fuzz/run.sh 60   # the same without just
just seccomp-sanitizers             # the seccomp generator under ASan and UBSan
```

`nix develop .#fuzz` (`nix/fuzzshell.nix`) provides cargo-fuzz, GLib, and
the dev shell's stable Rust with `RUSTC_BOOTSTRAP=1`, because cargo-fuzz
instruments with flags that only nightly accepts. The targets run without
a sanitizer (`-s none`): they are safe Rust, and the stable compiler ships
no sanitizer runtimes.

`run.sh` runs one target at a time, in one process, with at most 1 GiB of
memory (`-rss_limit_mb=1024`), starting from the committed seeds in
`seeds/<target>` (and `docs/examples` for `profile`). The corpus grows in
`corpus/<target>`. Crashes go to `artifacts/<target>/` and are printed
base64-encoded. Both directories are untracked.

Every pull request runs each target's properties over its seeds on stable
Rust, without libFuzzer: `tests/replay.rs`, in `just unit-launcher`
(`cargo test --manifest-path launcher/fuzz/Cargo.toml --features glib`).
It also compares the launcher's path character check with libglib's
`g_unichar_isgraph()` for every code point. `just rs-lint` builds every
target. A seed is a target's raw input: text for the parsers of text,
bytes for the others (`shim_argv` and `gshell_glib` take NUL-separated
words, `gvariant_glib` a type string, a NUL and the data), and `arbitrary`'s encoding for the typed targets. A crash's input
belongs in `seeds/<target>` once it is fixed.

The weekly workflow `.github/workflows/fuzz.yml` runs every target for 3
minutes, one job per target, and `seccomp-sanitizers`. Each target's corpus
is cached from run to run. A crash fails the target's job; the log has the
input, and the artifact `fuzz-crashes-<target>` has the file.

## Targets

| Target | Parser | Properties |
|---|---|---|
| `keyfile` | `KeyFile::parse` (any text) | no panic; `to_data` parses back to the same groups, keys and values |
| `keyfile_roundtrip` | the typed setters, `to_data`, the getters | values read back, except what GLib's format cannot carry (a leading form feed); escaping is GLib's byte for byte (`src/glib.rs`, a port of `gkeyfile.c`); names GLib refuses are not written |
| `keyfile_glib` | `KeyFile::parse` and the getters, against libglib | a file that `g_key_file_load_from_data` loads has the same groups, keys and `get_string`/`get_string_list` results, failures included |
| `keyfile_write_glib` | the setters and `to_data`, against libglib | the output is `g_key_file_to_data`'s, byte for byte |
| `overrides_glib` | `overrides::check_keyfile_syntax` and `load_layer` (override files), against libglib | the check accepts exactly what `g_key_file_load_from_data` loads (Flatpak fails `flatpak run` on the rest), except non-ASCII locale tags, which it refuses; a loaded layer survives the context round trips |
| `metadata` | `Context::load_metadata` (override files, metadata) | the context survives `to_args` and back to finish-args, unflattened and flattened (`/.flatpak-info`) metadata, the profile form, and merging into an empty context or into itself |
| `finish_args` | `parse_finish_args` (mostly well-formed options) | the same round trips |
| `filesystem` | `parse_filesystem` | the result is normalised (no `..`, `//`, `/`); `unparse_filesystem_flags` parses back to it |
| `profile` | `Profile::from_json` (seeded with `docs/examples`) | a valid profile serialises back to itself; its permissions survive the round trips |
| `shim_argv` | `shim::classify`, `parse_run_options`, `flatnix_run_argv` (a `flatpak` argv, any bytes) | a `run` names a valid app ID right before the app's arguments, which are the argv's tail; flatnix-run's argv is `--profile P --`, the command, then the app's arguments untouched |
| `gshell_glib` | `gshell::parse_argv` and `shim::exec_matches`, against libglib | `g_shell_parse_argv`'s words or failure; words quoted with `g_shell_quote` parse back; a portal-style `Exec` line matches its own argv for its app only, and not with a field code filled in |
| `dbus_message` | `dbus::parse_message` (bytes from the bus) | no panic, bounded recursion; the body matches its signature |
| `dbus_roundtrip` | `dbus::marshal_call`, then `parse_message` | typed values of every D-Bus type (nested, variants) read back |
| `dbus_address` | `dbus::parse_address` | no panic; a fully %-escaped `unix:path=` gives its bytes back |
| `spawn_request` | Spawn's `request::parse`, `envfd::parse_block`, `expose::parse_mountinfo` | no panic; the payload argv is kept verbatim |
| `gvdb` | `gvdb::Gvdb` and `dconf::data_for_app` (a dconf database, any bytes) | no panic, within the reader's limits; every value read serialises back to itself |
| `gvariant_glib` | `gvariant::Type::parse`, `from_data`, `print` (a type string, NUL, data), against libglib | the types GLib calls valid and definite; data reads exactly when GLib calls it normal form and serialises the value to the same bytes; printed as `g_variant_print(v, TRUE)`; the other byte order's encoding reads back |

`keyfile_glib`, `keyfile_write_glib`, `overrides_glib`, `gshell_glib`
and `gvariant_glib` need the feature `glib` (libglib-2.0 through pkg-config), which `run.sh`
and `just unit-launcher` turn on. The other targets build anywhere.

## Bugs the targets found

These were found by running the targets, or while writing them and then
confirmed by them. Each bug has a regression test next to the code that
fixes it, marked with the target that covers it.

`keyfile.rs`:

- A list element ending in a backslash swallowed the next separator.
- `\;` was read as `;` outside lists.
- Unknown escapes were kept instead of failing as in GLib.
- Tabs were always escaped; GLib escapes them only at the start.
- Unicode spaces were stripped around keys and values.
- The writer wrote group and key names that GLib refuses (an empty key, a
  locale suffix GLib does not take), and names with a newline, which added
  lines to the file. An environment variable name ends up as a key of
  `/.flatpak-info`.

`context`:

- `load_metadata` read a list that GLib cannot interpret leniently; Flatpak
  fails the load.
- Environment variable and `--add-policy` names that `/.flatpak-info`
  cannot hold were accepted. They are now refused by finish-args and
  profiles and dropped from metadata, also in the Python builder.
- A hidden path ending in `-reset` was written as `path:reset`, which does
  not parse.
- Merging a permission whose bare name repeats after a conditional failed
  an assertion, also in the Python builder.
- An unknown permission name with a leading form feed (from metadata)
  sorted first and read back from `/.flatpak-info` as a real one
  (`\x0cx11` as `x11`). Entries with control characters are now dropped on
  load.

`overrides.rs`:

- The override syntax check accepted a locale suffix with combining marks
  that GLib refuses (`k[U+1924]=1`), so flatnix applied a file that makes
  `flatpak run` fail. Locale tags are now ASCII only.
- It dropped a `\r` at the end of a last line without a newline, which
  GLib keeps (`[A] \r` is no group header there).

`util.rs` (`tests/replay.rs`, every code point against libglib):

- The path character check refused only control characters. Flatpak
  refuses every character for which `g_unichar_isgraph()` is false but the
  space: also format characters (soft hyphen, zero-width and bidirectional
  controls), other space separators (no-break, ideographic) and unassigned
  code points. The check now uses a table generated from GLib
  (`scripts/gen-unichar-graph`), as does the Python builder's.

`gvariant.rs` (`gvariant_glib`):

- GLib's normal-form check passes a few byte strings that its serialiser
  never writes, such as an array of tuples `((aq)aq)` whose empty
  elements lack their framing offset. The reader refuses them: it takes
  only the bytes GLib would write for the value
  (`seeds/gvariant_glib/empty-tuple-without-offset`).
- A variant whose child type is nested 129 levels deep (the type
  scanner's limit) passes GLib's depth test, which subtracts without
  sign; the reader first refused it, and now tests as GLib does. The
  value's own nesting still stops at 128 levels
  (`seeds/gvariant_glib/variant-of-deepest-maybe`).

`gshell.rs` (`gshell_glib`):

- A `#` that starts a comment as the line's last character failed the line
  with a quoting error; GLib fails it as empty. Both refuse it; the error
  now matches.

`dbus.rs` (all found while writing the targets):

- Nested variants recursed without bound (stack overflow).
- An array of empty structs never ended.
- A multibyte character after `%` in a bus address panicked.
- A signature over 255 bytes was written with a truncated length.

Known limits that are not bugs: GLib's key-file format cannot carry a
string that starts with a form feed (the reader drops leading blanks and
there is no escape for it), nor a permission named `if`. Flatpak has the
same limits, and the targets account for them.

## Adding a target

1. Put the check in `src/lib.rs` (a `pub fn` that panics when a property
   fails) and a two-line target in `fuzz_targets/`. Add a `[[bin]]` to
   `Cargo.toml`.
2. Run it: `just fuzz 600 <target>`.
3. For every crash: fix the parser, add a unit test with the input next to
   the fix, and run the target again.
