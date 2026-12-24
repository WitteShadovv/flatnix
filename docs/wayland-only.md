# X11 policy and Landlock IPC scoping

This document describes two features that only help together:

* **(a) X11 policy.** An option decides whether an app that can use
  Wayland keeps X11. The default, `wayland-preferred`, takes X11 away from
  apps that declare Wayland support.
* **(b) Landlock IPC scoping.** The launcher puts the sandbox in a
  Landlock domain that scopes abstract Unix sockets and signals. An app
  with `--share=network` shares the host network namespace, and with it
  every abstract Unix socket on the host, including the X server's
  `@/tmp/.X11-unix/X0`. Without the scope, taking the X11 socket away
  would not stop such an app from talking to the X server
  (`tests/probe/PARITY.md`: "the X11 abstract socket is reachable wherever
  the host net namespace is shared").

Section 8 adds implementation details and what the VM tests found.

## 0. Constraint: no per-app knowledge

flatnix encodes no knowledge of specific apps or tools in code, data files
or module defaults. Every rule below uses only these generic signals:

* the app's own declared permissions (`sockets=wayland`, `x11`,
  `fallback-x11`, `shared=network`);
* what the app's package and environment select at run time: the code it
  runs (§2.6) and the toolkits' backend variables set to X11 by its
  wrappers or its own environment (§2.6, a table of toolkit variables,
  not of apps);
* launch-time facts: whether `$WAYLAND_DISPLAY` is a socket (Flatpak's
  `has-wayland`), the shape of `$DISPLAY`, the Landlock ABI of the kernel;
* options the user sets: `security.flatnix.x11`, `security.flatnix.landlock`
  and their per-app forms `apps.<name>.x11` and `apps.<name>.landlock`.

The policy never adds a grant. It sets no toolkit variables or arguments
(such as `ELECTRON_OZONE_PLATFORM_HINT`, `NIXOS_OZONE_WL` or
`--ozone-platform-hint=auto`), and it does not grant `wayland` to x11-only
apps detected as Electron or Chromium: choosing either would need
knowledge of particular toolkits (§2.3).

`lib/data/` has no entries for either feature. The VM tests use real apps
(element-desktop, signal-desktop, chromium) as fixtures. These are tests,
not shipped configuration. The documentation explains the options and
lists no per-app presets.

## 1. Numbers from the Flathub database

Source: `db/flathub-permissions.json`, x86_64 contexts, the snapshot
generated 2026-12-13T12:11:32Z with 4197 apps. Later snapshots differ
slightly. "EOL" means the entry has an `eol` key.

| Declared sockets | Apps | Not EOL | With `network` | Electron/Chromium base | Effect of `wayland-preferred` |
|---|---:|---:|---:|---:|---|
| `wayland` + `fallback-x11` | 2000 | | | 146 | none (already no X11 on a Wayland session) |
| `wayland` + `x11` + `fallback-x11` | 992 | | | 30 | none: `fallback-x11` overrides `x11` (flatpak-metadata(5); `Context::compute_allowed`) |
| `wayland` + `x11` | 234 | 130 | 188 | 38 | affected: `x11` becomes `fallback-x11`, so no X11 on a Wayland session, report `NOTE` or `CHECK` (§2.5); kept only for an X11-only client without Wayland window code (§2.6) |
| `x11` only | 907 | 710 | 584 | 110 | keeps X11, report `NOTE` (§2.3) |
| `fallback-x11` + `x11`, no `wayland` | 2 | | | | `CHECK`: no display on a Wayland session, as with Flatpak |
| `wayland` only | 5 | | | | none |
| no display socket | 57 | | | | none |

Under Flatpak, 1141 Flathub apps keep X11 on a Wayland session. With
`wayland-preferred` the number drops to 907, plus those of the 234 whose
nixpkgs packages show X11-only evidence and no Wayland window code (§2.6:
a property of the package, decided at build time). With `deny` it is 0
for local displays; TCP X displays stay reachable for network apps (§8.8).
2593 apps (62 %) share the network. For these, (b) closes the host
abstract-socket namespace, including the X server, whether X11 was
granted or not.

## 2. X11 policy

### 2.1 Options

```nix
security.flatnix.x11 = "wayland-preferred";   # "flatpak" | "wayland-preferred" | "deny"
security.flatnix.apps.<name>.x11 = null;      # null = use the global value
```

* `flatpak`: the permissions as declared, as in Flatpak.
* `wayland-preferred` (default): an app whose final context grants
  `wayland` never gets X11 while a Wayland display exists. The exception
  is an app whose programs are X11-only clients: no Wayland window code in
  a complete search, and an X11 connection call imported (§2.6). Such an
  app keeps its X11 as declared. Apps without `wayland` keep their X11
  grant. All get a report line: a `NOTE`, or a `CHECK` when the app may
  show no window (§2.5).
* `deny`: no X11 socket and no `DISPLAY` for any app. Apps without
  `wayland` get a `CHECK` that they will not start. An X server that
  listens on TCP stays reachable for network apps (§8.8).

The per-app key works like every other `apps.<name>` key: a package name
at evaluation time, or an app ID at build time. It is the only switch.
`apps.<name>.permissions = [ "--socket=x11" ]` is still subject to the
policy, so a user who wants raw X11 for an app sets
`apps.<name>.x11 = "flatpak"`. When a user layer granted `x11` and the
policy then rewrote it, the report's `CHECK` line says so ("this includes
the x11 granted in apps.<name>.permissions").

### 2.2 Where the policy is applied

`build_permissions()` has a layer after the user layers and before the
post-merge filters (architecture.md §5.3 item 5):

```text
flathub|strict|empty → nix-overrides → nix-electron/chromium → module:apps.<key>…
  → policy:x11=<mode>
```

All three outputs are written from this final context: the profile
(`permissions.context.sockets`), `/.flatpak-info [Context]` (the launcher
writes it from the profile) and the report. So they agree by
construction.

The transformation works on the context's socket table, with Flatpak
semantics:

| Mode | App has `wayland` (unconditionally or `--socket-if`, §8.6) | Action |
|---|---|---|
| `flatpak` | – | none |
| `wayland-preferred` | yes | an unconditional `x11` is removed and `fallback-x11` is added. A conditional `x11` (only possible from user permissions, 0 in the Flathub database) is removed. Not for an X11-only client without Wayland window code (§2.6): then none, `NOTE` |
| `wayland-preferred` | no | none; `NOTE` |
| `deny` | – | `x11` and `fallback-x11` are removed; `CHECK` when no `wayland` remains |

#### Rewrite to `fallback-x11`, do not drop

Flatpak's `fallback-x11` already means what the policy needs: X11 only
`if:!has-wayland`, evaluated at launch. flatnix ports it in
`Context::compute_allowed` (`launcher/src/context/mod.rs`). The rewrite
has three effects:

* On a Wayland session the app gets no X11. The `/tmp/.X11-unix` tmpfs is
  empty and `DISPLAY` is unset (`x11::add_x11_args(allowed=false)`).
* On a session without Wayland (pure Xorg) the app still starts with X11,
  as it would under Flatpak with `fallback-x11`. There, X11 is the only
  display and its snooping risk is already a property of the session.
* No new launcher semantics are needed. The launch-time re-check is the
  existing `has-wayland` evaluator.

Dropping both `x11` and `fallback-x11`, and letting only apps that
declared `fallback-x11` fall back, would leave the 234 affected apps with
no display at all on an Xorg session. That brings no security gain,
because nothing better than X11 exists there. Users who want X11 gone on
every session use `deny`.

### 2.3 Electron and Chromium apps

The policy treats them like every other app: it rewrites their own `x11`
grant and adds nothing.

* **No Ozone settings.** Electron 38 and later and Chromium 140 and later
  default to `--ozone-platform=auto` and pick Wayland on their own when
  `WAYLAND_DISPLAY` is set. `vm-electron` starts element-desktop,
  signal-desktop and chromium without any Ozone flag and checks for an
  `xdg_shell` window. An older app that only uses Wayland when told to
  gets the variable or argument from the user: `apps.<name>.environment`
  or `apps.<name>.permissions`.
* **The session type follows the sockets.** Chromium up to 156 (Electron
  up to 45) chooses its Ozone platform from `XDG_SESSION_TYPE` alone. An
  app whose X11 the policy withheld would then pick X11 on a session whose
  type is `tty` or unset, and an x11-only app would pick Wayland on a
  Wayland session; both exit at start. The launcher therefore sets
  `XDG_SESSION_TYPE` to the only display the sandbox has (architecture.md
  §6.6 step 6). This is not a toolkit setting: it describes the sandbox,
  applies to every app, and is what Chromium 157 does itself.
* **No upgrade of x11-only apps.** An x11-only app keeps X11 under
  `wayland-preferred` (report `NOTE: X11 app`) and has no display under
  `deny`, whatever its runtime. The user grants Wayland with
  `apps.<name>.permissions = [ "--socket=wayland" ]`; the policy then
  rewrites its `x11` like any other app's.

Environment variables and flags of one toolkit, and a grant chosen by
recognising a runtime by name, are per-tool knowledge (§0), so the policy
uses neither. The `ELECTRON_DISABLE_SANDBOX`/`--no-sandbox` rule
(architecture.md §8.3) is separate, and the policy does not use it.

