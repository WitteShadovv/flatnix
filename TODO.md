# TODO

Everything flatnix does not have yet compared with Flatpak, plus the
non-code work a security tool needs. The reasoning and evidence are in
[`docs/flatpak-comparison.md`](docs/flatpak-comparison.md); design notes
for several items are in [`docs/roadmap-v2.md`](docs/roadmap-v2.md). The
trade-offs flatnix accepts today, with defaults and recommendations, are
in [`docs/security-tradeoffs.md`](docs/security-tradeoffs.md).

State as of 2026-12-17 (`development` @ `1e33c13`).

- **Priority.** P0 means a security hole in what flatnix claims today; there
  is none at this point. P1 is next, P2 is important, P3 is nice to have.
- **Effort.** S is days, M is one to two weeks, L is more.
- **In-progress items** name their branch and open PR. The work is not
  merged into `development` yet. Done items name the PR that merged them.

Sections are ordered by the highest priority they contain.

## Sub-sandboxes and nested sandboxes

- [x] **Spawn portal** — `org.freedesktop.portal.Flatpak` Spawn for flatnix apps through `flatnix-spawn` and flatnix's own flatpak-portal: sub-sandboxes, relaunches with `usr-fd`/`app-fd` (only for `spawn = "all"`), per-app access (default `none`), `--assert-userns-disabled`, `--instance-id-fd`; the portal version that carries the CVE-2026-133845 fix is asserted (P1, L) [DONE: #25; `docs/spawn.md`; `vm-spawn`, `vm-spawn-intercept`, `eval-spawn-portal-version`]
- [x] **Chromium/Electron inner sandbox via zypak** — `chromiumSandbox = "zypak"` is the default where Spawn is available; without Spawn browsers stay unwrapped and Electron apps run with the sandbox disabled (P1, L) [DONE: #29; `docs/spawn.md` §6; `vm-zypak`, `vm-zypak-off`]
- [x] **Steam / pressure-vessel** — Steam runs sandboxed in FHS mode with Spawn relaunches; it needs `apps.steam.spawn = "all"` and `apps.steam.x11 = "flatpak"` (P2, L) [DONE: #30, #55; `vm-steam-fhs` covers the offline bootstrap only]
- [ ] **Steam beyond the offline bootstrap** — the client update, login, games, Proton and a real Steam Linux Runtime are untested; they need the network (`tests/vm/README.md` manual checklist) (P2, M)
- [x] **buildFHSEnv apps** — FHS mode: the package's FHS root inside the flatnix sandbox, its own bubblewrap options not applied (P2, L) [DONE: #26, #48, #49; arch §5.10, §6.14; `vm-fhs-env`, `vm-fhs-libs`]
- [ ] **Other FHS game launchers** — Lutris, Heroic, Bottles, `steam-run`, appimage-run, ... stay in the built-in excludes until each has its own VM test; `extraPackagesToWrap` sandboxes one today (P2, M) [`lib/data/excludes.json`; README Known gaps]
- [x] **Sandboxes for CLI tools and coding agents** — opt-in `security.flatnix.cli.<name>` and `flatnix-shell` (P3, L) [DONE: #11, #46; `docs/cli-sandbox.md`]
- [ ] **Sandboxed mode for terminal emulators and IDEs** — decide whether to offer one. Today they are excluded and run unsandboxed (P3, L) [README Known gaps]

## Export sanitisation (security)

- [x] **Desktop-entry and D-Bus service key allowlist** — Flatpak's `allowed_desktop_entry_keys`, action and D-Bus key lists, `Type` Application/Service, `<Name>.service` file names, strict GKeyFile parsing with canonical output; autostart conditions become `Hidden=true` (arch §5.4.1; `lib/mkprofile/flatnix_mkprofile/exports.py`) (P1, M)
- [x] **MIME package rewriting** — `<magic>` (and `*-deleteall`) dropped, glob weight 5, DTDs refused, generated database not exported (arch §5.4.1) (P1, S)
- [x] **Search providers disabled by default** — `DefaultDisabled=true` plus own `DesktopId`/`BusName`; KRunner plugins filtered by name prefix (or owned name), key allowlist and an ownable `X-Plasma-DBusRunner-Service` (arch §5.4.1) (P1, S)
- [ ] **Key-filter the other launch points** — KDE service menus, file-manager actions and contractor files are rewritten through the launcher but keep all their keys (Flatpak exports none of them) (P2, M) [arch §5.4.1]
- [ ] **Name filter for icons, MIME and metainfo** — consider an app-ID prefix filter for these, while keeping desktop IDs as they are (P3, M) [arch §5.4]

## `flatpak` shim and portals that write `flatpak run`

- [x] **Require store-backed profiles in the shim** — profiles come only from store-backed app indexes named by the shim's store configuration; the index and every profile must resolve into `/nix/store`, `XDG_DATA_DIRS` is not searched (P1, S) [DONE: #41; arch §6.15]
- [x] **Install and wire the `flatpak` shim** — `/etc/flatnix/apps.json` (NixOS, per-user sections) or a store index (standalone HM); `flatpakShim.enable`: on without Flatpak, opt-in next to it with a warning (P1, S) [DONE: #41; arch §6.15]
- [x] **Background portal / autostart** — `vm-background`: `RequestBackground`, systemd-xdg-autostart-generator, the background monitor (`BackgroundApps`, `SetStatus`, kill without permission) (P1, S) [DONE: #41; rm2 §1]
- [x] **DynamicLauncher portal** — `vm-background`: `PrepareInstall`/`Install`, the portal's `Launch` and `gio launch` (P1, S) [DONE: #41; rm2 §2]
- [x] **Native `ps`/`kill` in the shim** — for systems without a real Flatpak; flatnix instances only, `kill` verifies the sandbox's `/.flatpak-info` (P2, S) [DONE: #41; rm2 §4]
- [x] **Shim option handling** — `--arch` must match, `--branch`/`--installation`/`--user`/`--system` are documented no-ops, every other option is refused (P3, S) [DONE: #41; README "Background apps, autostart and launchers"]

## Updates, identity and Flathub DB trust

- [x] **Permission-change visibility** — per-generation permission manifests, a diff on activation and `flatnix-permissions-diff`, and an optional evaluation-time baseline check of the Flathub layer (`permissionChanges.*`). This is the counterpart of Flatpak's "New permissions" prompt, without the prompt (P1, M) [DONE: `feat/update-trust`; `docs/updates.md` §2; FP `app/flatpak-cli-transaction.c:1264,1522`]
- [x] **DB staleness warning** — the report shows the generation date, and evaluation warns when the DB is older than `databaseMaxAgeDays` (90) against the nixpkgs date (P1, S) [DONE: `feat/update-trust`; `docs/updates.md` §1]
- [x] **eol-rebase data migration** — when `eolRebasedFrom` is set and only `~/.var/app/<old>` exists, move it and leave a symlink, as Flatpak does; an installed Flatpak of the old ID is left alone (P1, M) [DONE: `feat/update-trust`; `launcher/src/run/appdata.rs`; FP `common/flatpak-run.c:3436-3512`]
- [ ] **Verify Flathub DB provenance** — GPG-verify `summary.idx.sig` and checksum-verify the AppStream OSTree objects. `db/README.md` now states what is and is not verified (done in `feat/update-trust`) (P2, M) [`db/scrape.py:258-328`]
- [x] **EOL notices** — the report shows the `eol` message and renames (`eolRebasedFrom`) (P2, S) [DONE: `feat/update-trust`; `docs/updates.md` §3]
- [ ] **Use the `verified` and FLOSS flags** — show them in the report and offer an optional policy for unverified entries (P2, S) [`db/scrape.py:583`]
- [x] **Document imperative-install coverage** — `nix profile`, `nix-env`, `nix run`, `nix shell` and raw store paths bypass flatnix (README Known gaps; `docs/security-tradeoffs.md` §5.5)
- [ ] **`wrap` helper for imperative use** — optionally add a `nix run flatnix#wrap -- <installable>` helper (P3, S)
- [ ] **Per-app update and rollback pattern** — document how to pin or overlay one app; optionally add a helper (P2, M)
- [ ] **App identity binding** — a stronger binding than heuristics plus a corroborated Flathub match (P3, L) [arch §1, §5.2]
- [ ] **Same-ID `~/.var/app` sharing** — documented (README Known gaps; `docs/security-tradeoffs.md` §4.5); still open: an isolation switch, and a test of a flatnix app next to an installed Flatpak of the same Flathub ID (`vm-strict` covers only the refusal of a package-claimed ID) (P3, S)
- [ ] **Beta-branch permissions** — scrape flathub-beta and test it (P3, S) [`db/README.md:228-232`]

## Permissions and overrides

- [x] **Effective-permissions view** — `flatnix-run --show-permissions` and `--file-access` (arch §6.16)
- [ ] **`flatpak info --show-permissions` / `--file-access` in the flatpak shim** — map the app ID through the shim's index and run `flatnix-run --profile <p> --show-permissions [--file-access <path>]`; `flatnix-run` itself is not on `PATH` (P2, S) [arch §6.16]
- [x] **Fail closed on malformed Flatpak override files** — a broken or unreadable file aborts the launch (arch §6.11)
- [x] **Accept `--share-if` in the Nix option type** — and `--usb-list`, `--no-desktop` (`eval-finish-arg-type`)
- [ ] **Graduate runtime overrides** — add the `host.json` switch, the shim `override` subcommand with `--show`/`--reset`, and decide on Flatpak-dir compatibility. Then reconsider the default (P2, M) [rm2 §5]
- [ ] **Override writer / Flatseal grants** — a supported way for users to grant per app without a rebuild. Today Flatseal cannot list flatnix apps and its grants are ignored (P2, M) [rm2 §5, open questions]
- [ ] **Per-run CLI options** — `--command`, context options, `--cwd`, `--die-with-parent`, `--devel` and per-run bus toggles in `flatnix-run` and the shim, where they do not weaken the declarative policy (P2, M) [`launcher/src/bin/flatnix-run.rs:38-95`]
- [ ] **Document portal file access** — the FileChooser check asks the installed Flatpak of the same ID, not flatnix. Provide a flatnix answer (P2, M) [README Known gaps]
- [x] **Remaining finish-args** — `usb-list` and `no-desktop` are accepted; `env-fd` and `usb-list-file` are refused by design (docs/interfaces.md 5.3)
- [ ] **Global permissions option** — `security.flatnix.overrides` generating `/etc/flatnix/overrides/global` (P3, S) [rm2:358]
- [ ] **Per-app `no-a11y-bus` and `no-documents-portal`** — today these are global options. Also align a11y proxying with Flatpak when there is no session bus (P3, S) [`modules/common-options.nix:774-788`; arch §6.10]
- [ ] **Permission-store CLI** — test that `flatpak permission-*` and `document-*` work for flatnix IDs, then document them or add a thin wrapper (P3, S)

## Testing and validation

- [ ] **Independent human security review** — a review of the launcher, the profile builder and the module guards by someone outside the project (P1, L)
- [ ] **aarch64 VM tests and hardware runs** — today aarch64 is built only. Needs a KVM-capable runner or real hardware, and a byte comparison of the aarch64 seccomp filters (P1, M) [README status note; `.github/workflows/ci.yml`]
- [x] **Fuzz the launcher parsers** — cargo-fuzz targets for the key-file, profile, override, finish-args, D-Bus, Spawn-request and shim parsers, run weekly; the seccomp generator runs under sanitizers (`seccomp-sanitizers`) (P1, M) [DONE: #63; `launcher/fuzz/`, `.github/workflows/fuzz.yml`]
- [ ] **Fuzz target for the shim's `gshell.rs`** — the `g_shell_parse_argv` port that decides whether a line is a portal entry's line (P2, S) [arch §6.15]
- [ ] **Real-hardware GPU tests** — Intel, AMD, NVIDIA, Mali and `/dev/kfd`. Only Mesa software rendering is tested (P2, M) [README Known gaps]
- [ ] **Untested forwarding paths** — pcsc, cups, gpg-agent, ssh-auth, real PulseAudio, real Xorg and remote X11, `per-app-dev-shm`, systemd scope naming, setuid-bwrap refusal (P2, M) [README:202-213]
- [ ] **`flatpak enter` test** — `kill` is covered by `vm-background` (native) and `vm-background-flatpak` (real flatpak) (P2, S) [rm2 §4]
- [ ] **`flatpak-spawn --host` positive test** — a VM test with an explicit `--talk-name=org.freedesktop.Flatpak` grant. Also fix rm2 §3a, because `flatpak-spawn` is already on the sandbox `PATH` via `flatpak-xdg-utils` (P2, S) [`lib/wrapPackage.nix:44,236`; rm2 §3a]
- [ ] **USB portal test** — `--usb`/`--nousb` lists, `has-usb-portal`, `--device=usb` (P2, M)
- [ ] **CI hardening** — run `nix flake check --option allow-import-from-derivation false`, and run `seccomp/tests/compare-with-flatpak.sh` and the probe parity diff on a schedule (P2, S) [`justfile`; `tests/probe/PARITY.md`]
- [ ] **Flaky VM checks** — `vm-steam-fhs` samples a short-lived process with an empty `/proc/<pid>/status` (skip such entries before asserting Seccomp/NoNewPrivs); `vm-sockets` reads a paplay sink-input before PipeWire has attached it to a sink (P2, S) [`tests/vm/steam.nix`, `tests/vm/sockets.nix`]
- [ ] **Portal end-to-end tests** — FileChooser, OpenURI (`xdg-open`), Notification, Settings, Secret, ScreenCast and Camera called from inside a sandbox (P3, S)
- [ ] **Search-provider and KRunner activation test** — after the `DefaultDisabled` fix (P3, S)
- [ ] **Tray, notifications and MPRIS end-to-end tests** (P3, S)
- [ ] **Home Manager variants** — `useUserPackages=false`, `useGlobalPkgs=false` and `programs.gpg` are only evaluated (P3, S)

## Project and security process

- [ ] **Releases and support window** — tag v1.0, keep a changelog per release, and define which versions get security fixes (P1, S) [`CHANGELOG.md`; `SECURITY.md`]
- [ ] **Governance** — a second maintainer, a code of conduct and a public advisory history (P1, M) [`CONTRIBUTING.md`]
- [ ] **User documentation** — man pages (`flatnix-run(1)`, options from `options-doc`), a tutorial and per-app troubleshooting (P2, M)
- [ ] **Shell completion** for `flatnix-run` (P3, S)
- [ ] **i18n of user-facing messages** (P3, M)
- [ ] **nixpkgs upstreaming** — check whether a package exists; package the launcher and filters (P3, L)

## Sandbox features and hardening

- [ ] **32-bit app compatibility on 64-bit hosts** — `PER_LINUX32` and multiarch selected by app arch. This is compatibility, not a seccomp hole: a foreign arch without multiarch fails closed (P2, M) [`seccomp/filters.nix:41-61`; `seccomp/README.md`]
- [ ] **Run-time devel/debug mode** — an opt-in variant with gdb, strace, debug outputs and the devel filter. Map shim `--devel` to it and document the workflow (P2, M) [arch §6.5; `lib/wrapPackage.nix:165`]
- [ ] **dconf `[X-DConf]` binds** (P2, M) [arch §7; README Known gaps]
- [x] **Desktop-component detection** — name-free detection, launcher-only entries, CHECK for strict unknowns, and merged HM reports (P2, M) [DONE: #8; arch §5.1.1, §5.1.2]
- [x] **Theme support** — host theming: the host's GTK themes, `~/.themes`, `~/.icons`, toolkit configuration and selected Qt theme plugins, read-only (`hostTheming`, on by default) (P3, M) [DONE: #28; README Theming; arch §6.13]
- [ ] **Theme extensions** — Flatpak's `org.gtk.Gtk3theme.*` and Kvantum extensions have no equivalent; Qt plugins from another nixpkgs than the app's are skipped (P3, M) [README Known gaps]
- [ ] **Parental controls** — a malcontent app-filter check at launch, or a documented decision that it does not apply (P3, M) [FP `common/flatpak-run.c:3051`]
- [ ] **Coredump helper** — an equivalent of `flatpak-coredumpctl` that opens a dump with the app's closure and symbols (P3, S)

## Lifecycle conveniences

- [ ] **`--delete-data` equivalent** — list or remove `~/.var/app/<id>` for app IDs no longer in the config (P3, S)
- [ ] **Size reporting** — scrape the sizes in `xa.data` and/or report `nix path-info -S` per wrapped app (P3, S)
- [ ] **Software-centre visibility** — a PackageKit/AppStream listing or a flatnix GUI/CLI. Do not fake a Flatpak deploy (P3, L) [rm2:400-405]
- [ ] **Document Nix equivalents** — `nix copy` and `nix bundle` instead of bundles, `auto-optimise-store` instead of OSTree dedup, and no static deltas (P3, S)
