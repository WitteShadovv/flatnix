# TODO

Open work: what flatnix does not have yet compared with Flatpak, and the
non-code work a security tool needs. Finished work is listed in
[`CHANGELOG.md`](CHANGELOG.md).

[`docs/flatpak-comparison.md`](docs/flatpak-comparison.md) has the
comparison behind this list, and
[`docs/security-tradeoffs.md`](docs/security-tradeoffs.md) the trade-offs
flatnix accepts today, with defaults and recommendations.
[`docs/roadmap-v2.md`](docs/roadmap-v2.md) has design notes for several
items.
[Section 6](docs/roadmap-v2.md#6-further-ideas-batch-2) of it has
design notes for further, opt-in features that are not listed below
yet: narrowing broad grants, an audit mode, notifications for blocked
actions, per-app network control, `flatnix run`, dconf binds, Steam and
other FHS apps, provenance and CVE reports, per-app seccomp, a
permissions viewer, permission diffs in CI, aarch64 VM tests, and test,
fuzzing and audit work.

Each item has a priority and an effort:

- **Priority.** P0 is a security hole in what flatnix claims today; there
  is none at the moment. P1 is next, P2 is important, P3 is nice to have.
- **Effort.** S is days, M is one to two weeks, L is more.

An item that is in progress names its branch and pull request. Sections
are ordered by the highest priority they contain.

## Testing and validation

- [ ] **Independent human security review**: a review of the launcher, the
  wrapper builder and the module guards by someone outside the project.
  The scope is in
  [`docs/security-audit-scope.md`](docs/security-audit-scope.md). (P1, L)
- [ ] **aarch64 VM tests and hardware runs**: today aarch64 is built only.
  GitHub's arm64 runners and arm64 cloud servers such as Hetzner's have no
  KVM, so this needs a self-hosted runner on arm64 hardware, and a byte
  comparison of the aarch64 seccomp filters ([Platforms and NixOS releases](docs/compatibility.md#platforms-and-nixos-releases);
  `.github/workflows/ci.yml`). (P1, M)
- [ ] **Fuzz targets for the parsers still to come**: the proxy log parser
  of the audit mode and the GVDB reader of the dconf binds, once they
  exist; the other parsers have targets, and `gshell.rs` is covered by
  `gshell_glib`
  ([roadmap-v2.md §6.15](docs/roadmap-v2.md#615-fuzzing-the-remaining-parsers);
  [`launcher/fuzz/README.md`](launcher/fuzz/README.md)). (P3, S)
- [ ] **Real-hardware GPU tests**: Intel, AMD, NVIDIA, Mali and `/dev/kfd`.
  Only Mesa software rendering is tested
  ([`tests/vm/README.md`, Not covered](tests/vm/README.md#not-covered)).
  (P2, M)
- [ ] **Untested forwarding paths**: pcsc, cups, real PulseAudio, real Xorg
  and remote X11, `per-app-dev-shm`, systemd scope naming and the refusal
  of a setuid `bwrap`
  ([`tests/vm/README.md`, Not covered](tests/vm/README.md#not-covered)).
  (P2, M)
- [ ] **`flatpak enter` test**: `kill` is covered by `vm-background` (the
  shim's own) and `vm-background-flatpak` (the real `flatpak`)
  ([roadmap-v2.md §4](docs/roadmap-v2.md#4-flatpak-ps-kill-enter)). (P2, S)
- [ ] **`flatpak-spawn --host` positive test**: a VM test with an explicit
  `--talk-name=org.freedesktop.Flatpak` grant. `flatpak-spawn` is already
  on the sandbox `PATH` through `flatpak-xdg-utils`
  ([roadmap-v2.md §3a](docs/roadmap-v2.md#3a-flatpak-spawn---host-session-helper)).
  (P2, S)
- [ ] **USB portal test**: `--usb` and `--nousb` lists, `has-usb-portal`,
  `--device=usb`. (P2, M)
- [ ] **CI hardening**: run
  `nix flake check --option allow-import-from-derivation false`, and run
  `seccomp/tests/compare-with-flatpak.sh` and the probe parity diff on a
  schedule (`justfile`; [`tests/probe/PARITY.md`](tests/probe/PARITY.md)).
  (P2, S)
- [ ] **Flaky VM checks**: `vm-steam-fhs` samples a short-lived process
  with an empty `/proc/<pid>/status` (skip such entries before asserting
  `Seccomp` and `NoNewPrivs`); `vm-sockets` reads a paplay sink-input
  before PipeWire has attached it to a sink (`tests/vm/steam.nix`,
  `tests/vm/sockets.nix`). (P2, S)
- [ ] **Portal end-to-end tests**: FileChooser, OpenURI (`xdg-open`),
  Notification, Settings, Secret, ScreenCast and Camera, called from
  inside a sandbox. (P3, S)
- [ ] **Search-provider and KRunner activation test**: search providers
  are exported with `DefaultDisabled=true`
  ([architecture.md §5.4.1](docs/architecture.md#541-export-sanitisation-flatpaks-export-rules));
  test that they still activate once enabled. (P3, S)
- [ ] **Tray, notifications and MPRIS end-to-end tests**. (P3, S)
- [ ] **Home Manager variants**: `useUserPackages = false`,
  `useGlobalPkgs = false` and `programs.gpg` are only evaluated. (P3, S)

## Project and security process

- [ ] **Releases and support window**: tag v0.1.0, keep a changelog per
  release, and define which versions get security fixes
  ([`CHANGELOG.md`](CHANGELOG.md), [`SECURITY.md`](SECURITY.md)). (P1, S)
- [ ] **Governance**: a second maintainer, a code of conduct and a public
  advisory history ([`CONTRIBUTING.md`](CONTRIBUTING.md)). (P1, M)
- [ ] **User documentation**: man pages (`flatnix-run(1)`, options from
  `options-doc`), a tutorial and per-app troubleshooting. (P2, M)
- [ ] **Shell completion** for `flatnix-run`. (P3, S)
- [ ] **i18n of user-facing messages**. (P3, M)
- [ ] **nixpkgs upstreaming**: check whether a package exists; package the
  launcher and filters. (P3, L)

## Updates, identity and Flathub database trust

- [ ] **Verify the AppStream objects**: the summary's signature is
  verified, so every permission is covered; the AppStream `.commit`,
  `.dirtree` and `.filez` objects behind `desktop-id-index.json` are not.
  Recompute their sha256 against the OSTree object names, from the
  `appstream2/<arch>` commit that the signed summary lists
  (`fetch_appstream` in `db/scrape.py`).
  [`db/README.md`](db/README.md#what-is-verified-and-what-is-not) states
  what is checked today. (P2, S)
- [ ] **Use the `verified` and FLOSS flags**: the database records them
  (`verified` and `floss` in `db/scrape.py`). Show them in the report and
  offer an optional policy for unverified entries. (P2, S)
- [ ] **"Became unsandboxed" in `flatnix-permissions-diff`**: an app that
  an update moves from sandboxed to unsandboxed (new desktop-component
  signals, `passthru.flatnixSkip`) drops out of the permissions manifest
  and is shown as `removed`; `--exit-code` ignores it. Record the
  unsandboxed packages of a generation in the manifest (the builder's
  `nix-support/flatnix-manifest.json` of passthrough wrappers, and the
  packages skipped at evaluation time) and count the move as widening
  ([security-tradeoffs.md 4.8](docs/security-tradeoffs/04-identity-permissions-and-data.md#48-permission-changes-on-update-shown-not-prompted),
  `launcher/src/permdiff.rs`). (P2, M)
- [ ] **Per-app update and rollback pattern**: document how to pin or
  overlay one app; optionally add a helper. (P2, M)
- [ ] **`wrap` helper for imperative use**: optionally add a
  `nix run flatnix#wrap -- <installable>` helper. Imperative installs are
  not wrapped today
  ([security-tradeoffs.md 5.5](docs/security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)).
  `flatnix run` (`imperativeRun.enable`,
  [roadmap-v2.md 6.5](docs/roadmap-v2.md#65-sandboxing-imperative-runs-flatnix-run))
  covers trying a package with an installed configuration's settings. This
  helper is the other half: it would work without a flatnix configuration
  (the library's defaults, from the flatnix flake) and could also print a
  wrapper for `nix profile install`; it can reuse `lib.wrapImperative`.
  (P3, S)
- [ ] **App identity binding**: a stronger binding than heuristics plus a
  corroborated Flathub match
  ([architecture.md §1](docs/architecture.md#1-goal-and-threat-model),
  [§5.2](docs/architecture.md#52-app-id-resolution-per-group)). (P3, L)
- [ ] **Same-ID `~/.var/app` sharing**: documented in
  [security-tradeoffs.md 4.5](docs/security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id),
  with a warning at launch and a `vm-strict` test of the coexistence.
  Still open: an isolation switch (a separate data directory while a
  Flatpak of the same ID is installed, opt-in). (P3, S)
- [ ] **Beta-branch permissions**: scrape flathub-beta and test it
  ([`db/README.md`](db/README.md)). (P3, S)

## Sub-sandboxes and nested sandboxes

- [ ] **Steam beyond the offline bootstrap**: the client update, login,
  games, Proton and a real Steam Linux Runtime are untested; they need the
  network ([`tests/vm/README.md`, Steam: manual checklist](tests/vm/README.md#steam-manual-checklist)).
  (P2, M)
- [ ] **Other FHS game launchers**: Lutris, Heroic, Bottles, `steam-run`,
  appimage-run and others stay in the built-in excludes until each has its
  own VM test. `extraPackagesToWrap` sandboxes one today
  (`lib/data/excludes.json`;
  [`buildFHSEnv` packages](docs/apps.md#buildfhsenv-packages);
  [security-tradeoffs.md 5.4](docs/security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy)).
  (P2, M)
- [ ] **Sandboxed mode for terminal emulators and IDEs**: decide whether to
  offer one. Today they are built-in excludes and run unsandboxed
  ([security-tradeoffs.md 5.4](docs/security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy)).
  (P3, L)

## Export sanitisation (security)

- [ ] **Name filter for icons, MIME and metainfo**: consider an app ID
  prefix filter for these, while keeping desktop IDs as they are
  ([architecture.md §5.4](docs/architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart)).
  (P3, M)

## Permissions and overrides

- [ ] **`flatpak info --show-permissions` / `--file-access` in the
  `flatpak` shim**: map the app ID through the shim's index and run
  `flatnix-run --profile <p> --show-permissions [--file-access <path>]`.
  `flatnix-run` itself is not on `PATH` (architecture.md §6.16). (P2, S)
- [ ] **Graduate runtime overrides**: add the `host.json` switch and the
  shim's `override` subcommand with `--show` and `--reset`, and decide on
  compatibility with Flatpak's directory. Then reconsider the default
  ([roadmap-v2.md §5](docs/roadmap-v2.md#5-per-user-permission-overrides-flatpak-override-flatseal)).
  (P2, M)
- [ ] **Override writer and Flatseal grants**: a supported way for users to
  grant permissions per app without a rebuild. Today Flatseal cannot list
  flatnix apps and its grants are ignored
  ([roadmap-v2.md, Interoperating with Flatpak tooling](docs/roadmap-v2.md#interoperating-with-flatpak-tooling)).
  (P2, M)
- [ ] **Per-run CLI options**: `--command`, context options, `--cwd`,
  `--die-with-parent`, `--devel` and per-run bus toggles in `flatnix-run`
  and the shim, where they do not weaken the declarative policy (`parse`
  in `launcher/src/bin/flatnix-run.rs`). (P2, M)
- [ ] **Document portal file access**: the FileChooser check asks the
  installed Flatpak of the same app ID, not flatnix (without one, the
  `flatpak` shim answers). Provide a flatnix answer in that case too
  ([security-tradeoffs.md 6.4](docs/security-tradeoffs/06-host-exposure.md#64-the-document-portal-asks-the-installed-flatpak)).
  (P2, M)
- [ ] **Global permissions option**: `security.flatnix.overrides`,
  generating `/etc/flatnix/overrides/global`
  ([roadmap-v2.md §5](docs/roadmap-v2.md#5-per-user-permission-overrides-flatpak-override-flatseal)).
  (P3, S)
- [ ] **Per-app `no-a11y-bus` and `no-documents-portal`**: today these are
  the global options `a11yBus` and `documentPortal`. Also align a11y
  proxying with Flatpak when there is no session bus (architecture.md
  §6.10). (P3, S)
- [ ] **Permission-store CLI**: test that `flatpak permission-*` and
  `flatpak document-*` work for flatnix app IDs, then document them or add
  a thin wrapper. (P3, S)

## Sandbox features and hardening

- [ ] **32-bit app compatibility on 64-bit hosts**: `PER_LINUX32`, and
  multiarch selected by the app's architecture. This is compatibility, not
  a seccomp hole: a foreign architecture without multiarch fails closed
  (`seccomp/filters.nix`; [`seccomp/README.md`](seccomp/README.md)).
  (P2, M)
- [ ] **Audio isolation**: an app with the PulseAudio socket can record
  every source and control other apps' streams, and reaches the sound
  cards past the server through `/dev/snd`, as under Flatpak. Any option
  must also withhold `/dev/snd`. Options:
  a filtering proxy for the PulseAudio protocol, a WirePlumber access
  policy per app, microphone access through a portal; none is built
  ([trade-off 6.7](docs/security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket);
  [roadmap-v2.md §6.18](docs/roadmap-v2.md#618-audio-isolation)). (P2, L)
- [ ] **Run-time devel and debug mode**: an opt-in variant with gdb,
  strace, debug outputs and the devel filter. Map the shim's `--devel` to
  it and document the workflow (architecture.md §6.5). (P2, M)
- [ ] **dconf `[X-DConf]` binds on by default**: built behind
  `dconf.enable` (off); decide whether to turn it on for everyone once
  tested, as under Flatpak
  ([trade-off 4.17](docs/security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path);
  [roadmap-v2.md §6.6](docs/roadmap-v2.md#66-dconf-binds-and-migrate-path)). (P2, S)
- [ ] **Theme extensions**: Flatpak's `org.gtk.Gtk3theme.*` and Kvantum
  extensions have no equivalent, and Qt plugins from a nixpkgs other than
  the app's are skipped
  ([Theming: Limits](docs/desktop-integration.md#limits)).
  (P3, M)
- [ ] **Parental controls**: a malcontent app-filter check at launch
  (`common/flatpak-run.c:3051` in Flatpak), or a documented decision that
  it does not apply. (P3, M)
- [ ] **Coredump helper**: an equivalent of `flatpak-coredumpctl` that
  opens a dump with the app's closure and symbols. (P3, S)

## Lifecycle conveniences

- [ ] **`--delete-data` equivalent**: list or remove `~/.var/app/<appId>`
  for app IDs that are no longer in the configuration. (P3, S)
- [ ] **Size reporting**: scrape the sizes in `xa.data`, or report
  `nix path-info -S` per wrapped app, or both. (P3, S)
- [ ] **Software-centre visibility**: a PackageKit or AppStream listing, or
  a flatnix GUI or CLI. Do not fake a Flatpak deploy
  ([roadmap-v2.md, Interoperating with Flatpak tooling](docs/roadmap-v2.md#interoperating-with-flatpak-tooling)).
  (P3, L)
- [ ] **Document Nix equivalents**: `nix copy` and `nix bundle` instead of
  bundles, `auto-optimise-store` instead of OSTree deduplication, and no
  static deltas. (P3, S)