### 2.4 Launcher

* `options.x11` (`"flatpak" | "wayland-preferred" | "deny"`) is part of
  the profile schema and `profile.rs`. `--check-profile` and every launch
  refuse (exit 125) a profile whose context contradicts it: `x11` or
  `fallback-x11` under `deny`, or unconditional `x11` next to `wayland`
  under `wayland-preferred`. The launcher does not repair such a profile
  silently, so the profile and `/.flatpak-info` never diverge. `lib-tests`
  runs `--check-profile` on every generated profile.
* `runtimeOverrides` files can grant X11, so the launcher applies the X11
  policy again after all overrides (`Context::apply_x11_policy`) and
  writes `/.flatpak-info` from that context (§8.2). Flatpak and Flatseal
  override files can only narrow (architecture.md §6.11). If an override
  removes `wayland`, an app with `fallback-x11` has no display on a
  Wayland session. That is Flatpak's behaviour too.
* `has-wayland` is Flatpak's test: `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`
  (`wayland-0` when unset) is a socket, or `WAYLAND_SOCKET` is set. When
  X11 was granted only through `fallback-x11`, `DISPLAY` names an X
  server and `has-wayland` is false, the launcher lists the `wayland-N`
  sockets directly in `$XDG_RUNTIME_DIR` (not `.flatpak/wl`, at most 32)
  and keeps those that accept a `connect()`. If one is live, the launch
  environment lacks the session's `WAYLAND_DISPLAY` (an activation
  environment that imported only `DISPLAY`, a compositor on `wayland-1`).
  The app keeps X11, and the launcher warns under `wayland-preferred`,
  naming the live sockets and how to import the variable. Under `flatpak`,
  or with `XDG_SESSION_TYPE=x11` (a nested compositor on an X11 session),
  the message is only logged with `FLATNIX_DEBUG=1`
  (security-tradeoffs.md §2.1). Other launches do no extra I/O.
* `FLATNIX_DEBUG=1` logs `x11: policy=<mode> has-wayland=<b> allowed=<b>
  live-wayland=<sockets>`, where `<sockets>` is a comma-separated list,
  `none`, or `unchecked` when the case above does not apply.

### 2.5 Report

The manifest has `x11: {mode, effective, action, …}`. `action` is one of
`none`, `fallback` (rewritten), `kept-x11-only`, `kept-x11-client` (§2.6),
`kept-fhs-declared` (an FHS-mode app under `fhs.x11 = "declared"`, which
skips §2.6; security-tradeoffs.md 2.4), `denied` or `no-display`.
`effective` is the policy the profile carries (`options.x11`), and
`detection` holds the result of §2.6 where it ran.
`cli.py` prints:

* `NOTE: X11 app: can read input of other X11 apps; consider a
  Wayland-capable alternative or x11 = "deny"` (under `wayland-preferred`,
  `action = kept-x11-only`);
* `CHECK: X11 denied and no Wayland socket: the app will not start` (under
  `deny`);
* `CHECK: fallback-x11 without wayland: no display on a Wayland session`
  (`no-display` under the other policies);
* `NOTE: X11 denied (x11 = deny)` for an app that keeps `wayland`;
* `NOTE: x11 -> fallback-x11 (wayland-preferred): …` for rewritten apps,
  with the file that showed Wayland window code (§2.6): the app most
  likely opens a Wayland window. Without that search, and for an `x11`
  the user granted, it is a `CHECK`: such an app may need X11 (§8.5);
* `CHECK: X11 removed (wayland-preferred): no Wayland window code found,
  but …` for a rewritten app where §2.6 found neither Wayland window code
  nor X11-only evidence, or could not complete its search;
* `NOTE: X11 kept: <program> uses X11 (imports <symbol>) and has no
  Wayland client code: …` when §2.6 kept the X11 of an app that declares
  Wayland;
* `NOTE: X11 withheld, but landlock = off with the network: the X
  server's abstract socket stays reachable` when the policy withholds X11
  from an app with `shared=network` and its `landlock` is `off`;
* `NOTE: landlock = off with the network: …` (manifest `x11.network`)
  for every other app with `shared=network` and `landlock = "off"`,
  whatever its X11 policy and also without X11: no IPC scopes, so the
  host's abstract unix sockets stay reachable, as under Flatpak;
* `NOTE: X11 withheld, but network + home access: …` (manifest
  `x11.tcpWithHome`) when the policy withholds X11 from an app with
  `shared=network` and `filesystems=home` or `host`: an X server that
  listens on TCP stays reachable, and the app can read the X authority
  cookie (§8.8). The launcher warns at start when it finds a listener on
  TCP ports 6000 to 6063;
* `NOTE: X11 + network: abstract-socket scoping off (Landlock scopes
  signals only; Flatpak scopes neither)` from §3.3.

What is the same as under Flatpak (X11 an app declares and keeps, no
Landlock scoping) is a `NOTE`; what may leave the app without a window is
a `CHECK`, and `X11 denied`, `fallback-x11 without wayland` and
`X11 removed` also put the app on the report's `Likely not to start:`
line.

### 2.6 X11 client detection

Some apps declare `wayland` + `x11` on Flathub although their programs
cannot open a Wayland window: Java AWT/Swing apps, X11-only clients, old
builds of other toolkits. Under §2.2 they lose their only display on a
Wayland session (§8.5). Others carry Wayland code, but their package's
wrapper or their own environment selects the toolkit's X11 backend
(nixpkgs' ppsspp sets `SDL_VIDEODRIVER=x11`). flatnix keeps X11 only on
positive evidence: the build checks, per app, whether what the app runs is
an X11-only client or is forced to X11, and keeps its X11 only then. In every
unclear case the app loses X11 as without the detection (§2.2).
Under the opt-in `fhs.x11 = "declared"`, FHS-mode apps skip the detection
and keep their declared X11 (security-tradeoffs.md 2.4).

The detection fails closed where it can: a search it cannot finish and a
program it cannot read remove X11. A toolkit it cannot see removes X11
when nothing else is found, but not when the app also imports an X11
connection call somewhere: rule 3 below then keeps X11. That is one
fail-open case, and the search is broad because of it: it follows what
wrappers name on search paths (item 4 below), and anything it finds only
removes X11. The other is an X11 backend forced for a toolkit the program
does not use. See [Security](#security).

#### When

The detection runs only where the answer changes the result:

* the effective policy is `wayland-preferred`;
* no `apps.<name>.x11` sets it. The per-app key always wins, also an
  explicit `"wayland-preferred"`, which rewrites without asking;
* the context has `wayland` with an `x11` that `fallback-x11` does not
  already override (`x11_fallback_applies`).

x11-only apps, the 2992 `wayland` + `fallback-x11` apps, `flatpak` and
`deny` never run it. It never adds a grant: an app keeps at most the X11
it declared.

#### Rule

The app keeps its X11 if and only if one of these holds:

* **Forced X11.** Its environment or a wrapper it runs *forces an X11
  backend* (see "X11 forced by a wrapper or the app's environment"
  below), or a program it runs selects Qt's xcb platform in its own code
  and Qt's xcb platform plugin is there (see "X11 forced in a program's
  own code" below), whatever Wayland code the app carries.
* **X11-only client.** All three of:
  1. *no Wayland window code* is found in what it runs (the search below),
  2. that search was *complete*: no bound of it left anything out, and
  3. there is *X11-only evidence*: a program it runs, an ELF file of the
     package of such a program, or a library directly in the `DT_NEEDED`
     list of such a program *imports an X11 connection call*.

Then the manifest's action is `kept-x11-client`, and the profile's
`options.x11` is `flatpak`, so the launcher's own policy pass and its
consistency check keep X11 too. The report says `NOTE: X11 kept:
<program> uses X11 (imports <symbol>) and has no Wayland client code`, or
`NOTE: X11 kept: <wrapper> sets <NAME>=<value>, which selects X11
whatever Wayland code the app has`. `<wrapper>` is the desktop entry when
the value comes from its `Exec` line, and `the app's environment` when it
comes from the profile. For a program that sets it in its own code, the
line names the program and says `sets QT_QPA_PLATFORM=xcb in its own
code`.

Otherwise the action is `fallback` (X11 becomes `fallback-x11`) and the
report line says why (a `NOTE` or a `CHECK`, §2.5):

* `x11 -> fallback-x11 … (Wayland client support: <file>)` when Wayland
  window code was found;
* `X11 removed (wayland-preferred): no Wayland window code found, but no
  X11-only evidence either; if the app shows no window, set
  apps.<name>.x11 = "flatpak"` otherwise. When a bound cut the search
  short, the line says "the search was incomplete, so X11-only evidence
  does not count" instead.

#### Wayland window code

A file can open a Wayland window when its `.rodata` holds the interface
name `xdg_wm_base`. That is the xdg-shell protocol code that
wayland-scanner generates, which every program or toolkit that creates
toplevel windows carries: GTK 3 and 4, Qt 6's `libQt6WaylandClient`,
SDL 3, GLFW, mpv, Blender, Electron and Chromium with their bundled
libwayland, Wine's `winewayland.so`.

Linking `libwayland-client` is not enough: libraries link it for
buffers, EGL or the clipboard without ever opening a window
(libva-wayland, Mesa's EGL, KDE's KGuiAddons). The core protocol's
`wl_shell` is in every `libwayland-client` and says nothing. The
pre-stable `xdg_shell` (v5) and `zxdg_shell_v6` are not offered by
current compositors and do not count. The marker is not limited to client
code: wayland-scanner emits the same table for the compositor side, and
GStreamer's GL library carries it for its Wayland sink. Such matches only
remove X11, the safe direction.

#### Where it is searched

`ExecScanner.wayland_window` in `component.py` searches these files,
bounded like the desktop-component scan of architecture.md §5.1.1:

1. The group's programs (its bins and the Exec targets of its desktop and
   autostart entries), and the store programs their wrapper scripts and
   binary wrappers *run*, up to four hops. In a script, that is a store
   path in command position (`exec /nix/store/...`, the meaning of
   `Hit.exec`, [spawn.md](spawn.md) §6.5). In a binary wrapper, it is the
   first argument of the `makeCWrapper` command that makeBinaryWrapper
   embeds in it; without that command, every C string of its own, a
   superset that includes `--set-default` values. A program a wrapper only
   names, in an environment value (`export X=/nix/store/...`,
   `JAVA_HOME`) or an argument, is not followed as a program.
   In FHS mode (architecture.md §5.10) a launcher is the package's
   bubblewrap script, which never runs in the sandbox. Its place is taken
   by the program its runScript runs: the program word of each `exec` line
   of the launcher's own `/init` (`fhs.init_programs`), resolved as inside
   the FHS root. An absolute path is followed through the root's links (an
   absolute link outside the store starts again at the root, `..` stays in
   it), a bare name is looked up in the root's `/usr/bin` and `/usr/sbin`,
   and a store path is itself. `runScript = "/bin/<name>"`, as nixpkgs
   writes it for vendor builds, then reaches the program the root links to
   its package. A word with a shell expansion, a name the root does not
   have, or a target outside the store leaves the launcher as it is, which
   gives no evidence. The search for a FileChooser portal client
   (security-tradeoffs.md 4.14) and for 32-bit programs (1.3), the
   Chromium/Electron engine detection ([spawn.md](spawn.md) §6.5) and the
   privileged-Wayland-client signal of the desktop-component detection
   (architecture.md §5.1.1) start from the same programs
   (security-tradeoffs.md 7.4).
