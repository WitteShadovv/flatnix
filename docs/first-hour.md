# The first hour with flatnix

One page from installing flatnix to undoing it, with the three things that
most often need a fix. Each step links to the full explanation.

## 1. Install

On NixOS with flakes, add the input and the module and turn it on, as in
the [Quick start](../README.md#quick-start):

```nix
security.flatnix.enable = true;
```

For a new system, `nix flake init -t github:WitteShadovv/flatnix` writes a
flake with flatnix, the portals and one sample app, which you can try as a
VM first ([FAQ](faq.md#how-do-i-start-a-new-system-with-flatnix));
`#home-manager` writes one for standalone Home Manager. For Home Manager
see [Home Manager](configuration.md#home-manager), for a configuration
without flakes [Without flakes](configuration.md#without-flakes).
[`examples/`](../examples/README.md) has small commented configurations to
copy from: a few apps, narrowing one app, Home Manager, a flake and a CLI
sandbox.

The first rebuild may compile the launcher (Rust) for a few minutes: the
[binary cache](configuration.md#binary-cache) has it only for the nixpkgs
revisions CI builds ([When the cache hits](configuration.md#when-the-cache-hits)).

Before you switch, see what has been tested on your desktop and with your
apps: [Will it work for me?](faq.md#will-it-work-for-me).

## 2. Read the report

Every build writes a report of what flatnix did with each package. After
the switch:

```sh
flatnix report
```

Before the switch, or to see what flatnix would do while it is still off:

```sh
nix build .#nixosConfigurations.<host>.config.system.build.flatnixReport
cat result/report.txt
```

The report opens with four lines: how many packages are sandboxed and
how many need a look, `Likely not to start:` with the apps whose report
says they may not start or show no window (or `none`), whether Spawn is
on, and how old the Flathub database is. Some settings add a line of
their own there, such as a kernel too old for Landlock. Below, `=== Need a look ===` lists the packages with `CHECK` lines:
something that may stop the app working, or is weaker than under Flatpak,
each with the option that changes it. A `NOTE` is only worth knowing: the
same as under Flatpak, or only possible. Packages with only `NOTE` lines
are listed under `=== Sandboxed ===`.

On a fresh NixOS system with no apps of your own, the report shows no
`CHECK` and `Likely not to start: none`: the system's own GUI entry, the
NixOS manual, gets only a `NOTE`, because it just hands the manual to your
browser. Your apps' lines come on top. An app that keeps Flathub's `host`
grant gets `CHECK: not meaningfully sandboxed`, and one that flatnix finds
no Flathub entry for gets `CHECK: unknown app sandboxed with the strict
profile`
([What the report looks like](troubleshooting.md#what-the-report-looks-like),
[Reading the report](troubleshooting.md#reading-the-report)).

Then run, in your desktop session:

```sh
flatnix doctor
```

It checks what the host must provide (user namespaces, the portal and its
backend, the Wayland security context, sound sockets) and prints the fix
below each `WARN` and `FAIL`
([Run flatnix doctor first](troubleshooting.md#run-flatnix-doctor-first)).
It also lists the apps that recently failed at start, each with the
path of its launcher log and the one-line advice the launcher gave.

## 3. Fix what breaks

When an app fails within its first seconds, the launcher prints the likely
cause and the setting to try, and keeps its own log of that start in
`$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log`
([When an app fails at start](troubleshooting.md#when-an-app-fails-at-start)).
For an app started from a menu, where nobody reads its output, a desktop
notification says "<appId> did not start in the sandbox" and points to
`flatnix doctor`, which shows the advice. The advice line also goes to
the journal: `journalctl -t flatnix-run`.

These three cover most first-hour problems.

### The app lacks a permission

No network, no access to a folder, no tray icon or sound. Find the app's
package in the report. If it says `CHECK: unknown app sandboxed with the
strict profile`, flatnix did not find its Flathub entry, so the app has no
network, no bus names and no host files. Set its Flathub ID if it has one,
or grant what it needs, one permission at a time, and rebuild:

```nix
security.flatnix.apps.<name>.appId = "org.example.App";
security.flatnix.apps.<name>.permissions = [ "--share=network" "--filesystem=xdg-download" ];
```

`<name>` is the package name without its version, such as `gimp`; the
report's lines name the option with the app's own key. The permissions use
`flatpak run`'s syntax. The table in
[When an app misbehaves](troubleshooting.md#when-an-app-misbehaves) maps
symptoms to grants.

### The app needs X11

On a Wayland session the default X11 policy withholds X11 from apps that
also declare Wayland, unless the build shows they are X11-only. Java and
Tk apps, the Steam client, Zoom and Electron apps older than Electron 38
then have no window, or exit at start; the launcher's advice says so when
the sandbox had no X11 display. Give the app the X11 that Flathub grants
it:

```nix
security.flatnix.apps.<name>.x11 = "flatpak";
```

([Apps that need X11](apps.md#apps-that-need-x11);
[Steam](apps.md#steam) needs `spawn = "all"` as well.)

### The app starts with empty settings

Not a breakage, but the most common surprise. A sandboxed app keeps its
settings and data in `~/.var/app/<appId>`, as under Flatpak, not in
`~/.config` or `~/.local/share`. What it saved before is still there, but
the app no longer sees it. The first time an app starts sandboxed, the
launcher shows a one-time notice that points to `flatnix-migrate`. Step 4
copies the old settings over.

### If none of these helps

Set `security.flatnix.apps.<name>.enable = false` and rebuild. If the app
then works, the sandbox is the cause: open an issue with the
[bug report template](../.github/ISSUE_TEMPLATE/bug_report.md), which asks
for `flatnix doctor` and the launcher log of the failed start.

## 4. Move your data

`flatnix-migrate` copies the files you choose from the usual places into
the app's directory. It shows the plan and asks first, copies and never
moves, and keeps files the app already wrote unless you pass `--force`:

```sh
flatnix-migrate --list                     # the flatnix apps, with their app IDs
flatnix-migrate example ~/.config/example  # shows the plan, asks before copying
```

Close the app first. Which paths an app uses is up to you: flatnix knows
nothing about particular apps
([Moving existing app data](configuration.md#moving-existing-app-data)).
If a Flatpak of the same app is installed, the flatnix app already shares
its data and needs no copy
([Shared data](migrating.md#shared-data)).

## 5. Undo

`security.flatnix.apps.<name>.enable = false` turns flatnix off for one
app, `security.flatnix.enable = false` for all. Nothing is deleted: the
data the apps wrote while sandboxed stays in `~/.var/app/<appId>`, and
`flatnix-migrate` has no reverse mode, so copy back what you want to keep
by hand ([Undoing flatnix](migrating.md#undoing-flatnix)).
