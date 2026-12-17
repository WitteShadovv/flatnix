# flatnix compared with Flatpak

Date: 2026-12-13.

> **Partly outdated.** Since this comparison was written, `development`
> gained the Spawn portal, zypak (Chromium's own sandbox), FHS mode and a
> sandboxed Steam, the CLI sandboxes, the X11 policy and Landlock scoping,
> host theming, name-free desktop-component detection and Flatpak's export
> rules (key allowlists, MIME rewriting, search providers disabled). The
> branch list and the rows marked IN PROGRESS below describe the state of
> 2026-12-13. For the current trade-offs see
> [`security-tradeoffs.md`](security-tradeoffs.md); for open gaps,
> [`TODO.md`](../TODO.md).

Versions compared:

- flatnix `development` @ `dbcd602`.
- Flatpak 1.18.6 (installed binary, used for `flatpak --help` and the probe
  runs in [`tests/probe/PARITY.md`](../tests/probe/PARITY.md)). Source line
  numbers refer to a Flatpak 1.19.5-dev checkout (`meson.build:7`, commit
  `7f83d9e`), so line numbers in 1.18.6 may differ slightly.
  xdg-desktop-portal and xdg-dbus-proxy were read from their
  upstream `main` branches.

Scope: features and security capabilities that matter to someone choosing
between "install the Flathub build" and "sandbox the nixpkgs build with
flatnix". The Flatpak side was read from source and docs
(<https://docs.flatpak.org>), not run, except where PARITY.md says
otherwise. flatnix test claims cite the test files; the tests were not
re-run for this document.

Related documents:

- README: [Threat model and comparison with Flatpak](../README.md#threat-model-and-comparison-with-flatpak)
- [`docs/architecture.md`](architecture.md) §7 (parity table) and §6.11
  (hardening beyond Flatpak)
- [`tests/probe/PARITY.md`](../tests/probe/PARITY.md) (measured differences
  for four apps)
- [`docs/roadmap-v2.md`](roadmap-v2.md) (shim, portals, Spawn, overrides)
- [`TODO.md`](../TODO.md) (every gap below as a checklist)

Status words used for flatnix:

| Status | Meaning |
|---|---|
| HAVE | equivalent to Flatpak |
| PARTIAL | partly there; the detail says what is missing |
| MISSING | not there |
| IN PROGRESS | a branch exists for it (branch named) |
| BY DESIGN via Nix | Nix provides it in another form (mechanism named) |
| NOT APPLICABLE | the concept does not exist for flatnix |
| BETTER | stricter than Flatpak (the detail says how) |

Abbreviations in the evidence column:

- `arch` = `docs/architecture.md`
- `rm2` = `docs/roadmap-v2.md`
- `PARITY` = `tests/probe/PARITY.md`
- `run/` = `launcher/src/run/`
- `ctx/` = `launcher/src/context/`
- `mkp/` = `lib/mkprofile/flatnix_mkprofile/`
- `opts` = `modules/common-options.nix`
- `FP:` = a path in the Flatpak source tree
- `XDP:` = a path in the xdg-desktop-portal source tree

Branch state at the time of writing: the tables describe `development`.
Work that is in progress on an unmerged branch is marked IN PROGRESS with
the branch name; its status column still describes `development`.

- `feat/spawn-portal`: `flatnix-spawn`, sandbox-mode sub-instances, the
  `flatpak-portal` wiring, vm-spawn and `docs/spawn.md`.
- `feat/zypak`: Chromium's own sandbox through zypak.
- `feat/fhs-env`: buildFHSEnv packages in FHS mode.
- `feat/steam` (on top of `feat/fhs-env`): Steam in FHS mode and a Spawn
  relaunch mode with usr-fd and app-fd.
- `fix/desktop-components` (PR #8): name-free desktop-component detection.
- `feat/wayland-only`: an X11 policy and Landlock IPC scoping.
- `feat/host-theming`: GTK and Qt theming from host profiles.
- `feat/cli-sandbox` (draft PR #11): opt-in sandboxes for CLI tools.

## Summary verdict

**The sandbox itself is at parity, and stricter in several places.** It
consists of the namespaces, seccomp, the D-Bus proxy, the Wayland security
context, X11 cookie filtering, the instance layout and the portal identity
(`/.flatpak-info`).

- The seccomp filters are byte-identical to Flatpak 1.18.6 for all 16
  x86_64 variants.
- The D-Bus policy is the same rule for rule, and fail-closed.
- Portals identify flatnix apps by their app ID exactly as they identify
  Flatpak apps.

**flatnix is stricter in these places:**

- read-only root, and `$HOME` is a tmpfs unless exported;
- an environment allowlist instead of an unset list;
- a closure-only `/nix/store`, with `/nix` and the nix-daemon socket hidden
  even under `filesystems=host`;
- the runtime-dir guard;
- named host-escape grants are never taken from Flathub metadata (but see
  the `home`/`host` caveat in section 2);
- Flatpak override files can only narrow permissions;
- unknown apps get a strict profile instead of running unsandboxed.

**flatnix is weaker in these places:**

- **No Spawn portal.** Chromium and Electron run with their own inner
  sandbox disabled. Steam and buildFHSEnv launchers are excluded and run
  unsandboxed.
- **No app-identity binding to a signed source.** The app ID comes from
  heuristics plus a corroborated Flathub match. Compensating controls
  exist, but this is weaker than an ID bound to a GPG-signed remote.
- **Export sanitisation is incomplete.**
  - There is no desktop-entry key allowlist (Flatpak fixed CVE-2026-97027
    with one).
  - MIME packages are not rewritten.
  - Search providers are not forced to `DefaultDisabled`.
- **Flathub permissions are applied to a different build.** They were
  written for the Flathub binary, not the nixpkgs one.
- **Imperative installs are not wrapped.** `nix profile`, `nix run`,
  `nix shell`, `nix-env` and raw store paths bypass flatnix.

**Missing features:**

- Background and DynamicLauncher portals next to a system Flatpak unless
  the `flatpak` shim is enabled there (`flatpakShim.enable = true`);
- `flatpak run` per-launch options and `--devel`;
- permission-change prompts on update (flatnix shows the changes on
  activation and with `flatnix-permissions-diff` instead; `docs/updates.md`);
- dconf binds and theme extensions;
- parental controls.

Many lifecycle features (remotes, install, update, rollback, signatures,
deltas) are covered by Nix in another form, or do not apply.

**Maturity caveat.** Flatpak has years of use, a private security list and
35 CVEs handled in NEWS, most of them reported by outside researchers.
flatnix is v1 with one author:

- no release tag and no outside security review;
- aarch64 is built but never run;
- several forwarding paths have no test (pcsc, cups, gpg-agent, ssh-auth,
  real PulseAudio, real Xorg, real GPUs).

"Identical" in this document means identical by code reading and the
probe/VM tests cited, not by long field exposure.

## 1. Sandbox mechanisms

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| user, mount and pid namespaces | `--unshare-user --disable-userns` with an unprivileged bwrap (`--assert-userns-disabled` only when joining a parent sandbox with `--parent-*`); with a setuid bwrap neither, and seccomp alone blocks nested userns; `--unshare-pid` | HAVE | Same argv with a non-setuid bwrap. A setuid bwrap is refused by the modules at evaluation; direct `wrapPackage` use with a setuid bwrap would rely on seccomp alone, as Flatpak does. | `run/mod.rs:508,667-671`; `opts:355-372`; `modules/wrap.nix:27-36`; `FP:common/flatpak-run.c:2388-2405` |
| ipc, network namespaces | unshared unless `shared=` | HAVE | Network isolation tested in vm-strict. | `run/mod.rs:898-903`; PARITY:80 |
| uts, cgroup, time namespaces | not unshared | HAVE (same) | | arch §7; PARITY:82 |
| NoNewPrivs, capabilities | bwrap | HAVE | All five capability sets empty. | PARITY:83-84 |
| seccomp filter | `setup_seccomp()` with devel, multiarch, bluetooth and canbus variants, socket allowlist, TIOCSTI/TIOCLINUX | HAVE | Ported generator. The x86_64 filters are byte-identical to 1.18.6 for all 16 variants. A missing filter is a hard error. `personality(PER_LINUX)` is called before exec. | `seccomp/README.md`; `seccomp/tests/compare-with-flatpak.sh`; `run/supervise.rs:199`; `FP:common/flatpak-run.c:1988` |
| seccomp on other architectures, 32-bit apps | filter for the app arch (default action allow), `PER_LINUX32` for 32-bit apps | HAVE (filters); PARTIAL (32-bit compatibility) | Filters are built for the two flake systems, x86_64-linux and aarch64-linux. The x86_64 multiarch filter is the same as Flatpak's and also covers i386 syscalls; without multiarch a foreign-arch syscall hits the bad-arch kill action, so this fails closed. The gap is compatibility: no `PER_LINUX32` personality for 32-bit apps, and they need `features=multiarch`. The byte comparison was done on x86_64 only. aarch64 hardware is untested. | `seccomp/filters.nix:41-61`; README Known gaps |
| devel filter, `run --devel` | `--allow=devel`, `-d` | PARTIAL | `features=devel` selects the devel filter. There is no run-time `--devel`. Debug outputs and tools cannot enter the closure. | `mkp/context.py:34`; arch §6.5; `FP:app/flatpak-builtins-run.c:162` |
| process-group signals (CVE-2026-97029 class) | `setpgid` before bwrap | HAVE (same, plus a supervisor) | The same `setpgid(0, 0)` in the child, plus a supervising launcher. Tested in vm-process. | `run/supervise.rs:195`; `FP:common/flatpak-bwrap.c:518-523` |
| root filesystem layout | tmpfs root, runtime at `/usr`, app at `/app` | BY DESIGN via Nix | The store closure is bound at its own paths. There is no `/app` and no `/usr/lib`. Only `/bin/sh` and `/usr/bin/env` shims exist. | arch §6.3; PARITY:227-228 |
| writable root | the root tmpfs stays writable | BETTER | `--remount-ro /` is the last mount. `$HOME` is a tmpfs when not exported. | `run/mod.rs:1240-1242`; `opts:738-747`; vm-basic, vm-strict |
| `/etc` | the runtime's `/etc` | BY DESIGN | A minimal synthesized set (passwd, group, fonts, CA, timezone, ...). | arch §6.3 B |
| `/proc`, `/sys`, `/dev`, devices (dri, input, usb, kvm, shm, all) | `--proc`, `--dev`, specific dev-binds | HAVE | Only `dri` is VM-tested (vm-gpu). | `run/mod.rs:912-960`; `FP:common/flatpak-run.c:412-540` |
| `per-app-dev-shm` | per-app `/dev/shm` | HAVE (untested) | | `run/instance.rs:285` |
| conditional permissions (`-if`) | true, false, has-input-device, has-usb-device, has-wayland, has-usb-portal | HAVE | Same constants and the same always-true set. | `ctx/mod.rs:45-94`; `FP:common/flatpak-context.c:101-115` |
| D-Bus proxy (session, system, a11y) | xdg-dbus-proxy in a bwrap with `/.flatpak-info` | HAVE | Fail-closed. The implicit own rule, the portal call/broadcast rules and the a11y rules are ported. | arch §1 I1-I2, §6.7; `run/proxy.rs`; vm-sandbox, vm-sockets |
| Wayland security context | `wp_security_context_v1` | HAVE | In-process, engine `org.flatpak`. Can be made mandatory. | `run/wayland.rs`; `opts:749-763`; vm-wayland |
| X11 | filtered Xauthority | HAVE (Xwayland only) | The abstract socket is reachable with `shared=network`, the same weakness as Flatpak. | `run/x11.rs`; PARITY:99-100 |
| PulseAudio / PipeWire | pulse socket, `xdg-run/pipewire-0` | HAVE | Tested with pipewire-pulse and native PipeWire. Real PulseAudio is untested. | `run/sockets.rs:121`; `tests/vm/sockets.nix:205-293` |
| ssh-auth, pcsc, cups, gpg-agent | sockets | HAVE (untested) | | `run/sockets.rs:187-260` |
| environment | host environment minus an unset list | BETTER | Allowlist. | arch §1 I7, §6.6; PARITY:224 |
| `persist`, symlink-swap protection (CVE-2024-42472 class) | `--persist` | HAVE | O_PATH and O_NOFOLLOW. | `run/exports.rs:389`; vm-sandbox |
| filesystem tokens | host, host-root, home, xdg-*, host-os, host-etc, `:create`, `host:reset` | HAVE, stricter | Also refuses `/nix`, the store, the daemon socket and the runtime-dir guard dirs. | `run/exports.rs:430-475`; arch §6.11 |
| `/.flatpak-info` | `--file`, read-only | HAVE | `--ro-bind-data`. Some keys (app-path, runtime-path, commits, extra-args, sandbox, devel) are omitted. | `run/mod.rs:868-870`; arch §6.2 |
| network monitor, p11-kit | session helper | HAVE / PARTIAL | Fallback binds for the monitor files. p11-kit only with a running session helper. | `run/mod.rs:755-772` |
| dconf `[X-DConf]` | dconf binds | MISSING | Written to `.flatpak-info` only. | arch §7; README Known gaps |
| parental controls (malcontent) | checked at `flatpak run` | MISSING | | `FP:common/flatpak-run.c:3051,3340` |

## 2. Permissions and policy

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| permission source | the app's signed `metadata` | BY DESIGN via Nix | A vendored Flathub snapshot (4197 apps), then curated nixpkgs fixes, then a strict default. The permissions were written for a different (Flathub) build. | `db/`; `lib/data/nix-overrides.json`; arch §5.3 |
| finish-arg parser | the `flatpak-context.c` option table | HAVE (two by design) | Every context option, including the `-if` forms, `--usb-list` and the ignored `--no-desktop`. `--env-fd` (an fd has no meaning in a Nix option; use `--env`) and `--usb-list-file` (use `--usb-list=${builtins.readFile ./file}`) are refused. An invalid `--usb-list` item is an error; Flatpak skips it. | `ctx/finish_args.rs`; `mkp/context.py`; `opts:44-90`; `FP:common/flatpak-context.c:2696-2713`; `FP:common/flatpak-usb.c:302-360` |
| per-app overrides at build time | n/a | BETTER (declarative) | `security.flatnix.apps.<name>` is checked at evaluation and build. | `opts:409-500`; README Per-app overrides |
| global (all-app) permissions | `overrides/global` | PARTIAL | No Nix option. The planned `security.flatnix.overrides` is unimplemented. | rm2:358 |
| Flatpak override files, Flatseal | grants and restrictions, merged at every run | BETTER | Read for every flatnix app ID; only restrictions apply. A malformed file aborts the launch, as in Flatpak; an unreadable one too (Flatpak treats it as absent). | `run/mod.rs` `apply_overrides`, `apply_flatpak_overrides`; `launcher/tests/run_info_cli.rs`; `tests/vm/strict.nix:135-145`; arch §6.11 |
| flatnix runtime overrides | n/a | PARTIAL (experimental, default off) | `runtimeOverrides` grants and restricts from `/etc/flatnix/overrides` and `$XDG_DATA_HOME/flatnix/overrides`. Hardened file checks, fail-closed, the directory is masked in every sandbox. There is no writer CLI. | `launcher/src/overrides.rs`; `opts:790-803`; rm2 §5 |
| `flatpak override --show/--reset` | yes | MISSING | | `launcher/src/shim.rs:34-38` |
| per-launch options (`--filesystem`, `--socket`, `--env`, `--sandbox`, ...) | `flatpak run` | MISSING (mostly by design) | Permissions are declarative. The `flatpak` shim refuses these options (exit 125). | `launcher/src/bin/flatnix-run.rs:12-23`; `shim.rs` `parse_run_options` |
| portal permission store | XDP keyed by app ID from `/.flatpak-info` | HAVE (host portal) | Identity is proven by the `Documents.Lookup`/`Add` checks. The camera, location and screencast portals are untested. | `XDP:shared/xdp-app-info-flatpak.c:664-701`; `tests/vm/helpers.py:1027-1035` |
| host-escape grants from Flathub | applied | BETTER (named grants only) | `org.freedesktop.Flatpak`, `systemd1`, desktop-shell and compositor services (gnome-shell, Mutter remote desktop, KWin, Plasma shell, KLauncher, KRunner), raw buses, container and VM sockets, and writable locations whose contents host programs run or load (autostart, units, D-Bus activation files, shell, extension and Flatpak directories, `~/.ssh`, `~/.gnupg`, `~/.gitconfig`; architecture.md §5.3) are stripped and reported as CHECK. It is a denylist of known mechanisms, not a complete one. Read-write `home` and `host`, and whole `xdg-config`/`~/.config` or `xdg-data`/`~/.local/share`, allow the same escape (writing autostart entries, user units or shell rc files) and are kept, only reported as broad grants. In the vendored DB, 599 apps have `home` read-write and 375 have `host`. | `mkp/context.py:953-1052`; README:87-96 |
| unknown apps | n/a (they run unsandboxed on the host) | BETTER | `defaultPolicy = "strict"`. | `opts:634-648`; vm-strict |
| app identity | bound to a GPG-signed remote | PARTIAL (compensating control) | Heuristics plus a corroborated Flathub match. A package-only ID is never in a reserved bus-name namespace (`org.freedesktop`, ...) or above a Flathub ID, and is refused at launch while a Flatpak with that ID is installed, another program owns a bus name below it, or the bus would start a host program for one (architecture.md §5.2). | `run/mod.rs:459-473`; vm-strict D5; `FP:common/flatpak-dir.c:4667-4690` |
| effective-permission view | `flatpak info --show-permissions`, `--file-access` | HAVE | `flatnix-run --show-permissions` and `--file-access <path>` (by app ID or `--profile`), in Flatpak's output format, with runtime and Flatpak overrides applied by the launch's own code. Not yet through the flatpak shim's `flatpak info`. Build time: `flatnixReport`. | `run/info.rs`; `launcher/tests/run_info_cli.rs`; arch §6.16 |
| document portal file-access check | XDP asks `flatpak info --file-access` | PARTIAL | It asks the installed Flatpak of the same ID. It never grants more than the profile mounts. | README Known gaps |
| USB (`--usb`, `--nousb`, USB portal) | `[USB Devices]`, `check_usb_portal` | PARTIAL | Parsed and written to `.flatpak-info`. No portal test. | `ctx/mod.rs:1153-1159`; `run/portal.rs:43-55` |

## 3. Desktop integration and runtime UX

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| desktop-file export (Exec rewrite, `@@` file forwarding, `X-Flatpak`) | `export_desktop_file()` | HAVE | Original file names are kept. A hidden `<appId>.desktop` alias is added for the portal. | `mkp/wrap.py:1678-1684,1715-1806`; vm-basic |
| desktop-entry key allowlist | `allowed_desktop_entry_keys`, `Type` Application or Service | HAVE (slightly stricter) | Flatpak's key lists for `[Desktop Entry]`, `[Desktop Action *]` and D-Bus services; other types and groups are removed; the D-Bus file name must be `<Name>.service`. Stricter: localised variants only for display keys, files GKeyFile would refuse are removed, autostart conditions become `Hidden=true`. | arch §5.4.1; `mkp/exports.py`; lib check `export-sanitisation`; `FP:common/flatpak-dir.c:313-483,8684-8985` |
| export name filter (app-ID prefix) | yes | PARTIAL (deliberate) | Desktop IDs are kept so favourites keep working. Icons, MIME packages and metainfo are mirrored without a name filter. Every shipped Exec still runs sandboxed. | arch §5.4; `wrap.py:140-151` |
| MIME package sanitisation | `rewrite_mime_xml` drops `<magic>` and forces glob weight 5 | HAVE (slightly stricter) | Also drops `<root-XML>`, `<treemagic>`, `<magic-deleteall/>`, `<glob-deleteall/>`, foreign elements and DTDs; the generated database is not exported. | arch §5.4.1; `mkp/exports.py`; `FP:common/flatpak-dir.c:8560-8615` |
| search providers, KRunner plugins | `DefaultDisabled=true` forced for GNOME Shell search providers; KRunner D-Bus plugins filtered by name prefix and a key allowlist | HAVE (slightly stricter) | Search providers must also name one of the app's desktop IDs and a bus name it may own; KRunner plugins may also be named after an owned name, lose `Exec`, and must point at a bus name the app may own. | arch §5.4.1; `mkp/exports.py`; `FP:common/flatpak-dir.c:8500-8550,9098-9104`; `FP:common/flatpak-context.c:4380-4387` |
| D-Bus session services | `<appId>`/`<appId>.*` | HAVE (slightly wider) | Also names the context may own. Exec goes through the launcher. | `wrap.py:1627-1656`; vm-sandbox |
| systemd user units, package autostart | not exported | NOT APPLICABLE (made safe) | Units and autostart are rewritten through the launcher; `.wants` links are dropped. | arch §5.4; vm-basic |
| shell, plugin and extension code | not exported | HAVE | Swept and listed. | arch §5.4; vm-basic |
| `flatpak run <id>`, `--command` | yes | HAVE | Wrapped `bin/*` scripts, and the `flatpak` shim (`--command` in the app's closure; `--file-forwarding` refused, and the app id must be the launching portal entry's, arch §6.15). Next to a system Flatpak only with `flatpakShim.enable = true`. | `shim.rs`; arch §6.15; vm-background |
| run options `--cwd`, `--die-with-parent`, `--parent-*`, `--instance-id-fd`, `--app-path`, `--usr-path`, fd binds | yes | MISSING | The env allowlist acts like a permanent `--clear-env`. | `flatnix-run.rs:38-95`; `FP:app/flatpak-builtins-run.c:160-186` |
| bus toggles (`--no-a11y-bus`, `--no-documents-portal`, `--log-*-bus`) | per run | PARTIAL | Global options `a11yBus` and `documentPortal`; `FLATNIX_LOG_DBUS`. | `opts:774-788` |
| `flatpak ps` | instance dirs | HAVE | With a real flatpak (vm-sandbox, vm-background-flatpak) and natively in the shim without one (vm-background). | `shim.rs` `ps`; `tests/vm/helpers.py` |
| `flatpak kill` | yes | HAVE | Real flatpak or the shim's own (which checks the sandbox's `/.flatpak-info` first); vm-background(-flatpak). | `shim.rs` `kill` |
| `flatpak enter` | yes | PARTIAL (untested) | `/run/.userns` is bound. | `run/mod.rs:688`; rm2 §4 |
| `flatpak info`, `list` | yes | MISSING | No deploy; `flatnixReport` stands in at build time. | |
| Background portal (autostart) | writes `Exec=flatpak run ...` | HAVE | Through the `flatpak` shim; next to a system Flatpak only with `flatpakShim.enable = true`. | arch §6.15; vm-background |
| background monitor | instance list | HAVE | `BackgroundApps`, `SetStatus`, kill without permission. | vm-background |
| DynamicLauncher portal | `Exec=flatpak run` | HAVE (opt-in) | Through the shim; no `TryExec`. Not reachable unless `apps.<name>.dynamicLauncher = true` (defence in depth; the proxy refuses it, every other portal stays reachable). | arch §6.7, §6.15; vm-background |
| Spawn portal (`org.freedesktop.portal.Flatpak`) | `flatpak-portal` | MISSING; IN PROGRESS (`feat/spawn-portal`) | Effort L. The design must include the fd checks of Flatpak's CVE-2026-133845 fix. | rm2 §3b; `FP:portal/flatpak-portal.c:650` |
| `flatpak-spawn --host` | session helper HostCommand | PARTIAL | `flatpak-spawn` is on the sandbox `PATH` (via `flatpak-xdg-utils`). The talk-name is never taken from Flathub. Only the blocked-by-default case is tested. | `lib/wrapPackage.nix:44,236`; `mkp/context.py:963-964`; `helpers.py:649-653,1013` |
| Chromium/Electron inner sandbox (zypak) | zypak via Spawn | MISSING; IN PROGRESS (`feat/zypak`) | Disabled (`ELECTRON_DISABLE_SANDBOX=1`, `--no-sandbox`) and reported as CHECK. | README Known gaps; `wrap.py:175-186`; vm-electron-inner-sandbox |
| Steam / pressure-vessel, buildFHSEnv apps | Steam: Spawn sub-sandboxes; FHS envs: n/a | MISSING; IN PROGRESS (`feat/fhs-env`, `feat/steam`) | Built-in excludes, so they run unsandboxed. | `lib/data/excludes.json:10,16,215-217` |
| desktop components, terminals, IDEs | n/a | PARTIAL; IN PROGRESS (`fix/desktop-components`, PR #8) | A marker-file heuristic plus pname excludes; these run unsandboxed. | arch §5.1; `mkp/cli.py:250` |
| portals in general | identity by `/.flatpak-info` | HAVE (identity proven) | Only Documents and file forwarding are exercised end to end. | vm-sandbox |
| PipeWire portals (ScreenCast, Camera) | PipeWire tags clients | PARTIAL | The client is tagged `access=flatpak` (vm-sockets). No portal call is tested. | vm-sockets |
| MPRIS, tray, notifications | bus policy | HAVE (rules; no end-to-end test) | | `run/proxy.rs:96-98`; PARITY:76-90 |
| window mapping, startup notification | `X-Flatpak`, security context, activation token | HAVE | | vm-wayland, vm-electron |
| themes | GTK theme extensions | PARTIAL; IN PROGRESS (`feat/host-theming`) | Icon themes come from Nix profiles. There are no theme extensions; `~/.themes` needs a grant. | README Known gaps |
| fonts, locales, GPU drivers | runtime and extensions | HAVE / BY DESIGN via Nix | Host fonts with a generated fonts.conf, `LOCALE_ARCHIVE`, `/run/opengl-driver`. Only Mesa software rendering is tested. | `run/mod.rs:576,1671-1715`; vm-gpu |
| 32-bit (multiarch) | feature, GL32 | PARTIAL | The 32-bit driver closure is evaluated only. | README Known gaps |

## 4. Distribution and lifecycle

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| remotes | OSTree remotes | BY DESIGN via Nix | Substituters, flake inputs. Flathub is contacted only at DB refresh time. | `db/README.md` |
| install, uninstall | `flatpak install` | BY DESIGN via Nix, partial coverage | Only `environment.systemPackages`, `users.users.*.packages` and `home.packages`. Modules that add their package to these lists (`programs.firefox`, `programs.thunderbird`, `programs.steam`) are covered; a package a module references directly (`ExecStart`, environment variables, other wrappers) needs `wrapPackage`. Imperative `nix profile`, `nix run`, `nix shell` and `nix-env` are not wrapped (README Known gaps; `security-tradeoffs.md` §5.5). | `modules/wrap.nix:278`; README:408-414 |
| `uninstall --delete-data` | removes `~/.var/app/<id>` | MISSING | | |
| `--unused`, `pin`, `mask` | yes | BY DESIGN via Nix | GC, GC roots, pinning a nixpkgs version. | |
| update one app | `flatpak update <ref>` | MISSING (Nix limitation) | Apps update with nixpkgs. | |
| permission diff on update | "New permissions ... Proceed?" | PARTIAL | Upstream: the weekly DB PR lists changed apps for review. Users: activation lists the sandboxes a new generation widens or narrows, `flatnix-permissions-diff` compares any two generations, and an optional evaluation-time baseline (`permissionChanges.baseline`) warns or fails on Flathub permission changes. There is no interactive prompt. | `launcher/src/permdiff.rs`; `docs/updates.md` §2; `FP:app/flatpak-cli-transaction.c:1264,1522` |
| rollback | `update --commit` per ref | BETTER (atomic) | NixOS/HM generations roll back apps, wrappers and the DB together. | |
| payload signatures | GPG on commits and summary | BY DESIGN via Nix | narinfo signatures, `trusted-public-keys`. | README Binary cache |
| integrity of the Flathub DB | n/a | PARTIAL | Subsummaries are sha256-checked. `summary.idx.sig` is not GPG-verified. AppStream objects are not checksum-verified (`db/README.md`, "What is verified"). A human reviews each refresh PR. | `db/scrape.py:258-328` |
| freshness | live | PARTIAL | A weekly reviewed snapshot. The report shows its generation date, and evaluation warns when it is more than `databaseMaxAgeDays` (90) days older than nixpkgs. | `modules/wrap.nix` `databaseAgeWith`; `docs/updates.md` §1 |
| EOL, eol-rebase | warns, rebases, migrates `~/.var/app` data | EXACT (migration), DIFFERENT (notices) | IDs are mapped. The report shows EOL and rename notices, and `~/.var/app/<old>` is moved and symlinked at launch. An installed Flatpak of the old ID is left alone. | `launcher/src/run/appdata.rs`; `FP:common/flatpak-run.c:3436-3512` |
| verified and FLOSS flags | shown by software centres | PARTIAL | Stored, unused. | `db/scrape.py:583` |
| extensions (GL, codecs, locale, Debug, themes) | runtime extensions | PARTIAL | Nix closures cover most. There are no theme or Debug extensions. | arch §7 |
| software centres, libflatpak | GNOME Software, Discover | MISSING | Flatseal and software centres cannot see flatnix apps. | rm2:400-405 |
| size reporting, static deltas, bundles | yes | MISSING / Nix-level | `nix path-info -S`, `nix copy`, `nix bundle`. | |
| parental controls at install | yes | MISSING | | `FP:common/flatpak-dir.c:9869` |

## 5. Tooling, testing and project

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| build tooling | flatpak-builder, SDKs | BY DESIGN via Nix | flatnix wraps built packages. | `lib/wrapPackage.nix` |
| debug logging | `-v`, `--log-*-bus` | HAVE | `FLATNIX_DEBUG=1`, `FLATNIX_LOG_DBUS`. | README Debugging |
| dry run of the bwrap argv | none (`-v` prints it while launching) | BETTER | `--print-bwrap-args[=json] [--with-proxy]`. | `flatnix-run.rs:14,73-75` |
| crash dumps | `flatpak-coredumpctl` | PARTIAL | systemd-coredump works. There is no helper with closure and symbols. | |
| testing | 42 shell tests, C unit tests, ASAN | HAVE (different shape) | Cargo, Python and Nix checks, plus 14 NixOS VM tests on x86_64. aarch64 is build-only. The seccomp comparison and the probe parity run are manual. IFD-freedom is not enforced in CI. | `.github/workflows/ci.yml`; `tests/vm/README.md` |
| differential testing | n/a | BETTER (flatnix-only) | `tests/probe` diffs flatnix against Flatpak 1.18.6. | PARITY |
| fuzzing, sanitizers, audits | ASAN/LSAN, many external reporters | PARTIAL | The GVariant decoder is mutation-fuzzed. The launcher parsers are not fuzzed. There is no third-party review. | `db/tests/test_units.py:135-160` |
| security policy | supported-versions table, private list, CVE history | PARTIAL | `SECURITY.md` with private advisories; only `main` is supported. No releases. | `SECURITY.md` |
| documentation | about 51 man pages, docs.flatpak.org | PARTIAL | README, architecture, interfaces, schema, roadmap. No man pages, no tutorial. | `docs/` |
| shell completion, i18n | yes | MISSING | | |
| governance | org, code of conduct, stable branch | PARTIAL (bus factor 1) | | `CONTRIBUTING.md` |

## Security capabilities side by side

| Mechanism | Flatpak 1.18.6 | flatnix | Verdict |
|---|---|---|---|
| namespaces (user, mnt, pid, ipc, net) | yes | yes, same argv | identical |
| nested user namespaces blocked | `--disable-userns` with an unprivileged bwrap; seccomp only with a setuid bwrap | `--disable-userns`; setuid bwrap refused at module eval | identical in supported setups |
| NoNewPrivs, no capabilities | yes | yes | identical |
| seccomp | generated per app arch | pre-generated per host arch, byte-identical on x86_64 | identical on x86_64 (fails closed for foreign arches; 32-bit app compatibility is a separate gap) |
| TIOCSTI/TIOCLINUX, socket families, personality | yes | yes | identical |
| process-group isolation | `setpgid` | same `setpgid`, plus supervisor | identical (tested) |
| root filesystem | writable tmpfs | read-only; `$HOME` tmpfs | flatnix stricter |
| visible software | runtime + app | the app's store closure only; `/nix` and the daemon socket hidden even under `host` | flatnix stricter |
| environment | passthrough minus an unset list | allowlist | flatnix stricter |
| D-Bus filtering | xdg-dbus-proxy | xdg-dbus-proxy in its own bwrap, fail-closed, same rules | identical |
| Wayland | security context | security context (can be required) | identical |
| X11 | cookie filtering; abstract socket with network | same | identical (same weakness) |
| runtime-dir isolation | other sandboxes' instance data visible under `host` | guard dirs masked and refused | flatnix stricter |
| symlink-swap protection (persist, exports) | yes | yes | identical |
| portal identity | `/.flatpak-info` | `/.flatpak-info` (ro-bind-data) | identical |
| permission metadata | signed with the app | vendored Flathub snapshot for a different build; strict default | different; weaker binding, stricter defaults |
| host-escape grants in metadata | honoured | named grants stripped, reported as CHECK; `home`/`host` and whole xdg-config/xdg-data read-write kept and reported | flatnix stricter for named grants only |
| override files | grant and restrict | Flatpak's files restrict only; runtime overrides hardened and opt-in; a malformed or unreadable file aborts the launch | flatnix stricter |
| app identity | bound to a GPG-signed remote | heuristic, with a same-ID refusal | Flatpak stronger |
| exported desktop and service files | key allowlist, name prefix, MIME rewrite, `DefaultDisabled` search providers | Exec rewrites, unit and script sweep; no key allowlist, no MIME rewrite | Flatpak stronger on sanitisation; flatnix also neutralises units, scripts and plugins |
| sub-sandboxes (Spawn, zypak) | yes | no; Chromium sandbox disabled | Flatpak stronger |
| game launchers, FHS envs | Flathub builds are ordinary sandboxed apps; Steam games use Spawn sub-sandboxes | excluded, unsandboxed | Flatpak stronger |
| what is sandboxed | everything installed as a Flatpak | declared packages only; imperative Nix installs bypass | Flatpak stronger |
| parental controls | yes | no | Flatpak stronger |
| update visibility | permission prompt | reviewed DB PR upstream; silent for users | Flatpak stronger for users |
| maturity and review | long history, external reports, CVE process | v1, one author, no external review | Flatpak stronger |

## Where flatnix is stricter

- Read-only root, and `$HOME` as a tmpfs when not exported (arch §6.11,
  vm-basic, vm-strict).
- Environment allowlist instead of an unset list (arch §6.6, PARITY:224).
- Closure-only `/nix/store`. `/nix` and the nix-daemon socket stay hidden
  even under `filesystems=host`; Flatpak exposes them writable on NixOS
  (PARITY:215-221, vm-sandbox).
- Runtime-dir guard (`.flatpak`, `.flatpak-helper`, `.dbus-proxy`,
  `.flatnix`) refused for exports and masked under `host` (arch §6.3 H).
- Named host-escape grants (host-command and systemd bus names, raw buses,
  container sockets, autostart/systemd/shell paths) are never taken from
  Flathub (`mkp/context.py:953-1052`). Read-write `home`/`host` and whole
  `xdg-config`/`xdg-data` grants allow the same escape and are kept and
  reported, not stripped.
- Unknown apps get the strict profile (`opts:634-648`, vm-strict).
- Flatpak override files can only narrow (`run/mod.rs` `apply_flatpak_overrides`,
  vm-strict), and one that cannot be read aborts the launch instead of
  being ignored (arch §6.11).
- Runtime-override files are checked for owner, mode, type and size, read
  with O_NOFOLLOW, fail closed, and are masked from every sandbox
  (`launcher/src/overrides.rs`).
- `command` must resolve into the closure (arch §6.11).
- The seccomp generator rejects unknown `--arch` values
  (`seccomp/README.md:44-48`).
- Permission updates roll back atomically with the system generation.
- Side-effect-free dry run of the sandbox argv (`--print-bwrap-args`).

## Where Flatpak is stronger

- Sub-sandboxes through the Spawn portal, which zypak (Chromium/Electron),
  pressure-vessel (Steam) and IDEs use. flatnix disables the Chromium
  sandbox and leaves FHS and game launchers unsandboxed.
- App identity bound to a GPG-signed remote and the app's own metadata.
  flatnix uses heuristics and applies Flathub permissions to a different
  build.
- Export sanitisation:
  - the desktop and D-Bus service key allowlist (CVE-2026-97027);
  - MIME `<magic>` and glob-weight rewriting;
  - `DefaultDisabled` search providers;
  - app-ID prefix filtering of exported names.
- Coverage: every Flatpak-installed app is sandboxed. flatnix misses
  imperative Nix installs, packages that modules reference directly, raw
  store paths, excludes and desktop components.
- Permission-change prompt on update (flatnix shows the changes on
  activation and with `flatnix-permissions-diff`, without a prompt).
- Compatibility for 32-bit apps on 64-bit hosts (`PER_LINUX32`, multiarch by
  app arch). This is not a seccomp weakness.
- Parental controls (malcontent).
- A per-run `flatpak run` interface: `--devel`, `--sandbox`, context
  options and the fd and parent options.
- Maturity:
  - years of field use;
  - a CVE process with a supported-versions table;
  - security reports from outside researchers;
  - testing on many architectures and much hardware.

The full list of gaps, with priority and effort, is in [`TODO.md`](../TODO.md).