2. The `DT_NEEDED` closure of every ELF file reached, plus the libraries an
   ELF file names for `dlopen()` in its `.rodata` (`lib*.so[.N]`, also as a
   store path) that resolve in its own `RUNPATH` (sdl2-compat loads
   `libSDL3.so.0`).
   In FHS mode a program finds most of its libraries through the FHS
   root's `ld.so.cache`, not through a `RUNPATH`: a vendor build links
   GTK 3 or Qt from `targetPkgs`, which the root holds under `/usr/lib`.
   A name the `RUNPATH` does not resolve is looked up in the directories
   of the root's `ld.so.conf` (`/lib`, `/usr/lib` and their 64-bit,
   triplet and 32-bit variants), in its order, following the root's links
   as in 1. A `DT_NEEDED` name that resolves there
   neither cuts the search short: the search is then incomplete and X11
   is not kept on X11-client evidence (a `dlopen()` name may be optional
   and does not). Finding the marker in a root library only removes X11.
3. Then, per package that a file of 1 or 2 belongs to, with their closures
   as in 2:
   * every ELF file of the package of a program of 1 (the app's own
     packages, eight levels down: vendor builds start their real program
     by a relative path, `"$HERE/brave"`);
   * the shared objects under `lib/` of the package of a library of 2
     (four levels down: the backends and plugins a toolkit loads from its
     own package, Qt 6's `libQt6WaylandClient.so`).

   Links are followed into the store.
4. The shared objects a wrapper of 1 names (in a script's text or a binary
   wrapper's `makeCWrapper` command; not the `RUNPATH` strings of an
   ordinary program), with their closures as in 2:
   * a library (`LD_PRELOAD`);
   * every shared object under a directory with a `lib`, `lib32`, `lib64`
     or `libexec` component, four levels down (`LD_LIBRARY_PATH`,
     `QT_PLUGIN_PATH`, `GIO_EXTRA_MODULES`, `PYTHONPATH`; a bare store root
     counts as its `lib/`).

   The variable's name does not matter. This is how the search finds a
   Qt 5 app's Wayland platform plugin (qtwayland 5's `libxdg-shell.so` is
   only on `QT_PLUGIN_PATH`), and Eclipse's SWT, which loads GTK 3 from
   `LD_LIBRARY_PATH` at run time. Such a library may never be loaded;
   finding the marker in it only removes X11, the safe direction.

The first file with the marker ends the search. The manifest's
`x11.detection.evidence` records the chain to it.

#### X11-only evidence

`ExecScanner.x11_client` and `elf_imports` decide what counts. A file is
evidence when its dynamic symbol table (`.dynsym`, the symbols the dynamic
linker resolves) imports, as an undefined global symbol, one of the calls
that open the connection to an X server:

| Library | Calls |
|---|---|
| Xlib | `XOpenDisplay` |
| XCB | `xcb_connect`, `xcb_connect_to_display_with_auth_info` |
| X Toolkit (opens the display itself) | `XtOpenDisplay`, `XtOpenApplication`, `XtVaOpenApplication`, `XtAppInitialize`, `XtVaAppInitialize`, `XtInitialize` |

These are the protocol libraries' own entry points. xterm and xclock call
only `XtOpenApplication`, xeyes only `XtAppInitialize`, and OpenJDK's
`libawt_xawt.so` calls `XOpenDisplay`.

These are no evidence:

