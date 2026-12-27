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
is cached from run to run. A crash fails the target's job. The log has the
input, and the artifact `fuzz-crashes-<target>` has the file.

A pull request that changes `launcher/` also runs every target for 8 seconds
(job `pr` of the same workflow). That takes about 5 minutes, about half of
it building. It starts from the seeds and from the corpus of the last weekly
run, which that run merges into one cache entry. A pull request reads that
entry and never writes it. The job is not a required check. A crash turns it
red. The log has the input, and the artifact `fuzz-crashes-pr` has the file.

A cache entry cannot be overwritten, so every weekly run saves new ones: one
per target (`fuzz-corpus-<target>-<run>`) and the merged one
(`fuzz-corpus-all-<run>`). After saving, the run deletes the older entries
of each of these on its branch and keeps only the newest (job `corpus`, the
only job with `actions: write`). The corpora are small: a few hundred KiB
per target and a few MiB for all of them, against the repository's cache
limit of 10 GB. Without the pruning, GitHub would still evict an entry left
unused for a week.

The Python readers of what a package ships (mkprofile's ELF and AppStream
metainfo readers, and the MIME rewriter) have property tests
on seeded random mutations instead of a coverage-guided fuzzer:
`PackageReaderProperties` in `lib/tests/test_mkprofile.py`, which runs
with the other mkprofile tests. The database scraper's GVariant decoder
is mutation-tested against GLib in `db/tests/test_units.py`.

## Targets

