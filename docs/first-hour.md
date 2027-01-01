# The first hour with flatnix

This page takes you from installing flatnix to undoing it, with the three
fixes you are most likely to need.

## 1. Install

Add the input and the module to your flake as in the
[Quick start](../README.md#quick-start) and turn it on:

```nix
security.flatnix.enable = true;
```

- For a new system, use
  [the template](faq.md#how-do-i-start-a-new-system-with-flatnix). Its
  `#home-manager` variant is for standalone Home Manager.
- To start with one or a few apps, [list them](configuration.md#sandbox-only-some-apps).
  Every other package then runs as it does without flatnix.
- There are separate steps for [Home Manager](configuration.md#home-manager)
  and for a configuration [without flakes](configuration.md#without-flakes).
- [`examples/`](../examples/README.md) has small configurations to copy from.

The first rebuild may compile the launcher for a few minutes. The
[binary cache](configuration.md#when-the-cache-hits) only has it for the
nixpkgs revisions CI builds.

[Will it work for me?](faq.md#will-it-work-for-me) lists what your desktop and
your apps need.

## 2. Read the report

Every build writes a report of what flatnix did with each package:

```sh
flatnix report
```

You can also build it before the switch, even with flatnix still off:

```sh
nix build .#nixosConfigurations.<host>.config.system.build.flatnixReport
cat result/report.txt
```

The top of the report says how many packages are sandboxed and names the apps
that are likely not to start. `=== Need a look ===` comes next. It lists
packages with `CHECK` lines. A `CHECK` means that something may stop the app
from working or is weaker than under Flatpak. Each one names the option that
changes it. A `NOTE` is only for your information.

You will probably see these two:

- `CHECK: not meaningfully sandboxed` marks an app that Flathub gives access to
  the whole host.
- `CHECK: unknown app sandboxed with the strict profile` marks an app that
  flatnix found no Flathub entry for.

[Reading the report](troubleshooting.md#reading-the-report) explains the rest.

Then run this in your desktop session:

```sh
flatnix doctor
```

It checks user namespaces, the portal, the Wayland security context and sound.
It prints a fix below each `WARN` and `FAIL`. It also lists the apps that
recently failed to start, with the path of each log and some advice.

## 3. Fix what breaks

If an app fails in its first seconds, the launcher prints the likely cause and
the setting to try. For an app you started from a menu, you get a desktop
notification. `flatnix doctor` and `journalctl -t flatnix-run` show the advice
again. The full log of that start is in
`$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log`
([more](troubleshooting.md#when-an-app-fails-at-start)).

If a file that you saved is gone after the app closed, see
[Saved files are gone](troubleshooting.md#saved-files-are-gone).

### The app lacks a permission

The app has no network, sound or tray icon, or it can't open a folder. Look it
up in the report. An app with the strict profile has no network, no bus names
and no host files. Set its Flathub ID if it has one. Otherwise grant what it
needs, one permission at a time:

```nix
security.flatnix.apps.<name>.appId = "org.example.App";
security.flatnix.apps.<name>.permissions = [ "--share=network" "--filesystem=xdg-download" ];
```

`<name>` is the package name without its version, such as `gimp`. The
permissions use the syntax of `flatpak run`.
[When an app misbehaves](troubleshooting.md#when-an-app-misbehaves) lists which
symptom needs which permission.

### The app needs X11

The app has no window or exits at start. In a Wayland session, apps that say
they support Wayland get no X11. flatnix makes an exception when it detects
that an app needs it. It can't detect that for Java and Tk apps, the Steam client and
Electron apps before version 38. Give such an app the X11 that Flathub grants
it:

```nix
security.flatnix.apps.<name>.x11 = "flatpak";
```

[Apps that need X11](apps.md#apps-that-need-x11) has the details.
[Steam](apps.md#steam) also needs `spawn = "all"`.

### The app starts with empty settings

This is expected. A sandboxed app keeps its data in `~/.var/app/<appId>`, as
under Flatpak. Your old settings are still in `~/.config` and
`~/.local/share`, but the app no longer sees them. Step 4 copies them over.

### If none of these helps

Set `security.flatnix.apps.<name>.enable = false` and rebuild. If the app works
then, the sandbox is the cause. Please open an issue with the
[bug report template](../.github/ISSUE_TEMPLATE/bug_report.md).

## 4. Move your data

Close the app first. `flatnix-migrate` copies the files you choose into the
app's directory. It shows the plan and asks before it copies:

```sh
flatnix-migrate --list                     # the flatnix apps, with their app IDs
flatnix-migrate example ~/.config/example  # shows the plan, asks before copying
```

It copies and never moves. It overwrites files the app already wrote only with
`--force`. It doesn't know which paths an app uses, so
[that part is up to you](configuration.md#moving-existing-app-data).

If you have a Flatpak of the same app, the two
[share their data](migrating.md#shared-data) and you don't need to copy.

## 5. Undo

`security.flatnix.apps.<name>.enable = false` turns flatnix off for one app.
`security.flatnix.enable = false` turns it off for all.

Nothing is deleted. What the apps wrote while sandboxed stays in
`~/.var/app/<appId>`. `flatnix-migrate` can't copy it back, so do that
[by hand](migrating.md#undoing-flatnix) if you want to keep it.
