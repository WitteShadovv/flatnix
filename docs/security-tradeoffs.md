# Security trade-offs

This page lists every point where flatnix accepts a risk, departs from
Flatpak in either direction, or leaves a choice to you. Each entry has
these fields:

- **What**: the behaviour, and the option that controls it.
- **Why**: the reason for the default, where there is one beyond the
  behaviour itself.
- **Risk**: what can go wrong, and for whom.
- **Default**: what you get without configuring anything.
- **Who is affected**: which setups and apps, and how to find them.
- **How to decide**: the question to ask.
- **Recommended**: the configuration to use.
- **Evidence**: the tests, code and design documents behind the entry,
  and what no test covers.

Each entry links to the guides and design documents with the details. If an
entry disagrees with the code or with the feature's own documentation, the
code wins. Please report the mismatch.

Counts of Flathub apps come from the database snapshot in the repository
(about 4,200 apps, generated at the date in
`db/flathub-permissions.meta.json`). They are rounded and change with every
refresh.

The threat model is in
[flatnix and Flatpak](flatpak-comparison.md#threat-model) and in
[architecture.md §1](architecture.md#1-goal-and-threat-model). The app and
everything its package ships are untrusted. The launcher, `bwrap`,
xdg-dbus-proxy, the portals, your Nix configuration and every other process
running as your user are trusted.

## Contents

Each numbered section is a page of its own.

- [At a glance](#at-a-glance)
- [1. Kernel surface](security-tradeoffs/01-kernel-surface.md#1-kernel-surface)
  - [1.1 `apps.<name>.allowUserNamespaces`](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)
  - [1.2 Landlock IPC scoping is best effort](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)
  - [1.3 Seccomp: the multiarch filter and i386](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)
  - [1.4 Host requirement: unprivileged user namespaces](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)
  - [1.5 io_uring: `hardening.ioUring`](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)
- [2. Display](security-tradeoffs/02-display.md#2-display)
  - [2.1 X11 policy: Wayland preferred, X11 only on positive evidence](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)
  - [2.2 X11 over TCP](security-tradeoffs/02-display.md#22-x11-over-tcp)
  - [2.3 Wayland security context falls back to the raw socket](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)
  - [2.4 X11 for FHS apps: `fhs.x11`](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11)
- [3. Portals and process creation](security-tradeoffs/03-portals-and-process-creation.md#3-portals-and-process-creation)
  - [3.1 DynamicLauncher is opt-in](security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in)
  - [3.2 Spawn: on by default, and what happens next to Flatpak](security-tradeoffs/03-portals-and-process-creation.md#32-spawn-on-by-default-and-what-happens-next-to-flatpak)
  - [3.3 Spawn access: `none` by default, `all` for relaunches (Steam)](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)
  - [3.4 Chromium and Electron: `chromiumSandbox`](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)
  - [3.5 The `flatpak` shim](security-tradeoffs/03-portals-and-process-creation.md#35-the-flatpak-shim)
- [4. Identity, permissions and data](security-tradeoffs/04-identity-permissions-and-data.md#4-identity-permissions-and-data)
  - [4.1 The Flathub database trust model](security-tradeoffs/04-identity-permissions-and-data.md#41-the-flathub-database-trust-model)
  - [4.2 Flathub's broad grants and `warnBroadGrants`](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants)
  - [4.3 Host-escape grants are not taken from Flathub](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)
  - [4.4 App IDs that only the package chose](security-tradeoffs/04-identity-permissions-and-data.md#44-app-ids-that-only-the-package-chose)
  - [4.5 Sharing `~/.var/app/<id>` with a real Flatpak of the same ID](security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id)
  - [4.6 Flatpak override files: restrictions only, fail closed](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed)
  - [4.7 `runtimeOverrides` (experimental)](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)
  - [4.8 Permission changes on update: shown, not prompted](security-tradeoffs/04-identity-permissions-and-data.md#48-permission-changes-on-update-shown-not-prompted)
  - [4.9 Grants of names that share a desktop shell's connection are narrowed](security-tradeoffs/04-identity-permissions-and-data.md#49-grants-of-names-that-share-a-desktop-shells-connection-are-narrowed)
  - [4.10 Apps that Flathub rebased: the package's ID wins](security-tradeoffs/04-identity-permissions-and-data.md#410-apps-that-flathub-rebased-the-packages-id-wins)
  - [4.11 A Flathub ID the package ships: what corroborates it](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)
  - [4.12 Ephemeral runs keep portal documents and grants](security-tradeoffs/04-identity-permissions-and-data.md#412-ephemeral-runs-keep-portal-documents-and-grants)
  - [4.13 Source provenance is the package maintainers' claim](security-tradeoffs/04-identity-permissions-and-data.md#413-source-provenance-is-the-package-maintainers-claim)
  - [4.14 Narrowed broad grants (`strictness = "narrowed"`)](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed)
  - [4.15 The permissions viewer prints Nix, it changes nothing](security-tradeoffs/04-identity-permissions-and-data.md#415-the-permissions-viewer-prints-nix-it-changes-nothing)
  - [4.16 Permission diffs in pull requests: a report, not a gate](security-tradeoffs/04-identity-permissions-and-data.md#416-permission-diffs-in-pull-requests-a-report-not-a-gate)
  - [4.17 dconf defaults, locks and `migrate-path`](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path)
  - [4.18 Secret Service access: every unlocked password, as under Flatpak](security-tradeoffs/04-identity-permissions-and-data.md#418-secret-service-access-every-unlocked-password-as-under-flatpak)
  - [4.19 One package per app ID](security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id)
  - [4.20 Configuration written outside the sandbox is not read](security-tradeoffs/04-identity-permissions-and-data.md#420-configuration-written-outside-the-sandbox-is-not-read)
  - [4.21 Home Manager `apps` entries replace NixOS ones](security-tradeoffs/04-identity-permissions-and-data.md#421-home-manager-apps-entries-replace-nixos-ones)
- [5. What stays unsandboxed](security-tradeoffs/05-what-stays-unsandboxed.md#5-what-stays-unsandboxed)
  - [5.1 Desktop components, detected by package-controlled signals](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals)
  - [5.2 System components](security-tradeoffs/05-what-stays-unsandboxed.md#52-system-components)
  - [5.3 Launcher entries and `userLaunchers`](security-tradeoffs/05-what-stays-unsandboxed.md#53-launcher-entries-and-userlaunchers)
  - [5.4 Built-in excludes and `defaultPolicy`](security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy)
  - [5.5 Imperative installs and raw store paths bypass flatnix](security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)
  - [5.6 Package attributes that skip wrapping](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)
  - [5.7 `flatnix run` sandboxes the program, not the evaluation](security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation)
  - [5.8 System units, boot hooks and browser hosts of a sandboxed package](security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)
- [6. Host exposure](security-tradeoffs/06-host-exposure.md#6-host-exposure)
  - [6.1 Host theming](security-tradeoffs/06-host-exposure.md#61-host-theming)
  - [6.2 `filesystems=host` and `host-root`](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root)
  - [6.3 Grants you add: writable home and runtime-directory grants](security-tradeoffs/06-host-exposure.md#63-grants-you-add-writable-home-and-runtime-directory-grants)
  - [6.4 The document portal asks the installed Flatpak](security-tradeoffs/06-host-exposure.md#64-the-document-portal-asks-the-installed-flatpak)
  - [6.5 Network control: a private namespace through pasta](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)
  - [6.6 Apps with the network reach services on the host's loopback](security-tradeoffs/06-host-exposure.md#66-apps-with-the-network-reach-services-on-the-hosts-loopback)
  - [6.7 Audio is not isolated: the PulseAudio socket](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)
  - [6.8 What a sandboxed app exports to the host: an allowlist](security-tradeoffs/06-host-exposure.md#68-what-a-sandboxed-app-exports-to-the-host-an-allowlist)
  - [6.9 Sound, print and agent sockets: only checked sockets are bound](security-tradeoffs/06-host-exposure.md#69-sound-print-and-agent-sockets-only-checked-sockets-are-bound)
  - [6.10 Host fonts: system fonts and your Nix profiles' fonts](security-tradeoffs/06-host-exposure.md#610-host-fonts-system-fonts-and-your-nix-profiles-fonts)
  - [6.11 Links on granted paths](security-tradeoffs/06-host-exposure.md#611-links-on-granted-paths)
  - [6.12 Flatpak's directory is hidden below broader grants](security-tradeoffs/06-host-exposure.md#612-flatpaks-directory-is-hidden-below-broader-grants)
- [7. FHS mode and Steam](security-tradeoffs/07-fhs-mode-and-steam.md#7-fhs-mode-and-steam)
  - [7.1 FHS packages: their own sandbox options are not applied](security-tradeoffs/07-fhs-mode-and-steam.md#71-fhs-packages-their-own-sandbox-options-are-not-applied)
  - [7.2 Steam](security-tradeoffs/07-fhs-mode-and-steam.md#72-steam)
  - [7.3 Apps already sandboxed by another bubblewrap wrapper](security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper)
  - [7.4 FHS packages: engine and desktop-component detection read the program the runScript runs](security-tradeoffs/07-fhs-mode-and-steam.md#74-fhs-packages-engine-and-desktop-component-detection-read-the-program-the-runscript-runs)
- [8. CLI sandboxes](security-tradeoffs/08-cli-sandboxes.md#8-cli-sandboxes)
  - [8.1 The project is writable: `protectHostExecuted`](security-tradeoffs/08-cli-sandboxes.md#81-the-project-is-writable-protecthostexecuted)
  - [8.2 `allowNixDaemon`](security-tradeoffs/08-cli-sandboxes.md#82-allownixdaemon)
  - [8.3 Other cli grants](security-tradeoffs/08-cli-sandboxes.md#83-other-cli-grants)
  - [8.4 An unsandboxed copy earlier on `PATH`](security-tradeoffs/08-cli-sandboxes.md#84-an-unsandboxed-copy-earlier-on-path)
- [9. Smaller trade-offs](security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs)

## At a glance

Options are under `security.flatnix`.

| Trade-off | Default | Change it with | Entry |
|---|---|---|---|
| user namespaces and `chroot` for an app | off | `apps.<name>.allowUserNamespaces` | [1.1](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces) |
| Landlock IPC scoping | `auto` (used when the kernel has it) | `landlock`, `apps.<name>.landlock`, `cli.<name>.landlock` | [1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort) |
| unprivileged user namespaces on the host | required, and flatnix changes no host setting | a host sysctl or an AppArmor profile (Ubuntu) | [1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces) |
| io_uring in the sandbox | `allow` (as Flatpak) | `hardening.ioUring`, `apps.<name>.ioUring`, `cli.<name>.ioUring` | [1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring) |
| X11 next to Wayland | `wayland-preferred` | `x11`, `apps.<name>.x11` | [2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence) |
| X11 for FHS apps that declare it | `policy` (the X11 policy decides) | `fhs.x11` | [2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11) |
| Wayland security context | `auto` (raw socket without it) | `wayland.securityContext` | [2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket) |
| DynamicLauncher portal | off per app | `apps.<name>.dynamicLauncher` | [3.1](security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in) |
| Spawn for flatnix apps | on (flatnix's own portal), off next to `services.flatpak.enable` | `spawn.enable`, `spawn.interceptFlatpakPortal` | [3.2](security-tradeoffs/03-portals-and-process-creation.md#32-spawn-on-by-default-and-what-happens-next-to-flatpak) |
| Spawn access per app | `none` (zypak apps: `sandbox`) | `spawn.defaultAccess`, `apps.<name>.spawn` | [3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam) |
| Chromium's own sandbox | `zypak` with Spawn. Without Spawn, browsers are not wrapped and Electron is `disabled`. | `chromiumSandbox.{browsers,electron}`, `apps.<name>.chromiumSandbox` | [3.4](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox) |
| the `flatpak` shim | on, off next to `services.flatpak.enable` | `flatpakShim.enable` | [3.5](security-tradeoffs/03-portals-and-process-creation.md#35-the-flatpak-shim) |
| broad Flathub grants | applied as in Flatpak when the app ID is confirmed (4.11), else withheld | `apps.<name>.permissions`, `warnBroadGrants`, `broadGrantsCheck`, `apps.<name>.acknowledgedBroadGrants` | [4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants) |
| broad Flathub grants narrowed by rule | off (`strictness = "flathub"`) | `strictness`, `apps.<name>.strictness` | [4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed) |
| host-escape grants from Flathub | dropped | `apps.<name>.permissions` | [4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub) |
| grants of names on a desktop shell's connection | narrowed to the service's objects | grant the shell's own name | [4.9](security-tradeoffs/04-identity-permissions-and-data.md#49-grants-of-names-that-share-a-desktop-shells-connection-are-narrowed) |
| runtime override files | off | `runtimeOverrides` | [4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental) |
| permission changes on update | shown on activation, no baseline | `permissionChanges.{onActivation,baseline,baselineCheck}` | [4.8](security-tradeoffs/04-identity-permissions-and-data.md#48-permission-changes-on-update-shown-not-prompted) |
| database age warning | older than 90 days | `databaseMaxAgeDays` | [4.8](security-tradeoffs/04-identity-permissions-and-data.md#48-permission-changes-on-update-shown-not-prompted) |
| app ID of an app that Flathub rebased | the ID the package ships | `apps.<name>.appId` | [4.10](security-tradeoffs/04-identity-permissions-and-data.md#410-apps-that-flathub-rebased-the-packages-id-wins) |
| a Flathub ID the package ships | adopted with two signals (ID, program name, `pname`, `meta.homepage`). Its broad grants (`home`, `host`, `--device=all`, ...) need three. | `apps.<name>.appId` | [4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it) |
| ephemeral data directory | off | `flatnix-run --ephemeral`, `apps.<name>.ephemeral` | [4.12](security-tradeoffs/04-identity-permissions-and-data.md#412-ephemeral-runs-keep-portal-documents-and-grants) |
| source provenance in the report | shown (`source`, `binary`, `unknown`), with a `NOTE` for binary apps with broad grants. No build check. | none (report information) | [4.13](security-tradeoffs/04-identity-permissions-and-data.md#413-source-provenance-is-the-package-maintainers-claim) |
| permission diffs in a configuration repository's pull requests | off (a GitHub Action you add) | `permissions-diff` action inputs `fail-on-widen`, `baseline`, `upload-report` | [4.16](security-tradeoffs/04-identity-permissions-and-data.md#416-permission-diffs-in-pull-requests-a-report-not-a-gate) |
| dconf defaults, locks and `migrate-path` | off | `dconf.enable` | [4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path) |
| Secret Service and KWallet grants (read every unlocked password) | kept as in Flatpak, with a `NOTE` in the report (about 230 Flathub entries) | `apps.<name>.permissions` with `--no-talk-name=org.freedesktop.secrets` | [4.18](security-tradeoffs/04-identity-permissions-and-data.md#418-secret-service-access-every-unlocked-password-as-under-flatpak) |
| two packages with one app ID in one list | an error in 0.4. The 0.3.x branch warns after 0.3.1. | `apps.<name>.appId` for one of them | [4.19](security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id) |
| configuration files Home Manager or NixOS writes for a sandboxed app (`programs.*`, `xdg.configFile`, `environment.etc` policies) | not shown to the app. An evaluation warning lists them. | `apps.<name>.permissions` (`xdg-config/<path>:ro`), `apps.<name>.extraBinds`, `warnIgnoredConfig` | [4.20](security-tradeoffs/04-identity-permissions-and-data.md#420-configuration-written-outside-the-sandbox-is-not-read) |
| a Home Manager `apps.<key>` next to a NixOS one | replaces it as a whole. Evaluation names the lost NixOS settings. | repeat them in the Home Manager entry | [4.21](security-tradeoffs/04-identity-permissions-and-data.md#421-home-manager-apps-entries-replace-nixos-ones) |
| resource limits of an app's scope | none | `apps.<name>.limits` | [9](security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs) |
| `flatnix cves` (vulnix runs unsandboxed, and no app can reach its cache) | off | `cves.enable` | [9](security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs) |
| notifications for refused D-Bus names | off | `notifyBlocked`, `apps.<name>.notifyBlocked` | [9](security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs) |
| desktop components | sandboxed and reported | `desktopComponents`, `exclude` (exempt one) | [5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals) |
| unknown apps | strict profile | `defaultPolicy` | [5.4](security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy) |
| only the apps you list | off: every GUI app in the package lists is sandboxed | `onlyListedApps` | [5.9](security-tradeoffs/05-what-stays-unsandboxed.md#59-only-listed-apps-onlylistedapps) |
| built-in excludes | applied | `useBuiltinExcludes`, `extraPackagesToWrap` | [5.4](security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy) |
| packages that opt out (`passthru.flatnixSkip`) | honoured, with a warning | `exclude` (acknowledge), `extraPackagesToWrap` (sandbox) | [5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping) |
| packages with the shape of a flatnix wrapper that this configuration did not make | passed through, with a `CHECK` | `exclude` (acknowledge), `extraPackagesToWrap` (wrap) | [5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping) |
| `flatnix run` for flake packages | off. When on, a strict profile and `org.flatnix.run.<pname>`. | `imperativeRun.enable`, `flatnix run --app-id` | [5.7](security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation) |
| system units and udev rules of a sandboxed package | they run outside the sandbox, with a `CHECK`. Generators and boot hooks are left out. | none | [5.8](security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package) |
| native messaging hosts of a sandboxed package that start another program | left out, with a `NOTE` | install the host's package on its own | [5.8](security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package) |
| host theming | on | `hostTheming`, `apps.<name>.hostTheming` | [6.1](security-tradeoffs/06-host-exposure.md#61-host-theming) |
| network control (private namespace through pasta) | off: the host's network namespace | `apps.<name>.network` | [6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta) |
| loopback services of the host, for apps with the network (CUPS on `localhost:631`, local databases, development servers) | reachable, as under Flatpak | `apps.<name>.network = "no-loopback"`, `--unshare=network` | [6.6](security-tradeoffs/06-host-exposure.md#66-apps-with-the-network-reach-services-on-the-hosts-loopback) |
| sound and the microphone (PulseAudio socket) for apps whose profile grants it | granted as in Flatpak: playback, recording from every source, other apps' streams and the sound cards (`/dev/snd`, also with `devices=all`). The strict profile has none. | `apps.<name>.audio = "playback-only"` (play only, NixOS with PipeWire), or `apps.<name>.permissions = [ "--nosocket=pulseaudio" ]` and no `devices=all` | [6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket) |
| what a sandboxed app exports in `etc/` and `share/` | an allowlist: launch points flatnix rewrites, icons, metainfo and man pages. The rest stays in the sandbox. | `apps.<name>.enable = false` or `exclude` (exports the whole package, unsandboxed) | [6.8](security-tradeoffs/06-host-exposure.md#68-what-a-sandboxed-app-exports-to-the-host-an-allowlist) |
| sound, print, ssh-agent, pcscd and gpg-agent sockets | A symlink in their place is refused. A socket named by a client configuration in the home directory (`~/.config/pulse`, `~/.pulse`, `~/.cups`) must be yours or root's, in `$XDG_RUNTIME_DIR/pulse`, `/run/pulse` or `/run/cups`. Otherwise the app gets the default socket or none, with a warning. Writable Flathub grants of `xdg-run/keyring`, `xdg-run/gnupg` and `xdg-run/pulse` are kept read-only. | name the socket itself in `PULSE_SERVER` or `CUPS_SERVER`, or in root's `/etc` client configuration | [6.9](security-tradeoffs/06-host-exposure.md#69-sound-print-and-agent-sockets-only-checked-sockets-are-bound) |
| fonts apps can read | the host's system fonts and font cache and your font directories (as Flatpak), and the fonts in your Nix profiles. The names of those font packages appear in the sandbox. | no option. Do not install a font that must stay hidden. | [6.10](security-tradeoffs/06-host-exposure.md#610-host-fonts-system-fonts-and-your-nix-profiles-fonts) |
| symbolic links on granted paths | not followed if the app could have made them or if they lead into another sandbox's data | no option. Grant the target itself | [6.11](security-tradeoffs/06-host-exposure.md#611-links-on-granted-paths) |
| Flatpak's directory `~/.local/share/flatpak`, with the portal permissions of all apps | hidden from apps that can access a directory above it | grant or bind the directory itself | [6.12](security-tradeoffs/06-host-exposure.md#612-flatpaks-directory-is-hidden-below-broader-grants) |
| FHS mode | on | `exclude` per package (`fhs.enable = false` unsandboxes every FHS package) | [7.1](security-tradeoffs/07-fhs-mode-and-steam.md#71-fhs-packages-their-own-sandbox-options-are-not-applied) |
| apps that start their own bubblewrap (nixpak and similar) | wrapped, report `CHECK` (the app fails to start) | install the plain package, or `apps.<name>.enable = false` (other sandbox only) | [7.3](security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper) |
| CLI sandbox: protected project paths | git's configuration and hooks, direnv's files, the hooks, MCP servers and plugins in the project files of coding agents | `cli.<name>.protectHostExecuted`, `projectReadOnly` | [8.1](security-tradeoffs/08-cli-sandboxes.md#81-the-project-is-writable-protecthostexecuted) |
| CLI sandbox: Nix daemon | off, an untrusted client when on | `cli.<name>.allowNixDaemon`, `cli.<name>.nixDaemonTrust` | [8.2](security-tradeoffs/08-cli-sandboxes.md#82-allownixdaemon) |
| Empty mount points of removed binds in a tool's or app's own directory | removed at the next launch | none | [8.3](security-tradeoffs/08-cli-sandboxes.md#83-other-cli-grants) |
| CLI sandbox: an administrator's rules in `/etc/<tool>` | not visible | `cli.<name>.binds` | [8.3](security-tradeoffs/08-cli-sandboxes.md#83-other-cli-grants) |
