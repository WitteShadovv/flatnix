# X11 policy and Landlock IPC scoping

This document describes two features that only help together:

* **(a) X11 policy.** An option decides whether an app that can use
  Wayland keeps X11. The default, `wayland-preferred`, takes X11 away from
  apps that declare Wayland support.
* **(b) Landlock IPC scoping.** The launcher puts the sandbox in a
  Landlock domain that scopes abstract Unix sockets and signals.

An app with `--share=network` shares the host's network namespace and
every abstract Unix socket in it. That includes the X server's
`@/tmp/.X11-unix/X0`. Without the scope, taking the X11 socket away would
not stop such an app from talking to the X server
(`tests/probe/PARITY.md`: "the X11 abstract socket is reachable wherever
the host net namespace is shared").

Section 8 has implementation details and what the VM tests found.

## 0. Constraint: no per-app knowledge

flatnix knows nothing about specific apps or tools, in code, data files or
module defaults. Every rule below uses only these generic signals:

* The app's own declared permissions (`sockets=wayland`, `x11`,
  `fallback-x11`, `shared=network`).
* What the app's package and environment select at run time. This is the
  code it runs and the toolkit backend variables that its wrappers or its
  own environment set to X11 (§2.6). The table there lists toolkit
  variables and no apps.
* Launch-time facts: whether `$WAYLAND_DISPLAY` is a socket (Flatpak's
  `has-wayland`), the shape of `$DISPLAY` and the kernel's Landlock ABI.
* Options the user sets: `security.flatnix.x11`,
  `security.flatnix.landlock` and their per-app forms `apps.<name>.x11`
  and `apps.<name>.landlock`.

The policy never adds a grant. It sets no toolkit variables or arguments
such as `ELECTRON_OZONE_PLATFORM_HINT`, `NIXOS_OZONE_WL` or
`--ozone-platform-hint=auto`. It does not grant `wayland` to x11-only apps
detected as Electron or Chromium. Both would need knowledge of particular
toolkits (§2.3).

`lib/data/` has no entries for either feature. The VM tests use real apps
(element-desktop, signal-desktop, chromium) as fixtures only. The
documentation explains the options and lists no per-app presets.

## 1. Numbers from the Flathub database

Source: the x86_64 contexts of `db/flathub-permissions.json`, in the
snapshot generated 2026-12-13T12:11:32Z with 4197 apps. Later snapshots
differ slightly. "EOL" means the entry has an `eol` key.

| Declared sockets | Apps | Not EOL | With `network` | Electron/Chromium base | Effect of `wayland-preferred` |
|---|---:|---:|---:|---:|---|
| `wayland` + `fallback-x11` | 2000 | | | 146 | none (already no X11 on a Wayland session) |
| `wayland` + `x11` + `fallback-x11` | 992 | | | 30 | none: `fallback-x11` overrides `x11` (flatpak-metadata(5), `Context::compute_allowed`) |
| `wayland` + `x11` | 234 | 130 | 188 | 38 | `x11` becomes `fallback-x11`, so no X11 on a Wayland session. The report says so. Kept only for an X11-only client without Wayland window code (§2.6) |
| `x11` only | 907 | 710 | 584 | 110 | keeps X11, report `NOTE` (§2.3) |
| `fallback-x11` + `x11`, no `wayland` | 2 | | | | `CHECK`: no display on a Wayland session, as with Flatpak |
| `wayland` only | 5 | | | | none |
| no display socket | 57 | | | | none |

Under Flatpak, 1141 Flathub apps keep X11 on a Wayland session. With
`wayland-preferred` that drops to 907, plus those of the 234 whose nixpkgs
packages show X11-only evidence and no Wayland window code. The build
decides that per package (§2.6). With `deny` it is 0 for local displays.
TCP X displays stay reachable for network apps (§8.8).

2593 apps (62 %) share the network. For these, (b) closes the host
abstract-socket namespace, including the X server, whether X11 was granted
or not.

## 2. X11 policy

### 2.1 Options

```nix
security.flatnix.x11 = "wayland-preferred";   # "flatpak" | "wayland-preferred" | "deny"
security.flatnix.apps.<name>.x11 = null;      # null = use the global value
```

* `flatpak`: the permissions as declared, as in Flatpak.
* `wayland-preferred` (default): an app whose final context grants
  `wayland` never gets X11 while a Wayland display exists. An app whose
  programs are X11-only clients is the exception and keeps its X11 as
  declared. That needs a complete search without Wayland window code and
  an imported X11 connection call (§2.6). Apps without `wayland` keep
  their X11 grant. The report has a line for each of these cases (§2.5).
* `deny`: no X11 socket and no `DISPLAY` for any app. Apps without
  `wayland` get a `CHECK` that they will not start. An X server that
  listens on TCP stays reachable for network apps (§8.8).

The per-app key works like every other `apps.<name>` key. It is a package
name at evaluation time or an app ID at build time.