| Target | Parser | Properties |
|---|---|---|
| `keyfile` | `KeyFile::parse` (any text) | no panic, and `to_data` parses back to the same groups, keys and values |
| `keyfile_roundtrip` | the typed setters, `to_data`, the getters | values read back, except what GLib's format cannot carry (a leading form feed). Escaping is GLib's byte for byte (`src/glib.rs`, a port of `gkeyfile.c`). Names GLib refuses are not written |
| `keyfile_glib` | `KeyFile::parse` and the getters, against libglib | a file that `g_key_file_load_from_data` loads has the same groups, keys and `get_string`/`get_string_list` results, failures included |
| `keyfile_write_glib` | the setters and `to_data`, against libglib | the output is `g_key_file_to_data`'s, byte for byte |
| `overrides_glib` | `overrides::check_keyfile_syntax` and `load_layer` (override files), against libglib | the check accepts exactly what `g_key_file_load_from_data` loads (Flatpak fails `flatpak run` on the rest), except non-ASCII locale tags, which it refuses. A loaded layer survives the context round trips |
| `metadata` | `Context::load_metadata` (override files, metadata) | the context survives `to_args` and back to finish-args (except bus policies that have no option), unflattened and flattened (`/.flatpak-info`) metadata, the profile form, and merging into an empty context or into itself |
| `finish_args` | `parse_finish_args` (mostly well-formed options) | the same round trips |
| `filesystem` | `parse_filesystem` | the result is normalised (no `..`, `//`, `/`), and `unparse_filesystem_flags` parses back to it |
| `profile` | `Profile::from_json` (seeded with `docs/examples`) | a valid profile serialises back to itself, and its permissions survive the round trips |
| `shim_argv` | `shim::classify`, `parse_run_options`, `flatnix_run_argv` (a `flatpak` argv, any bytes) | a `run` names a valid app ID right before the app's arguments, which are the argv's tail. flatnix-run's argv is `--profile P --`, the command, then the app's arguments untouched |
| `gshell_glib` | `gshell::parse_argv` and `shim::exec_matches`, against libglib | `g_shell_parse_argv`'s words or failure. Words quoted with `g_shell_quote` parse back. A portal-style `Exec` line matches its own argv for its app only, and not with a field code filled in |
| `dbus_message` | `dbus::parse_message` (bytes from the bus) | no panic, bounded recursion, and the body matches its signature |
| `dbus_roundtrip` | `dbus::marshal_call`, then `parse_message` | typed values of every D-Bus type (nested, variants) read back |
| `dbus_address` | `dbus::parse_address` | no panic, and a fully %-escaped `unix:path=` gives its bytes back |
| `audit_log` | audit mode's reader of the D-Bus proxy's log (`run::audit`: `Lines`, `Recorder`, `report`), in chunks of any size | no panic. Lines and entries stay within their caps. Every recorded name is a valid bus name. A withheld name (host-escape, portal) is never printed as a permission line. The report carries no control characters |
| `spawn_request` | Spawn's `request::parse`, `envfd::parse_block`, `expose::parse_mountinfo` | no panic, and the payload argv is kept verbatim |
| `gvdb` | `gvdb::Gvdb` and `dconf::data_for_app` (a dconf database, any bytes) | no panic, within the reader's limits. Every value read serialises back to itself |
| `gvariant_glib` | `gvariant::Type::parse`, `from_data`, `print` (a type string, NUL, data), against libglib | the types GLib calls valid and definite. Data reads exactly when GLib calls it normal form and serialises the value to the same bytes. It is printed as `g_variant_print(v, TRUE)`. The other byte order's encoding reads back |
| `x11` | `run::x11::parse_xauthority`, `parse_display`, `should_propagate`, and `x11tcp::local_tcp_display` (an Xauthority file and `DISPLAY`) | entries write back to the bytes they were read from. A display's number and host are those of the value. No cookie is passed on for another host or display |
| `x11_tcp` | `run::x11tcp::listeners` (`/proc/net/tcp`, `tcp6`) | only X11 ports, at most one per row. A listener printed as the kernel prints it reads back as itself |
| `pulse_server` | `run::sockets::parse_pulse_server` (`PULSE_SERVER`) | the first unix socket or TCP server decides, after a `{machine}` prefix, as in Flatpak |
| `qt_plugin` | `run::qttheme::parse_plugin_meta`, `linked_qtbase`, `qtbase_version` (a Qt plugin binary) | no panic, bounded CBOR, Qt 5 to 7, lower-case keys. Every qtbase path found is in the binary and has a version |
| `qt_conf` | `run::qttheme::ini_values`, `rewrite_conf_paths` (a Qt plugin's INI file) | values are short and on one line, and lines are kept. A directory moved onto itself changes nothing. Moving back restores the text |
| `permdiff` | `permdiff::diff`, `format`, `to_json`, `normalize_store_paths` (two permissions manifests as JSON) | a manifest has no changes against itself. The other way round swaps added and removed apps, and widened and narrowed ones. A change of unknown direction widens both ways |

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
- Tabs were always escaped. GLib escapes them only at the start.
- Unicode spaces were stripped around keys and values.
- The writer wrote group and key names that GLib refuses (an empty key, a
  locale suffix GLib does not take), and names with a newline, which added
  lines to the file. An environment variable name ends up as a key of
  `/.flatpak-info`.

`context`:

- `load_metadata` was lenient with a list that GLib cannot interpret.
  Flatpak fails the load.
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
- `host-reset` with a trailing `/` or `/.` (`--filesystem=host-reset/`) was
  refused only when spelt exactly, before the slashes were removed, so the
  launcher granted `host` read-write where Flatpak grants nothing, and the
  Python builder failed an assertion. It is now refused unless hidden, in
  both (`filesystem`).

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
- A variant whose child type is nested 129 levels deep (the type scanner's
  limit) passes GLib's depth test, which subtracts without sign. The reader
  first refused it, and now tests as GLib does. The value's own nesting
  still stops at 128 levels
  (`seeds/gvariant_glib/variant-of-deepest-maybe`).

`gshell.rs` (`gshell_glib`):

- A `#` that starts a comment as the line's last character failed the line
  with a quoting error. GLib fails it as empty. Both refuse it, and the
  error now matches.

`dbus.rs` (all found while writing the targets):

- Nested variants recursed without bound (stack overflow).
- An array of empty structs never ended.
- A multibyte character after `%` in a bus address panicked.
- A signature over 255 bytes was written with a truncated length.

`x11tcp.rs` (`x11_tcp`):

- A non-ASCII character in a `/proc/net/tcp6` address panicked: the
  address was cut into 8-digit words by byte offset before its digits were
  checked.

`permdiff.rs` (`permdiff`):

- A `cli` setting whose old and new values mean the same (an absent
  switch and its default, a `null` Nix daemon proxy and none) was reported
  as narrowed, in both directions. It is now reported as neither.

mkprofile (`PackageReaderProperties`, not a cargo-fuzz target):

- An XML declaration naming an encoding expat cannot read (unknown, or
  multi-byte such as UTF-32) raised `LookupError` or `ValueError` out of
  the metainfo reader and the MIME rewriter, which failed the wrapper's
  build. The metainfo is now read as having no IDs, and the MIME file is
  refused like any invalid XML.

GLib (`gvariant_glib`):

- GLib 2.90 fails an assertion and aborts when it reads a child of a value
  whose type is 129 levels deep (the type scanner's limit) and whose data
  is not in normal form. The launcher does not use GLib and refuses such
  data. The target asks GLib for normal form first and reads children only
  then (`seeds/gvariant_glib/deepest-maybe-not-normal`,
  `deepest-array-not-normal`).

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