* a file that *defines* one of the calls: it is an X11 client library
  (libX11 calls libxcb's `xcb_connect`, libXt calls `XOpenDisplay`);
* weak references (optional calls);
* a name in `.rodata` only;
* a file without section headers or `.dynsym`.

The files that may carry the evidence are, in this order:

1. the programs of item 1 of the search (exec targets only, four hops);
2. the libraries directly in the `DT_NEEDED` list of an ELF program of 1,
   not their own dependencies. Mesa's and libglvnd's GL libraries link
   libX11 into Wayland programs, and a direct `DT_NEEDED` on libX11 or
   libxcb is no evidence either, because those libraries define the calls;
3. the ELF files of the packages of the programs of 1 (a JDK's
   `libawt_xawt.so` next to its `java` launcher, a vendor build's program
   under `opt/`).

This is broader than the code the app runs. Any ELF file of such a package
counts, also one of another program in it (nedit's evidence is its `nc`)
or of a runtime an exec target belongs to (a JRE). A script's conditional
command (`then /nix/store/…/bin/xmessage`) is an exec target too. The
package's author decides all of these files, so this is no weaker than
trusting the package's declared X11 (see [Security](#security)). What a
wrapper only names (item 4 of the search) is never evidence.

This search runs only after a complete Wayland search found nothing, and
covers a subset of what that search read. So its own bounds (the 8000
files per app, the per-package listing) can only lose evidence, which
removes X11.

#### X11 forced by a wrapper or the app's environment

Toolkits choose their display backend from an environment variable. A
program that gets one of them set to X11 backends only uses X11 on a
Wayland session too, although the toolkit it links has a Wayland backend:
withholding X11 leaves it without a display ("Unable to initialize SDL: x11
not available"). `ExecScanner.x11_forced` and `wrapper_backend_env` in
`component.py` look for these variables:

| Variable | Toolkit | List separator | X11 backend |
|---|---|---|---|
| `SDL_VIDEODRIVER` | SDL 2 and 3 | `,` | `x11` |
| `SDL_VIDEO_DRIVER` | SDL 3 | `,` | `x11` |
| `GDK_BACKEND` | GTK 3 and 4 | `,` | `x11` |
| `QT_QPA_PLATFORM` | Qt 5 and 6 | `;` | `xcb` |
| `ELECTRON_OZONE_PLATFORM_HINT` | Electron | – | `x11` |

A value counts when every entry of its list is the X11 backend (case
does not matter; options after a colon, `xcb:nomitshm`, are ignored).
`wayland,x11`, `xcb;wayland` or an empty value let the toolkit pick
Wayland and do not count.

The value that counts is the one the program at the end of the chain of
item 1 of the search gets (wrapper scripts and binary wrappers and the
store programs they exec, four hops). It starts as the app's own
environment, the profile's `environment` (Flathub's `--env`, and
`apps.<name>.permissions`), which the launcher sets before the first
program runs. For a desktop entry whose `Exec` line starts the program
with `env NAME=value` (or `env -u NAME`, `env -i`), that is applied on
top. Then each wrapper's settings apply in the order of its text, an
inner wrapper's after an outer one's:

* in a script, an assignment with a literal value sets it: `export
  NAME='x11'` (makeShellWrapper's `--set`), `NAME=x11`, or `NAME=x11 exec
  ...`. A default of the variable itself (`${NAME-'x11'}`,
  makeShellWrapper's `--set-default`; `${NAME:-x11}`) keeps the value it
  has. Any other expansion and `unset NAME` clear it;
* in a binary wrapper, the makeCWrapper command it embeds: `--set 'NAME'
  'value'` sets it, `--set-default` keeps the value it has, `--unset`
  clears it.

A default alone does not count. The launcher passes the host's
environment as Flatpak does, so a value set in the session
(`QT_QPA_PLATFORM=wayland` on many wlroots setups) wins over it, and the
build cannot know the session. An assignment in a branch of a conditional
counts as if it were unconditional; one in a comment does not count.

In FHS mode the chain starts at the program the launcher's runScript runs
in the FHS root (item 1), so a wrapper of that program counts as it does
outside FHS mode; the launcher's own `/etc/profile` sets no backend
variable. Programs that select the backend in their own code
(`gdk_set_allowed_backends()`, `SDL_SetHint()`), from a file they read, or
through `bwrap --setenv` inside a buildFHSEnv are not seen, except for the
Qt case of the next section; such apps lose X11 as before and need
`apps.<name>.x11 = "flatpak"`.

#### X11 forced in a program's own code

A Qt program can select the platform itself before Qt starts:
`setenv("QT_QPA_PLATFORM", "xcb", 1)` or `putenv("QT_QPA_PLATFORM=xcb")`.
It then uses X11 whatever Wayland plugin it ships, as with a wrapper that
sets the variable. Zoom's launcher does this. `ExecScanner.x11_forced_in_code`
and `qt_xcb_in_code` in `component.py` count it as forced X11 when all of
these hold for the program at the end of a chain of item 1 of the search
(the chain of the previous section):

1. it is a program, an ELF file with a program interpreter (`PT_INTERP`),
   and not a binary wrapper (whose `makeCWrapper` command is read as in the
   previous section);
2. its `.rodata` holds the C string `QT_QPA_PLATFORM=xcb`, or the C string
   `QT_QPA_PLATFORM` with the C string `xcb` starting at most 64 bytes
   before or after it. Options after a colon (`xcb:nomitshm`) are allowed;
   a list (`xcb;wayland`), another platform, or `xcb` inside a longer
   string (`libxcb.so.1`, `xcb_connect`) do not count;
3. it does not carry QtGui's own platform selection. QtGui reads the same
   variable and keeps its default platform name `xcb` next to it, so a Qt
   library would always match. Libraries are excluded by 1, and a program
   with Qt linked in statically by the C string `QT_QPA_PLATFORM_PLUGIN_PATH`,
   which QtGui reads in the same place;
4. Qt's xcb platform plugin (`platforms/libqxcb.so`) is in the program's
   package (its own files, eight levels down) or under `lib/` of the
   package of a library in its `DT_NEEDED` list (qtbase). Without the
   plugin Qt cannot use X11, and the setting says nothing.

A program larger than 256 MiB (the per-file bound below) is not read and
gives no evidence.

The manifest records it like a wrapper's setting, with `"inCode": true`.
What the build cannot see is whether the program sets the variable only
under a condition (when it is unset, or on some sessions): it counts as
unconditional, like an assignment in a branch of a wrapper script. Other
toolkits' selection in code (`gdk_set_allowed_backends()`,
`SDL_SetHint()`) is not detected: it is a function call with an argument,
not a variable and a value the build can pair up.

Over the programs of one Nix store that hold the string `QT_QPA_PLATFORM`
(about a hundred files: nixpkgs builds and a few vendor builds), the rule
matched Zoom's launcher and main program, VirtualBox's frontend, kwin_x11
and KDE helpers built for X11 (xembedsniproxy, gmenudbusmenuproxy,
kaccess, ksmserver, tastenbrett). It matched no Qt library and no program that only reads the
variable (qmlplugindump, kwin_wayland, qhelpgenerator, gpg). This is a
sample, not a measurement over nixpkgs.

#### Bounds

Any of these bounds makes the Wayland search incomplete, and an
incomplete search removes X11:

| Bound | Limit |
|---|---|
| files searched per app | 8000 |
| bytes searched per app | 1 GiB |
| bytes searched per file | 256 MiB |
| wrapper hops | 4 |
| store paths followed per wrapper | 32 |
| library paths named per wrapper | 64 |
| `DT_NEEDED` entries per ELF file | 256 |
| `RUNPATH` directories per ELF file | 64 |
| `dlopen()` names per file | 64 |
| files per package | 4096 (emacs' own package has 1500 ELF files, its native-compiled `.eln`) |
| directory entries per package | 20000 |
| directory depth | as above: eight levels in the app's own packages, four in `lib/` and named directories |

A depth bound cuts only when a file the search would read lies below it.
The walk goes on below the bound without reading (within the 20000
entries) to find out, so a deep tree of Python sources or javadoc is no
cut. For the evidence, 2^20 dynamic symbols are read per file.
`x11.detection.complete` is `false` when a bound left something out.
Results are cached per file and per package for the whole build, except a
file the 1 GiB budget cut short.

#### Security

The detection never adds X11: an app keeps at most the X11 it declared,
which Flatpak would give it anyway. Unless the app's environment or a
wrapper forces an X11 backend, it removes X11 whenever its search is incomplete, finds Wayland
window code, or finds no X11-only evidence.

One case where it keeps X11 although the app could do without it
(fail-open) is a Wayland backend the search cannot see, next to an X11
connection call it can see. The backend may be loaded from a computed
path, extracted at run time, or come from a directory that no wrapper
names. Item 4 of the search closes the case it was found in: a Qt 5 app
whose qtwayland plugins are only on `QT_PLUGIN_PATH`.

An X11 backend forced in the environment or a wrapper keeps X11 for a
toolkit the program may not use: `GDK_BACKEND=x11` in front of a Qt
program keeps X11 although Qt would pick Wayland. That is a second
fail-open case. It keeps only the X11 the app declared, and the package's
or the Flathub manifest's author chose to force X11 for it.

Qt's xcb platform selected in a program's own code is a third. The
program may set it only under a condition the build cannot see, or the two
strings may be close together for another reason in a program that never
sets the variable. The rule asks for a program, not a library, without
QtGui's own selection code, and for Qt's xcb plugin, so a Qt program that
merely reads the variable does not match. A match keeps only the X11 the
app declared.

The detection is not a boundary against a package that wants X11. The
package decides its own content, so a program that imports `XOpenDisplay`
and carries no xdg-shell code, or a wrapper that sets
`SDL_VIDEODRIVER=x11`, keeps the X11 it declared. To enforce, set
`apps.<name>.x11 = "wayland-preferred"` (rewritten without detection) or
`security.flatnix.x11 = "deny"`. `"flatpak"` keeps X11 for an app the
detection removed it from.

#### Measurements

The table shows the search over each package's bins and desktop Exec
targets as if the package declared `wayland` + `x11`. Packages are from
nixpkgs a349d4b, built by cache.nixos.org; times are with a warm page
cache.

The "Flathub" column gives the display sockets of the app's x86_64
Flathub entry: `w+x` = `wayland` + `x11` (the class the detection decides
for), `w+fb` = `wayland` + `fallback-x11`, `w+x+fb` = all three, `x` =
`x11` only, – = no entry, ? = not looked up. "Before" is the result
without item 4 of the search and with a depth bound that cut on any
directory.

| Package | Flathub | Result | Reason (first file) | Time |
|---|---|---|---|---:|
| xterm 412 | – | keep | `.xterm-wrapped` imports `XtOpenApplication` | 0.11 s |
| xeyes 1.3.1, xclock 1.2.1 | – | keep | the program imports `XtAppInitialize` / `XtOpenApplication` | 0.03 s |
| st 0.9.3, feh 3.13.1, mupdf 1.28.5 (`mupdf-x11`) | – | keep | the program imports `XOpenDisplay` | ≤ 0.30 s |
| gv, xfig, xcalc, nedit (Xt/Motif), dmenu, nsxiv, xfe (FOX), godot 3, tk (`wish`), dillo (FLTK 1.3), gnuplot (`libexec/gnuplot_x11`) | ? | keep | the program, a file of its package (nedit: its `nc`) or a library in its `DT_NEEDED` list (`libtk`, `libfltk`) imports a connection call | ≤ 0.25 s |
| emacs 31.1 (the nixpkgs default, Lucid) | ? | keep (before: drop, incomplete) | `bin/emacs-31.1` imports `XOpenDisplay`; its own package has 1500 ELF files (native-compiled `.eln`), within the 4096 per package | 0.97 s |
| octave 11.3.0 | w+x | keep (before: drop, incomplete) | `bin/octave-11.3.0` imports `XOpenDisplay`; the trees below the depth bounds hold no file to read | 0.45 s |
| mumble 1.5.939 (Qt 5) | ? | drop (before: keep, wrong) | item 4: its binary wrapper puts qtbase 5's and qtwayland 5's plugin directories on `QT_PLUGIN_PATH`; qtbase's `platformthemes/libqgtk3.so` reaches gtk+3 `libgdk-3.so` first (qtwayland's `libxdg-shell.so` is next) | 0.14 s |
| vlc 3.0.24, smplayer, sqlitebrowser, qpdfview, hydrogen, x2goclient (Qt 5) | x, ?, ?, ?, ?, ? | drop | as mumble (before: vlc incomplete, the others no evidence) | ≤ 1.06 s |
| eclipse-java 4.41 | w+fb | drop | item 4: its wrapper puts webkitgtk's and gtk+3's `lib/` on `LD_LIBRARY_PATH` (SWT loads GTK 3 at run time); before: incomplete, a bound that deeper bounds would have lifted to a wrong keep (its bundled JRE's `libawt_xawt.so` is evidence) | 0.18 s |
| cgoban 3.5.144 (Temurin JRE 17) | – | drop (before: keep) | item 4: Temurin's `java` wrapper puts gtk+3's `lib/` on `LD_LIBRARY_PATH` (AWT's GTK look and feel); the search cannot tell that AWT itself is X11-only. A false removal | 0.07 s |
| josm, logisim-evolution, digital, jameica, sweethome3d (nixpkgs OpenJDK) | x, x, –, w+x, ? | drop | gtk+3 `libgdk-3.so`: nixpkgs' OpenJDK links `libgtk-3.so.0` into every ELF file (`-lgtk-3`, for the GTK look and feel) | ≤ 0.06 s |
| freeplane 1.13.2, jedit 5.7.0 | w+x, ? | drop | item 4: the JDK named in `JAVA_HOME` (a bare store root: its `lib/`), whose libraries link GTK 3 (before: no evidence) | ≤ 0.04 s |
| freemind 1.0.1 | – | drop | incomplete: the OpenJDK 8 JRE its `JAVA_HOME` names has shared objects deeper than four levels in `lib/` | 0.11 s |
| gnome-calculator | w+fb | drop | gtk4 `libgtk-4.so` | 0.45 s |
| kate, krita, keepassxc, qbittorrent, featherpad, qview, wireshark, copyq, flameshot (Qt 6) | w+fb, x, w+x, w+fb, –, w+fb, ?, ?, ? | drop | qtbase 6 `libQt6WaylandClient.so` or its `wayland-shell-integration/libxdg-shell.so` | ≤ 0.68 s |
| obs-studio | w+fb | drop | CEF `libcef.so` | 0.29 s |
| mpv 0.42.0, blender 5.2.3, alacritty, conky, godot 4 | w+x, w+fb, ?, ?, ? | drop | the program | ≤ 0.06 s |
| kitty | ? | drop | its `glfw-wayland.so` | 0.16 s |
| firefox 162.0, tor-browser | w+x+fb, w+fb | drop | `libxul.so` | ≤ 0.15 s |
| brave 1.100, vscodium 1.143, zed-editor 1.31 | w+x, w+fb, w+fb | drop | the browser, Electron or editor program | ≤ 0.22 s |
| gimp 3.2.8, inkscape 1.4.4, libreoffice, geany, mousepad, xournalpp, remmina, audacity | w+fb, w+x, w+fb, ?, ?, ?, ?, ? | drop | gtk+3 `libgdk-3.so` (audacity: qtbase 6) | ≤ 1.45 s |
| sdlpop 1.23, supertux 0.7.0.1, dosbox, scrcpy, love | –, w+fb, w+fb, ?, ? | drop | sdl3 `libSDL3.so` (through sdl2-compat's `dlopen()`) | ≤ 0.30 s |
| wine 11.0 | w+x | drop | its `winewayland.so` | 0.26 s |
| tigervnc 1.16.2 | ? | drop | gst-plugins-base `libgstgl` (its `w0vncserver`, an ELF file of its own package, links pipewire, whose GStreamer plugin links it); `vncviewer` is X11-only (FLTK 1.3): a false removal | 0.51 s |
| git-cola, qutebrowser (Python, Qt 6) | w+x, w+x+fb | drop | qtbase 6 `libxdg-shell.so` through the `PYTHONPATH` the wrapper names (item 4) | 0.10 s |
| virt-manager, anki, gajim 2.7.0, nyxt 3.12.0 | w+fb, w+fb, w+fb, w+x | drop | gst-plugins-base `libgstgl` (before: no evidence or incomplete) | ≤ 0.28 s |
| rednotebook, apostrophe, gnome-tweaks, protontricks, thonny (Python) | w+x, w+fb, –, w+x, ? | drop | no evidence: the interpreter loads the toolkit through `GI_TYPELIB_PATH` or imports tkinter (thonny before: incomplete) | ≤ 0.78 s |
| Steam (`steam`, buildFHSEnv) | w+x | drop | no evidence: the FHS runScript starts `steam` by name; the client ships in `bootstraplinux_ubuntu12_32.tar.xz`, and of its 54 ELF files only the bundled `libX11.so.6` imports a connection call (`xcb_connect`), and it defines `XOpenDisplay`, so it is no evidence | 0.04 s |
| arandr, avalonia-ilspy, gitk (gitFull) | ? | drop | no evidence (Python GTK 3, P/Invoke) or incomplete | ≤ 0.11 s |

So the X11-only programs keep X11: xterm, xeyes, xclock, st, feh, mupdf,
the Xt, Motif, FOX, FLTK and Tk programs, emacs' Lucid build and Octave.
Every Wayland-capable app of the measurement loses it, including mumble,
which kept X11 (fail-open) without item 4.

Some apps lose X11 although they need it. These *false removals* are the
price of failing closed, and each needs `apps.<name>.x11 = "flatpak"`:

* Java apps (nixpkgs' OpenJDK links GTK 3; Temurin's wrapper puts GTK 3
  on `LD_LIBRARY_PATH`);
* tigervnc's viewer (its package's VNC server reaches GStreamer's GL
  library);
* the Steam client;
* Python X11 programs (Tk);
* emacs' GTK 3 build and xscreensaver (GTK 3 forced to X11);
* apps whose X11 code is loaded in ways the search cannot see
  (avalonia-ilspy, Steam).

Code that an app downloads at run time is never in the store when the
wrapper is built, so the search cannot see it at all: a game launcher that
fetches LWJGL and its GLFW natives for each game version, a client that
updates itself, plugins installed from inside the app. Such an app is
judged by what its package ships (often a JRE or a GUI toolkit with
Wayland code, so it loses X11). If the downloaded part needs X11, the app
needs `apps.<name>.x11 = "flatpak"`. This is a limit of any build-time
decision, not a bound that could be raised.

The depth bounds cut only where they hide a file the search would read.
Directories deeper than eight levels (own package) or four (`lib/`, named
directories) are still listed, without reading, within the 20000 entries
per package, and only a shared object or an ELF file there makes the
search incomplete. A complete search is still no proof that the app has
no Wayland code (a toolkit extracted at run time is invisible). It only
makes the evidence count, and item 4 makes such toolkits visible where a
wrapper names them.

## 3. Landlock IPC scoping

### 3.1 Kernel facts (Documentation/userspace-api/landlock.rst)

* ABI 6 (Linux 6.12) adds `scoped` to `struct landlock_ruleset_attr` with
  `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` and `LANDLOCK_SCOPE_SIGNAL`:
  * connecting to an abstract Unix socket is limited to sockets "created
    by a process in the same or a nested Landlock domain". An unconnected
    datagram `sendto` is checked in the same way;
  * signals may only be sent to processes "within the same or a nested
    Landlock domain".

  Neither scope allows exceptions (`landlock_add_rule`). A denial is
  `EPERM`.
* Scopes restrict only what happens from inside the domain. The launcher
  and other host processes outside it can still signal the sandbox and
  connect to its abstract sockets.
* `landlock_restrict_self` needs `no_new_privs`, or `CAP_SYS_ADMIN` in the
  caller's namespace.
* ABI 7 adds the `LANDLOCK_RESTRICT_SELF_LOG_*` flags. By default only
  denials of the same executable are logged, so after `execve(bwrap)`
  nothing reaches the audit log. ABI 8 adds `TSYNC`, which flatnix does
  not need because the restricting child is single-threaded.
* The mount and `pivot_root` restriction applies to "threads sandboxed with
  filesystem restrictions". A ruleset with `handled_access_fs = 0` and
  `handled_access_net = 0` handles no filesystem access, so bwrap's
  mounts, `pivot_root` and user-namespace setup work. Every VM test runs
  with Landlock and covers this (§8.10). Landlock's ptrace rule (a tracee
  must be in a sub-domain of the tracer) applies too. It only stops the
  sandbox from tracing outward.
* NixOS: `CONFIG_SECURITY_LANDLOCK=y`, and the default `security.lsm`
  contains `landlock`. The VM test kernel is 6.18 (ABI 7 or later).

### 3.2 Mechanism

* `launcher/src/run/landlock.rs` makes raw syscalls
  `SYS_landlock_create_ruleset` (444) and `SYS_landlock_restrict_self`
  (446) through `libc`. flatnix does not use the `landlock` crate: it adds
  dependencies and a `cargoHash` change, the code is small, and the child
  must stay async-signal-safe.
* In the parent, before the fork:
  1. probe `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`;
  2. if the ABI is 6 or later, create a ruleset fd (`O_CLOEXEC`) with
     `{handled_access_fs: 0, handled_access_net: 0, scoped: S}` (a 24-byte
     attribute);
  3. if the ABI is below 6, or the call fails with `ENOSYS` or
     `EOPNOTSUPP` (no Landlock, or Landlock not in `lsm=`), continue
     without it. On Linux 6.12 or later (the `uname` release), where
     upstream Landlock has ABI 6, this is unexpected: the launcher warns at each
     launch and names the cause from the errno (`EOPNOTSUPP`: built in
     but not in `lsm=`; `ENOSYS`: not compiled in, or a seccomp filter
     blocks the syscalls). On older kernels it logs at debug level only,
     because running without Landlock there is Flatpak's behaviour.
* In the child, after `setpgid`/`tcsetpgrp` and before `execve(bwrap)`:
  `prctl(PR_SET_NO_NEW_PRIVS, 1)`, then `landlock_restrict_self(fd, 0)`.
  If that fails (for example `E2BIG`, the 16-layer nesting limit), the
  child writes the error to the existing error pipe and exits, and the
  launcher fails closed with exit 126. The parent already confirmed
  support, so a failure here is unexpected.
* **Scope of the domain:** bwrap, the app and everything the app starts.
  Not in it:
  * the supervising launcher, which must stay free to signal and forward
    into the sandbox;
  * the `xdg-dbus-proxy` bwrap, which is trusted and whose upstream bus
    address may be `unix:abstract=` on non-NixOS hosts (the a11y bus on
    old at-spi too);
  * the Wayland security-context setup, which the launcher does.
* **no_new_privs:** unprivileged bwrap sets it itself, so setting it
  earlier changes nothing for the sandbox. A setuid bwrap would stop
  working under it. The modules refuse setuid bwrap. With a setuid bwrap
  the launcher skips Landlock and warns; under `require` it refuses.
* Dry runs (`--print-bwrap-args=json`) have
  `"landlock": {"abi": N, "scoped": ["abstract-unix-socket", "signal"]}`
  or `null`, so tests can check the decision without starting anything.
* `FLATNIX_DEBUG=1` on ABI 7 or later passes
  `LANDLOCK_RESTRICT_SELF_LOG_NEW_EXEC_ON`, so denials inside the app show
  up in the audit log while debugging.

### 3.3 The X11 exception

libxcb 1.17 (`src/xcb_util.c`, `_xcb_open`) first tries the abstract
socket and falls back to the path socket only on `ENOENT` or
`ECONNREFUSED`:

```c
fd = _xcb_open_abstract(protocol, file, filelen);
if (fd >= 0 || (errno != ENOENT && errno != ECONNREFUSED))
    return fd;            /* EPERM from Landlock: no fallback */
fd = _xcb_open_unix(protocol, file);
```

An app that is granted X11 and shares the host network would therefore
fail to connect at all: the abstract socket exists in its network
namespace, and Landlock answers `EPERM`. Without shared network it gets
`ECONNREFUSED` (another namespace) and falls back to the bound path,
which works.

So when X11 is effectively allowed at launch, `DISPLAY` is a local display
and the app has `shared=network`, the launcher scopes signals only for
that app and logs why. Such an app can already reach the X server through
its bound path socket, so the only thing it keeps is access to other host
abstract sockets. Under `wayland-preferred` these are the x11-only network
apps (584 on Flathub), and they already carry the X11 `NOTE`. The report
says `NOTE: X11 + network: abstract-socket scoping off (Landlock scopes
signals only)`.

Remote and TCP displays are unaffected, because they do not use abstract
sockets. The same holds the other way round: the abstract scope does not
keep a network app off an X server that listens on TCP (§8.8).

### 3.4 Options

```nix
security.flatnix.landlock = "auto";      # "auto" | "require" | "off"
security.flatnix.apps.<name>.landlock = null;
```

The option is an enum like `wayland.securityContext`, not a boolean,
because `require` lets a user insist on the guarantee that makes
`wayland-preferred` effective for network apps.

* `auto` applies Landlock when the kernel supports it. When it does not,
  the launcher logs at debug level on kernels older than 6.12 and warns,
  naming the cause, on 6.12 or later (§3.2). It also warns when X11 is
  withheld from a network app, and `auto` acts as `require` under
  `x11 = "deny"` with the network (§8.7).
* `require` refuses to start (exit 126) when the ABI is below 6 or bwrap
  is setuid.
* `off` is for an app that needs host abstract sockets (§3.5). It does
  not warn about the missing Landlock (only a setuid `bwrap` still warns).

On NixOS the module also reads the configured kernel, unless every
sandbox (Home Manager users' included) has `off` or the system boots no
kernel of its own (a container, `boot.kernel.enable = false`). Evaluation warns when
that kernel is 6.12 or later and the last `lsm=` in `boot.kernelParams`
(the one the kernel keeps) leaves out `landlock`. A configured kernel
older than 6.12 gets the report line `CHECK: configured kernel <version>
is older than 6.12: ...` instead of a warning, and no wrapper changes
([security-tradeoffs.md 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
Standalone Home Manager cannot see the kernel; there the launch warning
of §3.2 is the signal on 6.12 or later, and on an older kernel only
`FLATNIX_DEBUG=1` shows it.

To check that Landlock is in use, `cat /sys/kernel/security/lsm` lists
`landlock`, `FLATNIX_DEBUG=1 <app>` prints `landlock: ABI N, scoped ...`,
and the dry run shows the plan.

The profile carries `options.landlock`.

### 3.5 Compatibility

| IPC | Transport | Effect |
|---|---|---|
| Wayland, security context | path | none |
| D-Bus session, system, a11y (through the proxy) | path to the proxy; the proxy is outside the domain | none |
| PipeWire, PulseAudio, JACK | path | none |
| ssh-agent, gpg-agent, pcscd, CUPS, journald, resolved, gssproxy | path | none |
| X11 granted, no network | own network namespace → `ECONNREFUSED` → path | none |
| X11 granted, with network | abstract `EPERM` | handled by §3.3 (abstract scoping off) |
| X11 not granted, with network | abstract | blocked: the point of the feature |
| Chromium/Electron `ProcessSingleton` | path in the per-app `/tmp` | none, also across instances |
| abstract sockets inside one sandbox instance | same domain | allowed |
| abstract sockets between two instances of an app with network | two launches, two sibling domains | blocked: stricter than Flatpak. Without `network` they are already isolated by separate network namespaces, in Flatpak too. Escape hatch: `apps.<name>.landlock = "off"` |
| legacy `unix:abstract=` buses passed in the environment (old IBus, ICE/`SESSION_MANAGER`) | abstract | blocked. The environment allowlist drops most of these already |
| launcher → sandbox signals (forwarding, ^C, `flatpak kill`) | outside → inside | none |
| kernel-generated signals (SIGCHLD, tty, pdeath) | not `security_task_kill` from the domain | none (`vm-process`, §8.10) |
| `kill(0, sig)` inside | own process group, all in the domain | none |
| Spawn portal sub-sandboxes | `flatnix-spawn` starts them outside the caller's domain, so they get their own sibling domain, decided like a normal launch of the caller's profile | parent and child cannot signal each other or use each other's abstract sockets directly. Zypak and pressure-vessel use fds and portal calls |

### 3.6 Signals: what scoping adds

flatnix always uses `--unshare-pid`, so a sandboxed process cannot name a
host pid with `kill(2)`. Signal scoping is defence in depth for processes
that are in the sandbox's pid namespace but outside its domain: a process
that joins it from outside (`flatpak enter`, `nsenter`) or a future
shared-pid mode (Spawn portal `--parent-share-pids`). It also covers
`F_SETOWN`/SIGIO. §8.1 explains why a pidfd of a host process is no test
case.

## 4. Effect on the threat model

* **New guarantee (stricter than Flatpak):** an app with `shared=network`
  cannot connect to abstract Unix sockets created outside its own
  launch. This covers the X server, legacy abstract D-Bus, IBus and ICE
  sockets, other sandboxes' abstract sockets, and any host service
  listening in the abstract namespace. X servers may admit any process of
  the user by uid; Xwayland under wlroots compositors may run without
  `-auth` (not tested: the VM tests use a standalone Xwayland with a
  cookie). The exception is §3.3.
* **New guarantee:** the sandbox cannot signal processes outside its
  domain, even with a pidfd.
* **X11 default narrowed:** the 234 `wayland` + `x11` Flathub apps lose
  X11 on Wayland sessions, except X11-only clients (§2.6). With Landlock
  this holds for network apps too. Without Landlock (older kernel,
  `landlock = "off"`), `wayland-preferred` still removes the bound socket
  and `DISPLAY`, but a network app can still reach the X server's abstract
  socket. The launcher warns at launch (§8.7), and `landlock = "require"` is
  the way to insist. Under `x11 = "deny"` a network app fails closed
  without Landlock.
* **Not covered: TCP X displays.** Everything above is about the local X
  server's Unix sockets. An X server that listens on TCP (`-listen tcp`,
  `ssh -X` forwarding on `localhost:60<n>`, a remote display) stays
  reachable for every network app, under `deny` too. It then still asks
  for its cookie, which an app with `home` or `host` access can read. The
  launcher warns at start when it finds such a listener (§8.8).
* **Unchanged:** apps granted X11 can still read the input of every X11
  client. Landlock adds no filesystem or network restriction (it handles
  no access rights). The launcher, bwrap and the proxy stay trusted. The
  kernel's Landlock is a new dependency, but not a new trusted userspace
  component.

## 5. Where the code is

* `modules/common-options.nix`: `x11`, `landlock`, `apps.<name>.x11` and
  `apps.<name>.landlock`. `modules/wrap.nix` and `lib/wrapPackage.nix`
  pass them through, with library defaults `wayland-preferred` and `auto`.
* `lib/mkprofile/flatnix_mkprofile/wrap.py`: the policy layer, the
  manifest fields, `options.x11` and `options.landlock`. `cli.py`: the
  report lines. `context.py`: socket-table rewriting
  (`apply_x11_policy`, `x11_fallback_applies`, `x11_policy_conflict`).
  `component.py`: the X11 client detection (§2.6).
* `launcher/profile.schema.json` and `launcher/src/profile.rs`: the
  options and the consistency check. `launcher/src/context/mod.rs`:
  `x11_policy_conflict` and `Context::apply_x11_policy`.
* `launcher/src/run/landlock.rs`: the syscalls and the scope decision (a
  pure function, unit-tested). `run/supervise.rs`: the child hook.
  `run/mod.rs`: the launch-time decision and the debug log.
  `run/fallback_x11.rs`: the report of X11 granted through `fallback-x11`
  while a compositor socket is live (§2.4).
  `bin/flatnix-run.rs`: the dry-run JSON. `run/sub.rs`: the domain of
  Spawn sub-sandboxes.
* `launcher/src/run/x11tcp.rs`: the TCP X display warning (§8.8): the
  `/proc/net/tcp{,6}` parser and the decision, both unit-tested.

## 6. Tests

**Unit (Rust):** the live `wayland-N` scan over a temporary runtime
directory (a listening socket counts; a stale socket file, a regular file,
`.lock` files, other names, `.flatpak/wl` and the tested display do not)
and the table of when the X11 fallback is reported (§2.4); the ABI gating table (ENOSYS, EOPNOTSUPP, ABI 5, ABI 6,
ABI 7 with debug); the scope decision from `(x11_allowed, display_local,
network, mode, bwrap_setuid)` to scopes or refusal; the 24-byte attribute
layout; profile validation of `options.x11` and `options.landlock`,
including inconsistent contexts; the TCP X display check (§8.8): IPv4 and
IPv6 rows of `/proc/net/tcp{,6}` (v4-mapped included), `LISTEN` against
other states, the port bounds 6000 and 6063 against 5999 and 6064,
malformed tables, `$DISPLAY` over TCP on this host, and the warning
decision (none with X11 granted, without the network or without a
listener; "an X server" with a local socket or a matching TCP `DISPLAY`,
"a service" otherwise), and the once-per-session record of cli sandboxes.

**Unit (Python, `lib-tests`):**

* the policy transform over the six Flathub database classes of §1;
  conditional `x11`; the report line for a user-granted `x11`; `replacePermissions`;
  `deny`; per-app keys by package name and by app ID;
* no grant and no toolkit settings for a detected Electron or Chromium
  runtime (§2.3); the report lines;
* X11 client detection (§2.6): the Wayland search over a fake store
  (marker in a program, plugins, links, any ELF file of the app's own
  package, bounds that make the search incomplete, a file the byte budget
  cut short is not cached, `dlopen()` names);
* the `.dynsym` imports: an undefined global connection call counts; a
  definition, a weak reference, a `.rodata` string and the X11 client
  libraries themselves do not;
* the X11 evidence in a program, in the package of a program it runs and
  in a library directly in its `DT_NEEDED` list, but not further down;
* when the detection runs and what it decides: kept only on evidence;
  Wayland code, no evidence or an incomplete search remove X11;
* small compiled programs. Rewritten: an xdg-shell client behind a wrapper
  script and a library, a program that `dlopen()`s that library through
  its `RUNPATH`, a package whose window code is a plugin under its `lib/`,
  a vendor layout whose script starts its program under `opt/` by a
  relative path, a program that links `libwayland-client` without
  xdg-shell, and a plain one. X11 kept (profile `flatpak`): a program that
  imports `XOpenDisplay` and a script that execs it. Rewritten as well: a
  program that links libX11 without opening a display, one that imports
  `XOpenDisplay` and carries xdg-shell code, a script that only names the
  X11 client in an environment value, and an X11 client in a package
  deeper than the search goes;
* the per-app key over the detection, and the report lines.

**Eval:** option types, per-app values reaching the profile, the default
visible in `eval-nixos`.

**VM `vm-x11-policy`** (headless sway and a standalone Xwayland with a
cookie, `DISPLAY` set), with test apps built with `replacePermissions`:

1. `wayland` + `x11`: the profile and `/.flatpak-info` say
   `wayland;fallback-x11`; inside, `DISPLAY` is unset and `/tmp/.X11-unix`
   is empty;
2. x11-only: X11 works (`xdpyinfo` through the bound socket) and the
   report has the X11 `NOTE`;
3. `apps.<name>.x11 = "flatpak"` keeps `x11`;
4. a `deny` variant: case 2 has no `DISPLAY`, and the report has the
   "will not start" `CHECK`;
5. a session without a Wayland display for the launch
   (`WAYLAND_DISPLAY` names no socket, or is unset while sway's socket is
   not `wayland-0`): case 1 gets X11 (fallback), and the launcher warns
   that sway's socket is live. No warning when `WAYLAND_DISPLAY` is set,
   for `x11 = "flatpak"` (the app declares `x11`, so nothing is scanned) or
   with `XDG_SESSION_TYPE=x11` (debug log only). That `x11 = "flatpak"`
   with X11 through `fallback-x11` logs at debug level only is covered by
   the `run::fallback_x11` unit test `assess_table`;
6. `--check-profile` and a launch refuse a hand-edited inconsistent
   profile (exit 125);
7. an app whose package ships a program that imports `XOpenDisplay` keeps
   X11 on the Wayland session (§2.6); a script-only app loses it. The
   other apps that declare Wayland ship an xdg-shell client in their own
   package.

**VM `vm-electron`**, with Xwayland available and the default
`wayland-preferred`:

* element-desktop (`wayland` + `x11`, rewritten), signal-desktop (with a
  user-granted `--socket=x11`, rewritten) and chromium (`wayland` + `x11`)
  start without an `--ozone-platform` argument, so each must pick Wayland
  itself. Each window must have `shell == "xdg_shell"`, not `xwayland`, in
  sway's tree, with `sandbox_engine org.flatpak`;
* the profile has no `x11`, no Ozone variables or arguments, and there is
  no `DISPLAY` inside.

**VM `vm-landlock`** (probe-based; `listener.py` and Xwayland running):

1. an app with network: the host listener's abstract socket and the X
   server's abstract socket are unreachable with `EPERM`. Negative
   control: `apps.<name>.landlock = "off"` reaches both;
2. same instance: an abstract server and client pair inside one sandbox
   with network still works;
3. two instances of one app with network: the second cannot reach the
   first's abstract socket (the §3.5 behaviour);
4. signals: a process that joins the sandbox's pid namespace from outside
   (root with `nsenter -p`, alice's uid) is outside the domain. `kill` and
   `pidfd_send_signal` from inside give `EPERM`, and with
   `landlock = "off"` the process dies. Inside, `kill` of the app's own
   child works;
5. X11 granted with network: `xdpyinfo` works and the dry-run JSON shows
   `scoped: ["signal"]`. Negative control: forcing the abstract scope
   makes libxcb fail with `EPERM` (the §3.3 evidence). X11 granted without
   network works with both scopes;
6. ssh-agent (`ssh-add -l` with `socket=ssh-auth`) and gpg-agent through
   path sockets;
7. `x11 = "deny"` with the network: the app cannot reach the X server's
   abstract socket; with `landlock = "off"` it can, and its launcher warns
   and the report has a `NOTE`;
8. TCP X displays: §8.8.

**VM `vm-landlock-unavailable`** boots the 6.12 or later test kernel with
`security.lsm` without `landlock`. Apps start, each launch warns "not
using Landlock" and names `lsm=` (an app with `landlock = "off"` does
not), and `landlock = "require"` and an `x11 = "deny"` app with the
network exit 126 with an error that names the same cause.

**Regression:** every VM test runs with Landlock on by default:
`vm-sockets` (PulseAudio, PipeWire, X11 cookie, a11y), `vm-process`
(signal forwarding, ^C, ^Z and job control, exit status), `vm-sandbox`
(bwrap under the domain, the D-Bus proxy, the probe invariants),
`vm-wayland` (security context), `vm-electron`, `vm-strict` and
`vm-basic`. The probe's `PARITY.md` expectations cover the
abstract-socket rows.

## 7. Possible follow-ups

* A path `DISPLAY` for X11 apps with network: rewrite `DISPLAY` to
  `unix:/tmp/.X11-unix/X<n>`, whose full-path form makes libxcb skip the
  abstract attempt. Such apps could then keep abstract scoping (§3.3). It
  needs the filtered Xauthority entries written with an empty display
  number (path displays look up number `0`), and it breaks clients that
  parse `DISPLAY` themselves. It needs VM evidence across toolkits first.
* `landlock = "require"` instead of `"auto"` as the default. `auto` keeps
  older kernels working.
* A signal-only domain for the D-Bus proxy.

## 8. Implementation notes and VM test results

### 8.1 Signal test

A pidfd of a host process sent into the sandbox does not test Landlock.
The kernel refuses the signal before Landlock is asked: `pidfd_send_signal`
requires the target to be in the caller's pid namespace or a descendant
(`access_pidfd_pidns`), so a host process gives `EINVAL` whether or not
Landlock is active. With `--unshare-pid` always on, a sandbox can neither
name nor pidfd-signal a host process. What signal scoping adds is
protection against processes that are in the sandbox's pid namespace but
outside its domain (`flatpak enter`, `nsenter`, a future shared-pid Spawn
portal). `vm-landlock` tests exactly that (§6, item 4).

### 8.2 Runtime overrides can grant

`runtimeOverrides` files can grant, unlike Flatpak and Flatseal override
files, which are restricted to narrowing. The launcher therefore applies
the X11 policy again after the runtime overrides, before the Flatpak
override files, and once more after them (`Context::apply_x11_policy`),
and writes `/.flatpak-info` from that context. The Flatpak override files
narrow the context the policy produced, so removing `wayland` there cannot
turn the resulting `fallback-x11` back into `x11`. The profile itself is
still refused when it contradicts its policy.

### 8.3 The `policy:x11=<mode>` layer

The layer is only recorded when the policy changed the context, so the
layers of the 2992 `wayland` + `fallback-x11` apps are unchanged.

### 8.4 Report actions

`fallback-x11` without `wayland` gets `no-display` under
`wayland-preferred` too (`CHECK: fallback-x11 without wayland`).

### 8.5 Apps that declare Wayland but need X11

Flathub's `wayland` + `x11` without `fallback-x11` means "X11 even on
Wayland", and `wayland-preferred` rewrites exactly that signal. A VM run
of real nixpkgs apps with matching Flathub IDs found GTK 3 and 4, Qt 5 and
6, Electron, Chromium and Wine's Wayland driver fine. Java AWT/Swing apps,
however, exit (`HeadlessException`) or run headless without a window, and
an SDL app that selects SDL's x11 driver fails to initialise. Two Flathub
apps also force an X11-only backend in their own `environment`
(`GDK_BACKEND=x11`, `ELECTRON_OZONE_PLATFORM_HINT=x11`).

The toolkit is not visible from the closure: JVM and SDL closures contain
libwayland too, and a list of runtimes would be per-tool knowledge, which
§0 rules out. A backend variable set to X11 is visible, and the toolkits
that read them are few and stable. So:

* the default stays `wayland-preferred`;
* every rewritten app gets a report line: a `NOTE` when the build found
  Wayland window code, else (and when you granted the `x11`) a `CHECK`;
* the X11 client detection (§2.6) keeps X11 only when what the app runs is
  an X11-only client (an X11 connection call imported, no Wayland window
  code in a complete search: X11-only programs, Java on an X11-only JRE),
  or when its environment or a wrapper sets a toolkit's backend variable
  to X11 (nixpkgs' ppsspp, the two Flathub apps above). In every unclear
  case the app loses X11;
* apps that have a Wayland backend but force X11 in their own code, and
  the X11 apps the detection cannot see through (Python apps, nixpkgs'
  GTK-linked OpenJDK, the Steam client), are the documented exception. They need
  `apps.<name>.x11 = "flatpak"`, or `x11 = "flatpak"` globally
  ([Apps that need X11](apps.md#apps-that-need-x11)).

### 8.6 Conditional Wayland

A context with `--socket-if=wayland:<cond>` and `--socket=x11` counts as
having `wayland`, in both policy implementations and both consistency
checks. The profile writes such a grant as `if:wayland:<cond>` without the
bare name. With `if:wayland:has-wayland`, the rewritten `fallback-x11` is
its exact complement. Treated as x11-only, the app would keep raw X11 and
get Wayland at launch as well, and under `deny` the report would claim it
will not start.

### 8.7 X11 withheld from a network app without Landlock

The policy alone does not keep a network app off the X server's abstract
socket (`@/tmp/.X11-unix/X0`), and wlroots' Xwayland may accept local
clients without a cookie (§4). So:

* Under `x11 = "deny"` with `shared=network`, `landlock = "auto"` acts as
  `require`: the launch fails with exit 126 without Landlock. This also
  holds on older kernels (before 6.12, or Landlock not in `lsm=`), because
  `deny` is an explicit opt-in that promises no X11 at all, and without
  the abstract scope a network app can still reach the X server. Failing
  open would break that promise silently. The promise covers the local X
  server's Unix sockets; TCP X displays are the documented exception
  below. The error names the explicit escape hatch
  `apps.<name>.landlock = "off"`.
* The rule applies whether or not the host runs an X server: the launcher
  cannot tell reliably, because Xwayland may start on demand.
* The default `wayland-preferred` is unaffected; it warns. Under any
  policy but `flatpak`, a launch that withholds X11 from a network app
  while `DISPLAY` names a local display and no abstract-socket scope
  applies prints a warning, and the report has a `NOTE` for
  `landlock = "off"`.

### 8.8 TCP X displays

A VM run started a second Xwayland with `-listen tcp` and the user's
cookie file. Every network app under `deny` (and under
`wayland-preferred`) could open `127.0.0.1:6006`, while
`@/tmp/.X11-unix/X6` gave `EPERM`. With `--filesystem=home` or `host` the
app read the cookie and `xdpyinfo` over TCP worked: full X11 under
`deny`. Without home access the X server refused it.

Landlock's TCP rules (ABI 4) are an allow-list of ports, so excluding the
X11 range would mean listing every other port. flatnix does not do that.
Instead the threat model (§4), the option text and
[security-tradeoffs.md](security-tradeoffs.md) §2.2 describe the gap, the
manifest has `x11.tcpWithHome`, and the report has a `NOTE` for apps that
withhold X11 with the network and `home` or `host` access. Current Xorg and
Xwayland do not listen on TCP by default.

The build cannot see whether a host exposes the gap, so the launcher
checks at start (`launcher/src/run/x11tcp.rs`). Still in the host network
namespace, it reads `/proc/net/tcp` and `/proc/net/tcp6` for sockets in
state `LISTEN` on ports 6000 to 6063. This covers `-listen tcp` and sshd's
X11 forwarding on `localhost:6010` and up. If the app is not granted X11
and shares the network, it warns once, under every `x11` mode, and starts
the app anyway. A listener counts as an X server when display n also has
`/tmp/.X11-unix/X<n>` or `$DISPLAY` names display n over TCP on this host.
For any other listener (TensorBoard on 6006, pprof on 6060) the warning
says "if it is an X server". An unreadable table is logged with
`FLATNIX_DEBUG=1` and skipped. A listener that starts after the app, and
an X server on another host, are not seen. A cli sandbox, which tools
such as `git` start many times, warns once per login session for the same
listeners.

`vm-landlock` asserts the behaviour (TCP reachable; the cookie decides) so
that the documentation stays true, and the warning: an X server for
`denynet` and `denyhome`, the softer wording for bare listeners on
`127.0.0.1:6040` and `[::1]:6041` (the latter only in `/proc/net/tcp6`),
nothing before a listener exists or after it stops, and nothing for apps
granted X11 or without the network.

The NixOS module warns at evaluation when a host option opens such a
listener: sshd with `services.openssh.settings.X11Forwarding = true`, or
`-listen tcp` in `services.xserver.displayManager.xserverArgs` that no
later `-nolisten tcp` turns off, as Xorg reads them in order
(`warnHostX11Exposure`, checked by `eval-host-x11-tcp`).
`services.xserver.enableTCP` only drops `-nolisten tcp` and opens no
listener on its own, so it does not warn. NixOS puts its `-nolisten tcp`
after the user's arguments, so `-listen tcp` without `enableTCP` (or
`lib.mkAfter`) opens none either and does not warn.

### 8.9 The consistency check parses like Flatpak

Both `x11_policy_conflict` implementations parse the socket list with
Flatpak's `from_strv` semantics: a bare name followed by `if:` is a
conditional grant only. Matching names as strings would let a
hand-written profile with `fallback-x11`, `if:fallback-x11:<cond>`,
`wayland` and `x11` pass, because the bare name would look like an
unconditional `fallback-x11`. That would be harmless (the launcher's
`apply_x11_policy` rewrites it, and `/.flatpak-info` comes from the
result), but the check is meant to agree with Flatpak.

### 8.10 Landlock and bwrap's set-up

bwrap's set-up under the domain (mounts, `pivot_root`, user namespaces)
and kernel-generated signals are covered by every VM test, which all run
with Landlock (6.18 kernel), in particular `vm-process` (signal
forwarding, job control). Whether Xwayland under sway runs without
`-auth` did not need testing: the tests use a standalone Xwayland with a
cookie, and Landlock refuses the abstract socket before any
authentication.