The per-app key is the only switch.
`apps.<name>.permissions = [ "--socket=x11" ]` is still subject to the
policy. To give an app raw X11, set `apps.<name>.x11 = "flatpak"`. When a
user layer granted `x11` and the policy then rewrote it, the report's
line says so ("this includes the x11 granted in
apps.<name>.permissions").

### 2.2 Where the policy is applied

`build_permissions()` has a layer after the user layers and before the
post-merge filters (architecture.md §5.3 item 5):

```text
flathub|strict|empty → nix-overrides → nix-electron/chromium → module:apps.<key>…
  → policy:x11=<mode>
```

The profile (`permissions.context.sockets`), `/.flatpak-info [Context]` and
the report are all written from this final context, so they always agree.
The launcher writes `/.flatpak-info` from the profile.

The transformation works on the context's socket table with Flatpak
semantics:

| Mode | App has `wayland` (unconditionally or `--socket-if`, §8.6) | Action |
|---|---|---|
| `flatpak` | either | none |
| `wayland-preferred` | yes | an unconditional `x11` is removed and `fallback-x11` is added. A conditional `x11` is removed. Only user permissions can have one, as the Flathub database has none. An X11-only client without Wayland window code (§2.6) is left alone and gets a `NOTE` |
| `wayland-preferred` | no | none, `NOTE` |
| `deny` | either | `x11` and `fallback-x11` are removed. `CHECK` when no `wayland` remains |

#### Rewrite to `fallback-x11`, do not drop

Flatpak's `fallback-x11` already means what the policy needs. It grants
X11 only `if:!has-wayland`, evaluated at launch. flatnix ports it in
`Context::compute_allowed` (`launcher/src/context/mod.rs`).

* On a Wayland session the app gets no X11. The `/tmp/.X11-unix` tmpfs is
  empty and `DISPLAY` is unset (`x11::add_x11_args(allowed=false)`).
* On a pure Xorg session the app still starts with X11, as it would under
  Flatpak with `fallback-x11`. X11 is the only display there, and any
  client of the session can already snoop on it.
* The launcher needs no new semantics. It uses the existing `has-wayland`
  evaluator.

Dropping both `x11` and `fallback-x11` would leave the 234 affected apps
without any display on an Xorg session. It would not improve security,
because nothing better than X11 exists there. Use `deny` if you want X11
gone on every session.

### 2.3 Electron and Chromium apps

The policy treats them like every other app. It rewrites their own `x11`
grant and adds nothing.

* **No Ozone settings.** Electron 38 and Chromium 140 and later default to
  `--ozone-platform=auto` and pick Wayland on their own when
  `WAYLAND_DISPLAY` is set. `vm-electron` starts element-desktop,
  signal-desktop and chromium without any Ozone flag and checks for an
  `xdg_shell` window. Some older apps use Wayland only when told to. Give
  them the variable or argument with `apps.<name>.environment` or
  `apps.<name>.permissions`.
* **The session type follows the sockets.** Chromium up to 156 (Electron
  up to 45) chooses its Ozone platform from `XDG_SESSION_TYPE` alone. An
  app without X11 would pick X11 on a session whose type is `tty` or
  unset. An x11-only app would pick Wayland on a Wayland session. Both
  exit at start. So the launcher sets `XDG_SESSION_TYPE` to the only
  display the sandbox has (architecture.md §6.6 step 6). This describes
  the sandbox and applies to every app. Chromium 157 does the same itself.
* **No upgrade of x11-only apps.** An x11-only app keeps X11 under
  `wayland-preferred` (report `NOTE: X11 app`) and has no display under
  `deny`, whatever its runtime. You can grant Wayland with
  `apps.<name>.permissions = [ "--socket=wayland" ]`. The policy then
  rewrites its `x11` like any other app's.

The `ELECTRON_DISABLE_SANDBOX`/`--no-sandbox` rule (architecture.md §8.3)
is separate, and the policy does not use it.

### 2.4 Launcher

* `options.x11` (`"flatpak" | "wayland-preferred" | "deny"`) is part of
  the profile schema and `profile.rs`. `--check-profile` and every launch
  refuse (exit 125) a profile whose context contradicts it. That is `x11`
  or `fallback-x11` under `deny`, or unconditional `x11` next to `wayland`
  under `wayland-preferred`. The launcher does not repair such a profile,
  so the profile and `/.flatpak-info` never diverge. `lib-tests` runs
  `--check-profile` on every generated profile.
* `runtimeOverrides` files can grant X11. So the launcher applies the X11
  policy again after all overrides (`Context::apply_x11_policy`) and
  writes `/.flatpak-info` from that context (§8.2). Flatpak and Flatseal
  override files can only narrow (architecture.md §6.11). If an override
  removes `wayland`, an app with `fallback-x11` has no display on a
  Wayland session. Flatpak behaves the same way.
* `has-wayland` is Flatpak's test: `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`
  (`wayland-0` when unset) is a socket, or `WAYLAND_SOCKET` is set.
* `FLATNIX_DEBUG=1` logs `x11: policy=<mode> has-wayland=<b> allowed=<b>
  live-wayland=<sockets>`. `<sockets>` is a comma-separated list, `none`,
  or `unchecked` when the scan below does not apply.

The launcher also looks for a compositor the environment does not name. It
does so when X11 was granted only through `fallback-x11`, `DISPLAY` names
an X server and `has-wayland` is false. It lists the `wayland-N` sockets
directly in `$XDG_RUNTIME_DIR` (not `.flatpak/wl`, at most 32) and keeps
those that accept a `connect()`. Other launches do no extra I/O.

If one is live, the launch environment lacks the session's
`WAYLAND_DISPLAY`. This happens when an activation environment imported
only `DISPLAY` or the compositor is on `wayland-1`. The app keeps X11.
Under `wayland-preferred` the launcher warns, names the live sockets and
says how to import the variable. Under `flatpak`, or with
`XDG_SESSION_TYPE=x11` (a nested compositor on an X11 session), the
message is only logged with `FLATNIX_DEBUG=1` (security-tradeoffs.md
§2.1).

### 2.5 Report

The manifest has `x11: {mode, effective, action, …}`. `effective` is the
policy the profile carries (`options.x11`). `detection` holds the result
of §2.6 where it ran. `action` is one of:

* `none`
* `fallback` (rewritten)
* `kept-x11-only`
* `kept-x11-client` (§2.6)
* `kept-fhs-declared`, an FHS-mode app under `fhs.x11 = "declared"`, which
  skips §2.6 (security-tradeoffs.md 2.4)
* `denied`
* `no-display`

`cli.py` prints:

* `NOTE: X11 app: can read input of other X11 apps (as under Flatpak). Consider a
  Wayland-capable alternative or x11 = "deny"` under `wayland-preferred`
  with `action = kept-x11-only`.
* `CHECK: X11 denied and no Wayland socket: the app will not start` under
  `deny`.
* `CHECK: fallback-x11 without wayland: no display on a Wayland session`
  for `no-display` under the other policies.
* `NOTE: X11 denied (x11 = deny)` for an app that keeps `wayland`.
* `NOTE: x11 -> fallback-x11 (wayland-preferred): …` for rewritten apps,
  with the file that showed Wayland window code (§2.6). The app most
  likely opens a Wayland window. Without that search, and for an `x11` the
  user granted, it is a `CHECK`, because such an app may need X11 (§8.5).
* `CHECK: X11 removed (wayland-preferred): no Wayland window code found,
  but …` for a rewritten app where §2.6 found neither Wayland window code
  nor X11-only evidence, or could not complete its search.
* `NOTE: X11 kept: <program> uses X11 (imports <symbol>) and has no
  Wayland client code: …` when §2.6 kept the X11 of an app that declares
  Wayland.
* `NOTE: X11 withheld, but landlock = off with the network: the X
  server's abstract socket stays reachable` when the policy withholds X11
  from an app with `shared=network` and its `landlock` is `off`.
* `NOTE: landlock = off with the network: …` (manifest `x11.network`) for
  every other app with `shared=network` and `landlock = "off"`, also
  without X11. There are no IPC scopes then, so the host's abstract unix
  sockets stay reachable, as under Flatpak.
* `NOTE: X11 withheld, but network + home access: …` (manifest
  `x11.tcpWithHome`) when the policy withholds X11 from an app with
  `shared=network` and `filesystems=home` or `host`. An X server that
  listens on TCP stays reachable, and the app can read the X authority
  cookie (§8.8). The launcher warns at start when it finds a listener on
  TCP ports 6000 to 6063.
* `NOTE: X11 + network: abstract-socket scoping off (Landlock scopes
  signals only, Flatpak scopes neither)` from §3.3.

Anything that is the same as under Flatpak is a `NOTE`. Anything that may
leave the app without a window is a `CHECK`. `X11 denied`,
`fallback-x11 without wayland` and `X11 removed` also put the app on the
report's `Likely not to start:` line.

### 2.6 X11 client detection

Some apps declare `wayland` + `x11` on Flathub although their programs
cannot open a Wayland window. Examples are Java AWT/Swing apps, X11-only
clients and old builds of other toolkits. Under §2.2 they lose their only
display on a Wayland session (§8.5). Others carry Wayland code, but their
package's wrapper or their own environment selects the toolkit's X11
backend. nixpkgs' ppsspp sets `SDL_VIDEODRIVER=x11`, for example.

So the build checks per app whether what the app runs is an X11-only
client or is forced to X11. It keeps the app's X11 only on such evidence.
In every unclear case the app loses X11 as in §2.2. Under the opt-in
`fhs.x11 = "declared"`, FHS-mode apps skip the detection and keep their
declared X11 (security-tradeoffs.md 2.4).

A search that cannot finish and a program that cannot be read remove X11.
There are three cases where the detection fails open, which
[Security](#security) describes.

#### When

The detection runs only where the answer changes the result:

* The effective policy is `wayland-preferred`.
* No `apps.<name>.x11` is set. The per-app key always wins. An explicit
  `"wayland-preferred"` there rewrites without asking.
* The context has `wayland` with an `x11` that `fallback-x11` does not
  already override (`x11_fallback_applies`).

It never runs for x11-only apps, the 2992 `wayland` + `fallback-x11` apps,
`flatpak` or `deny`. It never adds a grant. An app keeps at most the X11
it declared.

#### Rule

The app keeps its X11 if and only if one of these holds:

* **Forced X11.** The app is forced to X11, whatever Wayland code it
  carries. Either its environment or a wrapper it runs *forces an X11
  backend* (see "X11 forced by a wrapper or the app's environment" below).
  Or a program it runs selects Qt's xcb platform in its own code and Qt's
  xcb platform plugin is there (see "X11 forced in a program's own code"
  below).
* **X11-only client.** All three of:
  1. *No Wayland window code* is found in what it runs (the search below).
  2. That search was *complete*. No bound of it left anything out.
  3. There is *X11-only evidence*: a program it runs *imports an X11
     connection call*. The import may also be in an ELF file of that
     program's package or in a library directly in its `DT_NEEDED` list.

Then the manifest's action is `kept-x11-client`. The profile's
`options.x11` is `flatpak`, so the launcher's own policy pass and its
consistency check keep X11 too. The report says one of:

* `NOTE: X11 kept: <program> uses X11 (imports <symbol>) and has no
  Wayland client code`
* `NOTE: X11 kept: <wrapper> sets <NAME>=<value>, which selects X11
  whatever Wayland code the app has`

`<wrapper>` is the desktop entry when the value comes from its `Exec`
line, and `the app's environment` when it comes from the profile. For a
program that sets it in its own code, the line names the program and says
`sets QT_QPA_PLATFORM=xcb in its own code`.

Otherwise the action is `fallback` (X11 becomes `fallback-x11`) and the
report says why:

* `x11 -> fallback-x11 … (Wayland client support: <file>)` when Wayland
  window code was found.
* `X11 removed (wayland-preferred): no Wayland window code found, but no
  X11-only evidence either. If the app shows no window, set
  apps.<name>.x11 = "flatpak"` otherwise. When a bound cut the search
  short, the line says "the search was incomplete, so X11-only evidence
  does not count" instead.

#### Wayland window code

A file can open a Wayland window when its `.rodata` holds the interface
name `xdg_wm_base`. That is the xdg-shell protocol code that
wayland-scanner generates. Every program or toolkit that creates toplevel
windows carries it: GTK 3 and 4, Qt 6's `libQt6WaylandClient`, SDL 3,
GLFW, mpv, Blender, Electron and Chromium with their bundled libwayland,
and Wine's `winewayland.so`.

Linking `libwayland-client` is not enough. Libraries such as
libva-wayland, Mesa's EGL and KDE's KGuiAddons link it for buffers, EGL or
the clipboard and never open a window. The core protocol's `wl_shell` is
in every `libwayland-client` and says nothing. The pre-stable `xdg_shell`
(v5) and `zxdg_shell_v6` do not count, because current compositors do not
offer them.

The marker also matches code that is not a client. wayland-scanner emits
the same table for the compositor side, and GStreamer's GL library carries
it for its Wayland sink. Such matches only remove X11, which is the safe
direction.

#### Where it is searched

`ExecScanner.wayland_window` in `component.py` searches these files. It is
bounded like the desktop-component scan of architecture.md §5.1.1.

1. **Programs.** The group's bins and the Exec targets of its desktop and
   autostart entries. Also the store programs that their wrapper scripts and
   binary wrappers *run*, up to four hops.
   * In a script, that is a store path in command position
     (`exec /nix/store/...`, the meaning of `Hit.exec`,
     [spawn.md](spawn.md) §6.5).
   * In a binary wrapper, it is the first argument of the `makeCWrapper`
     command that makeBinaryWrapper embeds in it. Without that command, it
     is every C string of the wrapper. That is a superset and includes
     `--set-default` values.
   * A program that a wrapper only names in an environment value
     (`export X=/nix/store/...`, `JAVA_HOME`) or an argument is not
     followed as a program.
   * FHS mode has its own rules, see below.
2. **Libraries.** The `DT_NEEDED` closure of every ELF file reached. Also
   the libraries an ELF file names for `dlopen()` in its `.rodata`
   (`lib*.so[.N]`, also as a store path) that resolve in its own
   `RUNPATH`. sdl2-compat loads `libSDL3.so.0` this way.
3. **Packages.** For each package that a file of 1 or 2 belongs to, with
   closures as in 2 and links followed into the store:
   * every ELF file of the package of a program of 1, eight levels down.
     These are the app's own packages. Vendor builds start their real
     program by a relative path (`"$HERE/brave"`).
   * the shared objects under `lib/` of the package of a library of 2,
     four levels down. These are the backends and plugins a toolkit loads
     from its own package, such as Qt 6's `libQt6WaylandClient.so`.
4. **Paths a wrapper names.** The shared objects a wrapper of 1 names in a
   script's text or a binary wrapper's `makeCWrapper` command, with their
   closures as in 2. The `RUNPATH` strings of an ordinary program do not
   count.
   * a library (`LD_PRELOAD`)
   * every shared object under a directory with a `lib`, `lib32`, `lib64`
     or `libexec` component, four levels down (`LD_LIBRARY_PATH`,
     `QT_PLUGIN_PATH`, `GIO_EXTRA_MODULES`, `PYTHONPATH`). A bare store
     root counts as its `lib/`.

   The variable's name does not matter. This is how the search finds a
   Qt 5 app's Wayland platform plugin, because qtwayland 5's
   `libxdg-shell.so` is only on `QT_PLUGIN_PATH`. It also finds Eclipse's
   SWT, which loads GTK 3 from `LD_LIBRARY_PATH` at run time. Such a
   library may never be loaded, but finding the marker in it only removes
   X11.

The first file with the marker ends the search. The manifest's
`x11.detection.evidence` records the chain to it.

**Programs in FHS mode** (architecture.md §5.10). The launcher is the
package's bubblewrap script, which never runs in the sandbox. The search
uses the program its runScript runs instead. That is the program word of
each `exec` line of the launcher's own `/init` (`fhs.init_programs`),
resolved as inside the FHS root.

* An absolute path is followed through the root's links. An absolute link
  outside the store starts again at the root, and `..` stays in it.
* A bare name is looked up in the root's `/usr/bin` and `/usr/sbin`.
* A store path is itself.

`runScript = "/bin/<name>"`, as nixpkgs writes it for vendor builds, then
reaches the program the root links to its package. Some words leave the
launcher as it is, which gives no evidence. These are a word with a shell
expansion, a name the root does not have and a target outside the store.

These searches start from the same programs (security-tradeoffs.md 7.4):

* the search for a FileChooser portal client (security-tradeoffs.md 4.14)
* the search for 32-bit programs (security-tradeoffs.md 1.3)
* the Chromium/Electron engine detection ([spawn.md](spawn.md) §6.5)
* the privileged-Wayland-client signal of the desktop-component detection
  (architecture.md §5.1.1)

**Libraries in FHS mode.** A program finds most of its libraries through the
FHS root's `ld.so.cache` instead of a `RUNPATH`. A vendor build links GTK 3
or Qt from `targetPkgs`, which the root holds under `/usr/lib`. A name the
`RUNPATH` does not resolve is looked up in the directories of the root's
`ld.so.conf`, in its order. These are `/lib`, `/usr/lib` and their 64-bit,
triplet and 32-bit variants. The root's links are followed as above. A
`DT_NEEDED` name that resolves in neither place cuts the search short. The
search is then incomplete, and X11 is not kept on X11-client evidence. A
`dlopen()` name may be optional and does not cut it.

#### X11-only evidence

`ExecScanner.x11_client` and `elf_imports` decide what counts. They read a
file's dynamic symbol table (`.dynsym`, the symbols the dynamic linker
resolves). The file is evidence when it imports, as an undefined global
symbol, one of the calls that open the connection to an X server:

| Library | Calls |
|---|---|
| Xlib | `XOpenDisplay` |
| XCB | `xcb_connect`, `xcb_connect_to_display_with_auth_info` |
| X Toolkit (opens the display itself) | `XtOpenDisplay`, `XtOpenApplication`, `XtVaOpenApplication`, `XtAppInitialize`, `XtVaAppInitialize`, `XtInitialize` |

These are the protocol libraries' own entry points. xterm and xclock call
only `XtOpenApplication`, xeyes only `XtAppInitialize`, and OpenJDK's
`libawt_xawt.so` calls `XOpenDisplay`.

These are no evidence:

* a file that *defines* one of the calls. It is an X11 client library.
  libX11 calls libxcb's `xcb_connect`, and libXt calls `XOpenDisplay`.
* weak references, because those calls are optional
* a name in `.rodata` only
* a file without section headers or `.dynsym`

The files that may carry the evidence are, in this order:

1. The programs of item 1 of the search (exec targets only, four hops).
2. The libraries directly in the `DT_NEEDED` list of an ELF program of 1,
   but not their own dependencies. Mesa's and libglvnd's GL libraries link
   libX11 into Wayland programs. A direct `DT_NEEDED` on libX11 or libxcb
   is no evidence either, because those libraries define the calls.
3. The ELF files of the packages of the programs of 1. Examples are a
   JDK's `libawt_xawt.so` next to its `java` launcher and a vendor build's
   program under `opt/`.

This is broader than the code the app runs. Any ELF file of such a package
counts, also one of another program in it. nedit's evidence is its `nc`, for
example. So does any ELF file of a runtime an exec target belongs to, such
as a JRE. A script's conditional command (`then /nix/store/…/bin/xmessage`)
is an exec target too. The package's author decides all of these files, so
this is no weaker than trusting the package's declared X11 (see
[Security](#security)). What a wrapper only names (item 4 of the search) is
never evidence.

This search runs only after a complete Wayland search found nothing, and
it covers a subset of what that search read. So its own bounds (the 8000
files per app, the per-package listing) can only lose evidence, which
removes X11.

#### X11 forced by a wrapper or the app's environment

Toolkits choose their display backend from an environment variable. A
program with such a variable set to X11 uses X11 on a Wayland session too,
even when its toolkit has a Wayland backend. Without X11 it has no display
("Unable to initialize SDL: x11 not available").
`ExecScanner.x11_forced` and `wrapper_backend_env` in `component.py` look
for these variables:

| Variable | Toolkit | List separator | X11 backend |
|---|---|---|---|
| `SDL_VIDEODRIVER` | SDL 2 and 3 | `,` | `x11` |
| `SDL_VIDEO_DRIVER` | SDL 3 | `,` | `x11` |
| `GDK_BACKEND` | GTK 3 and 4 | `,` | `x11` |
| `QT_QPA_PLATFORM` | Qt 5 and 6 | `;` | `xcb` |
| `ELECTRON_OZONE_PLATFORM_HINT` | Electron | none | `x11` |

A value counts when every entry of its list is the X11 backend. Case does
not matter, and options after a colon (`xcb:nomitshm`) are ignored.
`wayland,x11`, `xcb;wayland` or an empty value let the toolkit pick
Wayland and do not count.

The value that counts is the one the program at the end of the chain gets.
The chain is that of item 1 of the search: wrapper scripts, binary
wrappers and the store programs they exec, four hops. The value is built
in this order:

1. The app's own environment, the profile's `environment` (Flathub's
   `--env` and `apps.<name>.permissions`). The launcher sets it before the
   first program runs.
2. The `env NAME=value`, `env -u NAME` or `env -i` of a desktop entry's
   `Exec` line.
3. Each wrapper's settings in the order of its text. An inner wrapper's
   apply after an outer one's.

In a script, an assignment with a literal value sets the variable:
`export NAME='x11'` (makeShellWrapper's `--set`), `NAME=x11` or
`NAME=x11 exec ...`. A default of the variable itself keeps the value it
has (`${NAME-'x11'}`, makeShellWrapper's `--set-default`, or
`${NAME:-x11}`). Any other expansion and `unset NAME` clear it.

In a binary wrapper, the embedded makeCWrapper command counts.
`--set 'NAME' 'value'` sets the variable, `--set-default` keeps the value
it has and `--unset` clears it.

A default alone does not count. The launcher passes the host's environment
as Flatpak does, so a value set in the session wins over it.
`QT_QPA_PLATFORM=wayland` is common on wlroots setups, and the build
cannot know the session. An assignment in a branch of a conditional counts
as if it were unconditional. One in a comment does not count.

In FHS mode the chain starts at the program the launcher's runScript runs
in the FHS root (item 1). A wrapper of that program counts as it does
outside FHS mode. The launcher's own `/etc/profile` sets no backend
variable.

The search does not see a backend that a program selects in its own code
(`gdk_set_allowed_backends()`, `SDL_SetHint()`). The Qt case of the next
section is the exception. It also misses one read from a file or set through
`bwrap --setenv` inside a buildFHSEnv. Such apps lose X11 and need
`apps.<name>.x11 = "flatpak"`.

#### X11 forced in a program's own code

A Qt program can select the platform itself before Qt starts, with
`setenv("QT_QPA_PLATFORM", "xcb", 1)` or `putenv("QT_QPA_PLATFORM=xcb")`.
It then uses X11 whatever Wayland plugin it ships. Zoom's launcher does
this. `ExecScanner.x11_forced_in_code` and `qt_xcb_in_code` in
`component.py` look at the program at the end of a chain of item 1 of the
search. They count it as forced X11 when all of these hold:

1. It is an ELF file with a program interpreter (`PT_INTERP`) and not a
   binary wrapper. A wrapper's `makeCWrapper` command is read as in the
   previous section.
2. Its `.rodata` holds the C string `QT_QPA_PLATFORM=xcb`. Or it holds the C
   strings `QT_QPA_PLATFORM` and `xcb`, with `xcb` starting at most 64 bytes
   before or after the other. Options after a colon (`xcb:nomitshm`) are
   allowed. A list (`xcb;wayland`), another platform or `xcb` inside a
   longer string (`libxcb.so.1`, `xcb_connect`) do not count.
3. It does not carry QtGui's own platform selection. QtGui reads the same
   variable and keeps its default platform name `xcb` next to it, so a Qt
   library would always match. Rule 1 excludes libraries. A program with
   Qt linked in statically is recognised by the C string
   `QT_QPA_PLATFORM_PLUGIN_PATH`, which QtGui reads in the same place.
4. Qt's xcb platform plugin (`platforms/libqxcb.so`) is there. It is in the
   program's package (its own files, eight levels down) or under `lib/` of
   the package of a library in its `DT_NEEDED` list (qtbase). Without the
   plugin Qt cannot use X11.

A program larger than 256 MiB (the per-file bound below) is not read and
gives no evidence.

The manifest records it like a wrapper's setting, with `"inCode": true`. The
build cannot see whether the program sets the variable only under a
condition. It counts as unconditional, like an assignment in a branch of a
wrapper script. Other toolkits' selection in code
(`gdk_set_allowed_backends()`, `SDL_SetHint()`) is not detected. It is a
function call with an argument, which leaves no variable and value to pair
up.

The rule was tried on the programs of one Nix store that hold the string
`QT_QPA_PLATFORM`. These are about a hundred files from nixpkgs and a few
vendor builds, so this is only a sample of nixpkgs. It matched Zoom's
launcher and main program, VirtualBox's frontend, kwin_x11 and KDE helpers
built for X11 (xembedsniproxy, gmenudbusmenuproxy, kaccess, ksmserver,
tastenbrett). It matched no Qt library and no program that only reads the
variable (qmlplugindump, kwin_wayland, qhelpgenerator, gpg).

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

A depth bound cuts only when a shared object or an ELF file the search
would read lies below it. To find out, the walk goes on below the bound
without reading, within the 20000 entries. A deep tree of Python sources
or javadoc is therefore no cut.

For the evidence, 2^20 dynamic symbols are read per file.
`x11.detection.complete` is `false` when a bound left something out.
Results are cached per file and per package for the whole build, except a
file the 1 GiB budget cut short.

#### Security

The detection never adds X11. An app keeps at most the X11 it declared,
which Flatpak would give it anyway. Unless an X11 backend is forced, it
removes X11 whenever its search is incomplete, finds Wayland window code
or finds no X11-only evidence.

There are three cases where an app keeps X11 although it could do without
it (fail-open):

* **A Wayland backend the search cannot see**, next to an X11 connection
  call it can see. The backend may be loaded from a computed path,
  extracted at run time or come from a directory that no wrapper names.
  The search is broad for this reason. Item 4 covers Qt 5 apps whose
  qtwayland plugins are only on `QT_PLUGIN_PATH`.
* **An X11 backend forced for a toolkit the program does not use.**
  `GDK_BACKEND=x11` in front of a Qt program keeps X11 although Qt would
  pick Wayland. The author of the package or the Flathub manifest chose to
  force X11 there.
* **Qt's xcb platform selected in a program's own code.** The program may
  set it only under a condition the build cannot see. Or the two strings
  may be close together for another reason. The rule asks for a program
  without QtGui's own selection code and for Qt's xcb plugin, so a Qt
  program that only reads the variable does not match.

The detection does not stop a package that wants X11. The package decides
its own content. A program that imports `XOpenDisplay` and carries no
xdg-shell code keeps the X11 it declared, and so does a wrapper that sets
`SDL_VIDEODRIVER=x11`. To enforce the policy, set
`apps.<name>.x11 = "wayland-preferred"` (rewritten without detection) or
`security.flatnix.x11 = "deny"`. `"flatpak"` gives X11 back to an app the
detection removed it from.

#### Measurements

The table shows the search over each package's bins and desktop Exec
targets as if the package declared `wayland` + `x11`. Packages are from
nixpkgs a349d4b, built by cache.nixos.org. Times are with a warm page
cache.

The "Flathub" column gives the display sockets of the app's x86_64 Flathub
entry:

* `w+x`: `wayland` + `x11`, the class the detection decides for
* `w+fb`: `wayland` + `fallback-x11`
* `w+x+fb`: all three
* `x`: `x11` only
* `-`: no entry
* `?`: not looked up

| Package | Flathub | Result | Reason (first file) | Time |
|---|---|---|---|---:|
| xterm 412 | - | keep | `.xterm-wrapped` imports `XtOpenApplication` | 0.11 s |
| xeyes 1.3.1, xclock 1.2.1 | - | keep | the program imports `XtAppInitialize` / `XtOpenApplication` | 0.03 s |
| st 0.9.3, feh 3.13.1, mupdf 1.28.5 (`mupdf-x11`) | - | keep | the program imports `XOpenDisplay` | ≤ 0.30 s |
| gv, xfig, xcalc, nedit (Xt/Motif), dmenu, nsxiv, xfe (FOX), godot 3, tk (`wish`), dillo (FLTK 1.3), gnuplot (`libexec/gnuplot_x11`) | ? | keep | the program, a file of its package (nedit: its `nc`) or a library in its `DT_NEEDED` list (`libtk`, `libfltk`) imports a connection call | ≤ 0.25 s |
| emacs 31.1 (the nixpkgs default, Lucid) | ? | keep | `bin/emacs-31.1` imports `XOpenDisplay` | 0.97 s |
| octave 11.3.0 | w+x | keep | `bin/octave-11.3.0` imports `XOpenDisplay`. The trees below the depth bounds hold no file to read | 0.45 s |
| mumble 1.5.939 (Qt 5) | ? | drop | item 4: its binary wrapper puts qtbase 5's and qtwayland 5's plugin directories on `QT_PLUGIN_PATH`. qtbase's `platformthemes/libqgtk3.so` reaches gtk+3 `libgdk-3.so` first, then comes qtwayland's `libxdg-shell.so` | 0.14 s |
| vlc 3.0.24, smplayer, sqlitebrowser, qpdfview, hydrogen, x2goclient (Qt 5) | x, ?, ?, ?, ?, ? | drop | as mumble | ≤ 1.06 s |
| eclipse-java 4.41 | w+fb | drop | item 4: its wrapper puts webkitgtk's and gtk+3's `lib/` on `LD_LIBRARY_PATH` (SWT loads GTK 3 at run time) | 0.18 s |
| cgoban 3.5.144 (Temurin JRE 17) | - | drop | item 4: Temurin's `java` wrapper puts gtk+3's `lib/` on `LD_LIBRARY_PATH` (AWT's GTK look and feel). A false removal, because the search cannot tell that AWT itself is X11-only | 0.07 s |
| josm, logisim-evolution, digital, jameica, sweethome3d (nixpkgs OpenJDK) | x, x, -, w+x, ? | drop | gtk+3 `libgdk-3.so`: nixpkgs' OpenJDK links `libgtk-3.so.0` into every ELF file (`-lgtk-3`, for the GTK look and feel) | ≤ 0.06 s |
| freeplane 1.13.2, jedit 5.7.0 | w+x, ? | drop | item 4: the JDK named in `JAVA_HOME` (a bare store root: its `lib/`), whose libraries link GTK 3 | ≤ 0.04 s |
| freemind 1.0.1 | - | drop | incomplete: the OpenJDK 8 JRE its `JAVA_HOME` names has shared objects deeper than four levels in `lib/` | 0.11 s |
| gnome-calculator | w+fb | drop | gtk4 `libgtk-4.so` | 0.45 s |
| kate, krita, keepassxc, qbittorrent, featherpad, qview, wireshark, copyq, flameshot (Qt 6) | w+fb, x, w+x, w+fb, -, w+fb, ?, ?, ? | drop | qtbase 6 `libQt6WaylandClient.so` or its `wayland-shell-integration/libxdg-shell.so` | ≤ 0.68 s |
| obs-studio | w+fb | drop | CEF `libcef.so` | 0.29 s |
| mpv 0.42.0, blender 5.2.3, alacritty, conky, godot 4 | w+x, w+fb, ?, ?, ? | drop | the program | ≤ 0.06 s |
| kitty | ? | drop | its `glfw-wayland.so` | 0.16 s |
| firefox 162.0, tor-browser | w+x+fb, w+fb | drop | `libxul.so` | ≤ 0.15 s |
| brave 1.100, vscodium 1.143, zed-editor 1.31 | w+x, w+fb, w+fb | drop | the browser, Electron or editor program | ≤ 0.22 s |
| gimp 3.2.8, inkscape 1.4.4, libreoffice, geany, mousepad, xournalpp, remmina, audacity | w+fb, w+x, w+fb, ?, ?, ?, ?, ? | drop | gtk+3 `libgdk-3.so` (audacity: qtbase 6) | ≤ 1.45 s |
| sdlpop 1.23, supertux 0.7.0.1, dosbox, scrcpy, love | -, w+fb, w+fb, ?, ? | drop | sdl3 `libSDL3.so` (through sdl2-compat's `dlopen()`) | ≤ 0.30 s |
| wine 11.0 | w+x | drop | its `winewayland.so` | 0.26 s |
| tigervnc 1.16.2 | ? | drop | gst-plugins-base `libgstgl`: its `w0vncserver`, an ELF file of its own package, links pipewire, whose GStreamer plugin links it. A false removal, because `vncviewer` is X11-only (FLTK 1.3) | 0.51 s |
| git-cola, qutebrowser (Python, Qt 6) | w+x, w+x+fb | drop | qtbase 6 `libxdg-shell.so` through the `PYTHONPATH` the wrapper names (item 4) | 0.10 s |
| virt-manager, anki, gajim 2.7.0, nyxt 3.12.0 | w+fb, w+fb, w+fb, w+x | drop | gst-plugins-base `libgstgl` | ≤ 0.28 s |
| rednotebook, apostrophe, gnome-tweaks, protontricks, thonny (Python) | w+x, w+fb, -, w+x, ? | drop | no evidence: the interpreter loads the toolkit through `GI_TYPELIB_PATH` or imports tkinter | ≤ 0.78 s |
| Steam (`steam`, buildFHSEnv) | w+x | drop | no evidence: the FHS runScript starts `steam` by name, and the client ships in `bootstraplinux_ubuntu12_32.tar.xz`. Of its 54 ELF files only the bundled `libX11.so.6` imports a connection call (`xcb_connect`). It also defines `XOpenDisplay`, so it is no evidence | 0.04 s |
| arandr, avalonia-ilspy, gitk (gitFull) | ? | drop | no evidence (Python GTK 3, P/Invoke) or incomplete | ≤ 0.11 s |

So the X11-only programs keep X11, and every Wayland-capable app of the
measurement loses it.

Some apps lose X11 although they need it. Each of these *false removals*
needs `apps.<name>.x11 = "flatpak"`:

* Java apps. nixpkgs' OpenJDK links GTK 3, and Temurin's wrapper puts it
  on `LD_LIBRARY_PATH`.
* tigervnc's viewer. Its package's VNC server reaches GStreamer's GL
  library.
* The Steam client.
* Python X11 programs (Tk).
* emacs' GTK 3 build and xscreensaver (GTK 3 forced to X11).
* Apps whose X11 code is loaded in ways the search cannot see
  (avalonia-ilspy, Steam).

Code that an app downloads at run time is not in the store when the wrapper
is built, so the search cannot see it. One example is a game launcher that
fetches LWJGL and GLFW for each game version. Others are a client that
updates itself and plugins installed from inside the app. Such an app is
judged by what its package ships. That is often a JRE or a GUI toolkit with
Wayland code, so it loses X11. If the downloaded part needs X11, set
`apps.<name>.x11 = "flatpak"`.

A complete search is no proof that the app has no Wayland code. A toolkit
extracted at run time is invisible to it.

## 3. Landlock IPC scoping

### 3.1 Kernel facts (Documentation/userspace-api/landlock.rst)

* ABI 6 (Linux 6.12) adds `scoped` to `struct landlock_ruleset_attr` with
  `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` and `LANDLOCK_SCOPE_SIGNAL`:
  * Connecting to an abstract Unix socket is limited to sockets "created
    by a process in the same or a nested Landlock domain". An unconnected
    datagram `sendto` is checked in the same way.
  * Signals may only be sent to processes "within the same or a nested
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
  nothing reaches the audit log. ABI 8 adds `TSYNC`. flatnix does not need
  it because the restricting child is single-threaded.
* The mount and `pivot_root` restriction applies to "threads sandboxed with
  filesystem restrictions". A ruleset with `handled_access_fs = 0` and
  `handled_access_net = 0` handles no filesystem access, so bwrap's
  mounts, `pivot_root` and user-namespace setup work. Every VM test runs
  with Landlock and covers this (§8.10).
* Landlock's ptrace rule applies too. A tracee must be in a sub-domain of
  the tracer. This only stops the sandbox from tracing outward.
* NixOS has `CONFIG_SECURITY_LANDLOCK=y`, and the default `security.lsm`
  contains `landlock`. The VM test kernel is 6.18 (ABI 7 or later).

### 3.2 Mechanism

`launcher/src/run/landlock.rs` makes the raw syscalls
`SYS_landlock_create_ruleset` (444) and `SYS_landlock_restrict_self` (446)
through `libc`. flatnix does not use the `landlock` crate. The crate adds
dependencies and a `cargoHash` change, the code is small and the child
must stay async-signal-safe.

In the parent, before the fork:

1. Probe `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`.
2. If the ABI is 6 or later, create a ruleset fd (`O_CLOEXEC`) with
   `{handled_access_fs: 0, handled_access_net: 0, scoped: S}` (a 24-byte
   attribute).
3. If the ABI is below 6, or the call fails with `ENOSYS` or `EOPNOTSUPP`,
   continue without it. On Linux 6.12 or later (the `uname` release)
   upstream Landlock has ABI 6, so this is unexpected. The launcher then
   warns at each launch and names the cause from the errno. `EOPNOTSUPP`
   means built in but not in `lsm=`. `ENOSYS` means not compiled in, or a
   seccomp filter blocks the syscalls. On older kernels it logs at debug
   level only, because this is Flatpak's behaviour.

In the child, after `setpgid`/`tcsetpgrp` and before `execve(bwrap)`:
`prctl(PR_SET_NO_NEW_PRIVS, 1)`, then `landlock_restrict_self(fd, 0)`. If
that fails (for example `E2BIG`, the 16-layer nesting limit), the child
writes the error to the existing error pipe and exits. The launcher fails
closed with exit 126.

**Scope of the domain.** bwrap, the app and everything the app starts are
in it. These are not:

* The supervising launcher, which must stay free to signal and forward
  into the sandbox.
* The `xdg-dbus-proxy` bwrap. It is trusted, and its upstream bus address
  may be `unix:abstract=` on non-NixOS hosts. So may the a11y bus on old
  at-spi.
* The Wayland security-context setup, which the launcher does.

**no_new_privs.** Unprivileged bwrap sets it itself, so setting it earlier
changes nothing for the sandbox. A setuid bwrap would stop working under
it. The modules refuse setuid bwrap. If the launcher meets one anyway, it
skips Landlock and warns, or refuses under `require`.

**Debugging.** Dry runs (`--print-bwrap-args=json`) have
`"landlock": {"abi": N, "scoped": ["abstract-unix-socket", "signal"]}` or
`null`, so tests can check the decision without starting anything.
`FLATNIX_DEBUG=1` on ABI 7 or later passes
`LANDLOCK_RESTRICT_SELF_LOG_NEW_EXEC_ON`, so denials inside the app show up
in the audit log.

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
fail to connect at all. The abstract socket exists in its network
namespace, and Landlock answers `EPERM`. Without shared network it gets
`ECONNREFUSED` from its own namespace and falls back to the bound path,
which works.

So the launcher scopes signals only, and logs why, when X11 is allowed at
launch, `DISPLAY` is a local display and the app has `shared=network`.
Such an app can already reach the X server through its bound path socket.
What it gains is access to the host's other abstract sockets. Under
`wayland-preferred` these are the x11-only network apps (584 on Flathub),
which already carry the X11 `NOTE`. The report says `NOTE: X11 + network:
abstract-socket scoping off (Landlock scopes signals only)`.

Remote and TCP displays do not use abstract sockets, so this does not
affect them. The abstract scope also does not keep a network app off an X
server that listens on TCP (§8.8).

### 3.4 Options

```nix
security.flatnix.landlock = "auto";      # "auto" | "require" | "off"
security.flatnix.apps.<name>.landlock = null;
```

`wayland-preferred` is effective for network apps only with Landlock.
`require` lets you insist on it.

* `auto` applies Landlock when the kernel supports it. When it does not,
  the launcher logs at debug level on kernels older than 6.12. On 6.12 or
  later it warns and names the cause (§3.2). It also warns when X11 is
  withheld from a network app. Under `x11 = "deny"` with the network,
  `auto` acts as `require` (§8.7).
* `require` refuses to start (exit 126) when the ABI is below 6 or bwrap
  is setuid.
* `off` is for an app that needs host abstract sockets (§3.5). It does not
  warn about missing Landlock. Only a setuid `bwrap` still warns.

On NixOS the module also reads the configured kernel. It skips this when
every sandbox (Home Manager users' included) has `off` or the system boots
no kernel of its own (a container, `boot.kernel.enable = false`).

* On kernel 6.12 or later, evaluation warns when the last `lsm=` in
  `boot.kernelParams` leaves out `landlock`. The kernel keeps the last
  one.
* On an older kernel you get the report line `CHECK: configured kernel
  <version> is older than 6.12: ...` instead of a warning, and no wrapper
  changes
  ([security-tradeoffs.md 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).

Standalone Home Manager cannot see the kernel. There you get the launch
warning of §3.2 on 6.12 or later. On an older kernel only
`FLATNIX_DEBUG=1` shows it.

To check that Landlock is in use, run `cat /sys/kernel/security/lsm` and
look for `landlock`. `FLATNIX_DEBUG=1 <app>` prints `landlock: ABI N,
scoped ...`, and the dry run shows the plan.

The profile carries `options.landlock`.

### 3.5 Compatibility

| IPC | Transport | Effect |
|---|---|---|
| Wayland, security context | path | none |
| D-Bus session, system, a11y (through the proxy) | path to the proxy, which is outside the domain | none |
| PipeWire, PulseAudio, JACK | path | none |
| ssh-agent, gpg-agent, pcscd, CUPS, journald, resolved, gssproxy | path | none |
| X11 granted, no network | own network namespace → `ECONNREFUSED` → path | none |
| X11 granted, with network | abstract `EPERM` | handled by §3.3 (abstract scoping off) |
| X11 not granted, with network | abstract | blocked, as intended |
| Chromium/Electron `ProcessSingleton` | path in the per-app `/tmp` | none, also across instances |
| abstract sockets inside one sandbox instance | same domain | allowed |
| abstract sockets between two instances of an app with network | two launches, two sibling domains | blocked, which is stricter than Flatpak. `apps.<name>.landlock = "off"` allows it. Without `network`, separate network namespaces already isolate them, in Flatpak too |
| legacy `unix:abstract=` buses passed in the environment (old IBus, ICE/`SESSION_MANAGER`) | abstract | blocked. The environment allowlist drops most of these already |
| launcher → sandbox signals (forwarding, ^C, `flatpak kill`) | outside → inside | none |
| kernel-generated signals (SIGCHLD, tty, pdeath) | not `security_task_kill` from the domain | none (`vm-process`, §8.10) |
| `kill(0, sig)` inside | own process group, all in the domain | none |
| Spawn portal sub-sandboxes | `flatnix-spawn` starts them outside the caller's domain, so they get their own sibling domain, decided like a normal launch of the caller's profile | parent and child cannot signal each other or use each other's abstract sockets directly. Zypak and pressure-vessel use fds and portal calls |

### 3.6 Signals: what scoping adds

flatnix always uses `--unshare-pid`, so a sandboxed process cannot name a
host pid with `kill(2)`. Signal scoping is a second layer for processes in
the sandbox's pid namespace but outside its domain. That is a process that
joins from outside (`flatpak enter`, `nsenter`) or a future shared-pid mode
(Spawn portal `--parent-share-pids`). It also covers `F_SETOWN`/SIGIO.
§8.1 explains why a pidfd of a host process is no test case.

## 4. Effect on the threat model

* **Abstract sockets (stricter than Flatpak).** An app with
  `shared=network` cannot connect to abstract Unix sockets created outside
  its own launch. This covers the X server, legacy abstract D-Bus, IBus
  and ICE sockets, other sandboxes' abstract sockets and any host service
  that listens in the abstract namespace. It matters because X servers may
  admit any process of the user by uid. Xwayland under wlroots compositors
  may run without `-auth`. No test covers that, as the VM tests use a
  standalone Xwayland with a cookie. The exception is §3.3.
* **Signals.** The sandbox cannot signal processes outside its domain, even
  with a pidfd.
* **X11.** The 234 `wayland` + `x11` Flathub apps lose X11 on Wayland
  sessions, except X11-only clients (§2.6). With Landlock this holds for
  network apps too. Without it (older kernel, `landlock = "off"`),
  `wayland-preferred` still removes the bound socket and `DISPLAY`, but a
  network app can still reach the X server's abstract socket. The launcher
  warns at launch (§8.7). Set `landlock = "require"` to insist. Under
  `x11 = "deny"` a network app fails closed without Landlock.
* **Not covered: TCP X displays.** An X server that listens on TCP stays
  reachable for every network app, under `deny` too. Examples are
  `-listen tcp`, `ssh -X` forwarding on `localhost:60<n>` and a remote
  display. The server still asks for its cookie, which an app with `home`
  or `host` access can read. The launcher warns at start when it finds
  such a listener (§8.8).
* **Unchanged.** Apps granted X11 can still read the input of every X11
  client. Landlock adds no filesystem or network restriction. The
  launcher, bwrap and the proxy stay trusted. The kernel's Landlock is a
  new dependency but not a new trusted userspace component.

## 5. Where the code is

* `modules/common-options.nix`: `x11`, `landlock`, `apps.<name>.x11` and
  `apps.<name>.landlock`. `modules/wrap.nix` and `lib/wrapPackage.nix`
  pass them through, with library defaults `wayland-preferred` and `auto`.
* `lib/mkprofile/flatnix_mkprofile/`:
  * `wrap.py`: the policy layer, the manifest fields, `options.x11` and
    `options.landlock`
  * `cli.py`: the report lines
  * `context.py`: socket-table rewriting (`apply_x11_policy`,
    `x11_fallback_applies`, `x11_policy_conflict`)
  * `component.py`: the X11 client detection (§2.6)
* `launcher/profile.schema.json` and `launcher/src/profile.rs`: the
  options and the consistency check.
* `launcher/src/context/mod.rs`: `x11_policy_conflict` and
  `Context::apply_x11_policy`.
* `launcher/src/run/`:
  * `landlock.rs`: the syscalls and the scope decision (a pure function,
    unit-tested)
  * `supervise.rs`: the child hook
  * `mod.rs`: the launch-time decision and the debug log
  * `fallback_x11.rs`: the report of X11 granted through `fallback-x11`
    while a compositor socket is live (§2.4)
  * `sub.rs`: the domain of Spawn sub-sandboxes
  * `x11tcp.rs`: the TCP X display warning (§8.8), with the
    `/proc/net/tcp{,6}` parser and the decision, both unit-tested
* `launcher/src/bin/flatnix-run.rs`: the dry-run JSON.

## 6. Tests

**Unit (Rust):**

* The live `wayland-N` scan over a temporary runtime directory. A
  listening socket counts. A stale socket file, a regular file, `.lock`
  files, other names, `.flatpak/wl` and the tested display do not.
* The table of when the X11 fallback is reported (§2.4).
* The ABI gating table: ENOSYS, EOPNOTSUPP, ABI 5, ABI 6 and ABI 7 with
  debug.
* The scope decision from `(x11_allowed, display_local, network, mode,
  bwrap_setuid)` to scopes or refusal, and the 24-byte attribute layout.
* Profile validation of `options.x11` and `options.landlock`, including
  inconsistent contexts.
* The TCP X display check (§8.8): IPv4 and IPv6 rows of
  `/proc/net/tcp{,6}` (v4-mapped included), `LISTEN` against other states,
  the ports 6000 and 6063 against 5999 and 6064, malformed tables and
  `$DISPLAY` over TCP on this host.
* The TCP warning decision. There is none with X11 granted, without the
  network or without a listener. It says "an X server" with a local socket
  or a matching TCP `DISPLAY` and "a service" otherwise. Cli sandboxes
  record it once per session.

**Unit (Python, `lib-tests`):**

* The policy transform over the six Flathub database classes of §1,
  conditional `x11`, the report line for a user-granted `x11`,
  `replacePermissions`, `deny`, and per-app keys by package name and by
  app ID.
* No grant and no toolkit settings for a detected Electron or Chromium
  runtime (§2.3), and the report lines.
* X11 client detection (§2.6): the Wayland search over a fake store. It
  covers a marker in a program, plugins, links, any ELF file of the app's
  own package, `dlopen()` names and bounds that make the search
  incomplete. A file the byte budget cut short is not cached.
* The `.dynsym` imports. An undefined global connection call counts. A
  definition, a weak reference, a `.rodata` string and the X11 client
  libraries themselves do not.
* The X11 evidence in a program, in the package of a program it runs and
  in a library directly in its `DT_NEEDED` list, but not further down.
* When the detection runs and what it decides. X11 is kept only on
  evidence. Wayland code, no evidence or an incomplete search remove it.
* Small compiled programs that are rewritten:
  * an xdg-shell client behind a wrapper script and a library
  * a program that `dlopen()`s that library through its `RUNPATH`
  * a package whose window code is a plugin under its `lib/`
  * a vendor layout whose script starts its program under `opt/` by a
    relative path
  * a program that links `libwayland-client` without xdg-shell
  * a plain program
  * a program that links libX11 without opening a display
  * a program that imports `XOpenDisplay` and carries xdg-shell code
  * a script that only names the X11 client in an environment value
  * an X11 client in a package deeper than the search goes
* Small compiled programs that keep X11 (profile `flatpak`): one that
  imports `XOpenDisplay` and a script that execs it.
* The per-app key over the detection, and the report lines.

**Eval:** option types, per-app values reaching the profile, the default
visible in `eval-nixos`.

**VM `vm-x11-policy`** runs headless sway and a standalone Xwayland with a
cookie, with `DISPLAY` set and test apps built with `replacePermissions`:

1. `wayland` + `x11`: the profile and `/.flatpak-info` say
   `wayland;fallback-x11`. Inside, `DISPLAY` is unset and `/tmp/.X11-unix`
   is empty.
2. x11-only: X11 works (`xdpyinfo` through the bound socket) and the
   report has the `X11 app` line.
3. `apps.<name>.x11 = "flatpak"` keeps `x11`.
4. A `deny` variant: case 2 has no `DISPLAY`, and the report has the "will
   not start" `CHECK`.
5. A launch without a Wayland display: case 1 gets X11 (fallback), and the
   launcher warns that sway's socket is live. `WAYLAND_DISPLAY` names no
   socket here, or is unset while sway's socket is not `wayland-0`. There is
   no warning when `WAYLAND_DISPLAY` is set or for `x11 = "flatpak"`, where
   the app declares `x11` and nothing is scanned. With
   `XDG_SESSION_TYPE=x11` it is only in the debug log. The unit test
   `assess_table` of `run::fallback_x11` covers `x11 = "flatpak"` with X11
   through `fallback-x11`, which also logs at debug level only.
6. `--check-profile` and a launch refuse a hand-edited inconsistent
   profile (exit 125).
7. An app whose package ships a program that imports `XOpenDisplay` keeps
   X11 on the Wayland session (§2.6). A script-only app loses it. The
   other apps that declare Wayland ship an xdg-shell client in their own
   package.

**VM `vm-electron`**, with Xwayland available and the default
`wayland-preferred`:

* element-desktop (`wayland` + `x11`, rewritten), signal-desktop (with a
  user-granted `--socket=x11`, rewritten) and chromium (`wayland` + `x11`)
  start without an `--ozone-platform` argument, so each must pick Wayland
  itself. In sway's tree each window must have `shell == "xdg_shell"`, not
  `xwayland`, with `sandbox_engine org.flatpak`.
* The profile has no `x11` and no Ozone variables or arguments, and there
  is no `DISPLAY` inside.

**VM `vm-landlock`** (probe-based, with `listener.py` and Xwayland
running):

1. An app with network cannot reach the host listener's or the X server's
   abstract socket (`EPERM`). Negative control: with
   `apps.<name>.landlock = "off"` it reaches both.
2. An abstract server and client pair inside one sandbox with network
   still works.
3. Of two instances of one app with network, the second cannot reach the
   first's abstract socket (§3.5).
4. Signals: a process that joins the sandbox's pid namespace from outside
   (root with `nsenter -p`, alice's uid) is outside the domain. `kill` and
   `pidfd_send_signal` from inside give `EPERM`. With `landlock = "off"`
   the process dies. Inside, `kill` of the app's own child works.
5. X11 granted with network: `xdpyinfo` works and the dry-run JSON shows
   `scoped: ["signal"]`. Negative control: forcing the abstract scope
   makes libxcb fail with `EPERM` (§3.3). X11 granted without network
   works with both scopes.
6. ssh-agent (`ssh-add -l` with `socket=ssh-auth`) and gpg-agent work
   through path sockets.
7. `x11 = "deny"` with the network: the app cannot reach the X server's
   abstract socket. With `landlock = "off"` it can, its launcher warns and
   the report says so.
8. TCP X displays: §8.8.

**VM `vm-landlock-unavailable`** boots the 6.12 or later test kernel with
`security.lsm` without `landlock`. Apps start, and each launch warns "not
using Landlock" and names `lsm=`. An app with `landlock = "off"` does not
warn. `landlock = "require"` and an `x11 = "deny"` app with the network
exit 126 with an error that names the same cause.

**Regression:** every VM test runs with Landlock on by default. The probe's
`PARITY.md` expectations cover the abstract-socket rows.

* `vm-sockets`: PulseAudio, PipeWire, X11 cookie, a11y
* `vm-process`: signal forwarding, ^C, ^Z and job control, exit status
* `vm-sandbox`: bwrap under the domain, the D-Bus proxy, the probe
  invariants
* `vm-wayland`: security context
* `vm-electron`, `vm-strict` and `vm-basic`

## 7. Possible follow-ups

* A path `DISPLAY` for X11 apps with network, so that they can keep
  abstract scoping (§3.3). `DISPLAY` would become
  `unix:/tmp/.X11-unix/X<n>`, whose full-path form makes libxcb skip the
  abstract attempt. The filtered Xauthority entries would need an empty
  display number, because path displays look up number `0`. It breaks
  clients that parse `DISPLAY` themselves, so it needs VM tests across
  toolkits first.
* `landlock = "require"` instead of `"auto"` as the default. `auto` keeps
  older kernels working.
* A signal-only domain for the D-Bus proxy.

## 8. Implementation notes and VM test results

### 8.1 Signal test

A pidfd of a host process sent into the sandbox does not test Landlock,
because the kernel refuses the signal first. `pidfd_send_signal` requires
the target to be in the caller's pid namespace or a descendant
(`access_pidfd_pidns`). A host process gives `EINVAL` whether or not
Landlock is active. `vm-landlock` therefore tests a process in the
sandbox's pid namespace but outside its domain (§3.6 and §6, item 4).

### 8.2 Runtime overrides can grant

`runtimeOverrides` files can grant. Flatpak and Flatseal override files
can only narrow. The launcher applies the X11 policy after the runtime
overrides and once more after the Flatpak override files
(`Context::apply_x11_policy`). It writes `/.flatpak-info` from that
context.

The Flatpak override files narrow the context the policy produced.
Removing `wayland` there cannot turn the resulting `fallback-x11` back
into `x11`. The profile itself is still refused when it contradicts its
policy.

### 8.3 The `policy:x11=<mode>` layer

The layer is recorded only when the policy changed the context. The layers
of the 2992 `wayland` + `fallback-x11` apps are unchanged.

### 8.4 Report actions

`fallback-x11` without `wayland` gets `no-display` under
`wayland-preferred` too (`CHECK: fallback-x11 without wayland`).

### 8.5 Apps that declare Wayland but need X11

Flathub's `wayland` + `x11` without `fallback-x11` means "X11 even on
Wayland", and `wayland-preferred` rewrites exactly that. We ran real nixpkgs
apps with matching Flathub IDs in a VM. GTK 3 and 4, Qt 5 and 6, Electron,
Chromium and Wine's Wayland driver work. Java AWT/Swing apps exit
(`HeadlessException`) or run headless without a window. An SDL app that
selects SDL's x11 driver fails to initialise. Two Flathub apps also force an
X11-only backend in their own `environment` (`GDK_BACKEND=x11`,
`ELECTRON_OZONE_PLATFORM_HINT=x11`).

The closure does not show the toolkit, because JVM and SDL closures
contain libwayland too. A list of runtimes would be per-tool knowledge,
which §0 rules out. A backend variable set to X11 is visible, and the
toolkits that read them are few and stable. So:

* The default stays `wayland-preferred`, and the report has a `NOTE` or
  `CHECK` for every rewritten app (§2.5).
* The X11 client detection (§2.6) keeps X11 for X11-only clients and for
  apps with a backend variable set to X11. That covers Java on an X11-only
  JRE, nixpkgs' ppsspp and the two Flathub apps above. In every unclear
  case the app loses X11.
* Some apps still need `apps.<name>.x11 = "flatpak"`, or
  `x11 = "flatpak"` globally. These are apps that force X11 in their own
  code although they have a Wayland backend. The others are X11 apps the
  detection cannot see through, such as Python apps, nixpkgs' GTK-linked
  OpenJDK and the Steam client
  ([Apps that need X11](apps.md#apps-that-need-x11)).

### 8.6 Conditional Wayland

A context with `--socket-if=wayland:<cond>` and `--socket=x11` counts as
having `wayland`, in both policy implementations and both consistency
checks. The profile writes such a grant as `if:wayland:<cond>` without the
bare name. With `if:wayland:has-wayland`, the rewritten `fallback-x11` is
its exact complement. If it counted as x11-only, the app would keep raw
X11 and also get Wayland at launch. Under `deny` the report would wrongly
say that it will not start.

### 8.7 X11 withheld from a network app without Landlock

The policy alone does not keep a network app off the X server's abstract
socket (`@/tmp/.X11-unix/X0`), and wlroots' Xwayland may accept local
clients without a cookie (§4).

Under `x11 = "deny"` with `shared=network`, `landlock = "auto"` acts as
`require`. The launch fails with exit 126 without Landlock. This also
holds on older kernels (before 6.12, or Landlock not in `lsm=`), because
`deny` promises no X11 at all. The promise covers the local X server's
Unix sockets. TCP X displays are the exception below. The error names
`apps.<name>.landlock = "off"` as the way out.

The rule applies whether or not the host runs an X server. The launcher
cannot tell reliably, because Xwayland may start on demand.

The default `wayland-preferred` only warns. The warning appears under any
policy but `flatpak` when all of these hold:

* the launch withholds X11 from a network app
* `DISPLAY` names a local display
* no abstract-socket scope applies

The report has a `NOTE` for `landlock = "off"`.

### 8.8 TCP X displays

A VM run started a second Xwayland with `-listen tcp` and the user's
cookie file. Every network app under `deny` and `wayland-preferred` could
open `127.0.0.1:6006`, while `@/tmp/.X11-unix/X6` gave `EPERM`. With
`--filesystem=home` or `host` the app read the cookie and `xdpyinfo` over
TCP worked. That is full X11 under `deny`. Without home access the X
server refused it.

Landlock's TCP rules (ABI 4) are an allow-list of ports. Excluding the X11
range would mean listing every other port, so flatnix does not do that.
The option text and [security-tradeoffs.md](security-tradeoffs.md) §2.2
describe the gap. The manifest has `x11.tcpWithHome`, and the report has a
`NOTE` for apps without X11 that have the network and `home` or `host`
access. Current Xorg and Xwayland do not listen on TCP by default.

**Launch warning.** The build cannot see whether a host exposes the gap,
so the launcher checks at start (`launcher/src/run/x11tcp.rs`). Still in
the host network namespace, it reads `/proc/net/tcp` and `/proc/net/tcp6`
for sockets in state `LISTEN` on ports 6000 to 6063. This covers
`-listen tcp` and sshd's X11 forwarding on `localhost:6010` and up. If the
app is not granted X11 and shares the network, the launcher warns once,
under every `x11` mode, and starts the app anyway.

* A listener counts as an X server when display n also has
  `/tmp/.X11-unix/X<n>` or `$DISPLAY` names display n over TCP on this
  host. For any other listener (TensorBoard on 6006, pprof on 6060) the
  warning says "if it is an X server".
* An unreadable table is logged with `FLATNIX_DEBUG=1` and skipped.
* A listener that starts after the app and an X server on another host are
  not seen.
* A cli sandbox warns once per login session for the same listeners,
  because tools such as `git` start many times.

`vm-landlock` checks that TCP is reachable and that the cookie decides. It
also checks the warning. That names an X server for `denynet` and
`denyhome`. For bare listeners on `127.0.0.1:6040` and `[::1]:6041` it has
the softer wording. The second one is only in `/proc/net/tcp6`. There is no
warning before a listener exists, after it stops, for apps granted X11 or
without the network.

**Evaluation warning.** The NixOS module warns when a host option opens
such a listener (`warnHostX11Exposure`, checked by `eval-host-x11-tcp`):

* sshd with `services.openssh.settings.X11Forwarding = true`
* `-listen tcp` in `services.xserver.displayManager.xserverArgs` that no
  later `-nolisten tcp` turns off, as Xorg reads them in order

`services.xserver.enableTCP` only drops `-nolisten tcp`. It opens no
listener on its own and does not warn. NixOS puts its `-nolisten tcp`
after the user's arguments. So `-listen tcp` without `enableTCP` or
`lib.mkAfter` opens no listener either and does not warn.

### 8.9 The consistency check parses like Flatpak

Both `x11_policy_conflict` implementations parse the socket list with
Flatpak's `from_strv` semantics. A bare name followed by `if:` is a
conditional grant only. Take a hand-written profile with `fallback-x11`,
`if:fallback-x11:<cond>`, `wayland` and `x11`. Matching names as strings
would accept it, because the bare name looks like an unconditional
`fallback-x11`. The launcher's `apply_x11_policy` would still rewrite it.

### 8.10 Landlock and bwrap's set-up

Every VM test runs with Landlock (6.18 kernel). They cover bwrap's set-up
under the domain (mounts, `pivot_root`, user namespaces) and
kernel-generated signals. `vm-process` tests signal forwarding and job
control. No test checks whether Xwayland under sway runs without `-auth`.
The tests use a standalone Xwayland with a cookie, and Landlock refuses
the abstract socket before any authentication.
