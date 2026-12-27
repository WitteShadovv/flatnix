# Known vulnerabilities per app (`flatnix cves`)

`flatnix cves` lists the known vulnerabilities (CVEs) in the package closure of
each installed flatnix app. It shows them next to the app's broad grants, so
you can spot a vulnerable app that has access to your home directory.

The command is off by default. It runs only when you start it, never during a
build, and changes no sandbox.

- [Turning it on](#turning-it-on)
- [Running it](#running-it)
- [What it can and cannot tell](#what-it-can-and-cannot-tell)
- [Where the feed comes from, and privacy](#where-the-feed-comes-from-and-privacy)
- [The cache, and why an app must not reach it](#the-cache-and-why-an-app-must-not-reach-it)
- [Why the report does not list the findings](#why-the-report-does-not-list-the-findings)

## Turning it on

```nix
security.flatnix.cves.enable = true;
```

The option exists in the NixOS and the Home Manager module. Inside NixOS, the
`flatnix` command is the NixOS module's, so set it there. Home Manager users
inherit the value. Standalone Home Manager installs its own `flatnix` command,
which follows its own `cves.enable`. `cves.package` picks the vulnix package
(default `pkgs.vulnix`).

The option only puts vulnix into the `flatnix` command's configuration and adds
one line to the report. Without it, `flatnix cves` exits with status 125 and
says how to turn it on.

## Running it

```sh
flatnix cves                              # every flatnix app installed for you
flatnix cves org.gimp.GIMP                # one or more apps
flatnix cves --json                       # machine-readable output
flatnix cves --mirror https://mirror.example/nvd/   # the feed from a mirror
```

An app of [deferred-apps](https://github.com/WitteShadovv/deferred-apps) in recipe
mode is scanned once it has started.

The output has one block per app. It shows the app ID and its package, its
broad grants and the vulnerable packages of its closure with their CVEs and
CVSS v3 scores. Apps with findings come first, highest score first. Apps whose
scan failed follow, then the others. An app with both findings and a broad
grant gets a `NOTE`:

```text
org.example.Viewer  viewer-1.4
    grants: filesystem=home share=network
    2 known CVEs in 1 package:
      libexample-2.1  CVE-2099-0001 (9.8) CVE-2099-0002 (5.5)
    NOTE: known CVEs and broad grants
org.example.Editor  editor-3.0
    grants: no broad grants
    no known CVEs

2 apps scanned: 1 with known CVEs (1 of them with broad grants), 0 failed
```

The CVE IDs above are made up. The broad grants are the network, all devices,
and the filesystem grants of the whole home, the host or a whole XDG directory.
The report calls the same filesystem grants broad
([4.2](security-tradeoffs/04-identity-permissions-and-data.md)).

Each app gets its own vulnix run over the package outputs that flatnix wrapped
(not the wrapper) and their runtime closure. Apps of the same package share one
run. `--json` prints
`{ schemaVersion, apps: [{ appId, package, outputs, broadGrants, findings,
error }], limits }`.

| Exit status | Meaning |
|---|---|
| 0 | no known CVE |
| 1 | a scan failed and nothing was found, or no app is installed |
| 2 | an app has a known CVE (as vulnix) |
| 125 | bad command line, or the command is off |

## What it can and cannot tell

vulnix matches package names and versions against the
[NVD](https://nvd.nist.gov/) feed. That has limits, and the command prints them
below its output:

- **False positives.** nixpkgs often fixes a vulnerability with a patch and
  keeps the version. vulnix leaves a CVE out only when the derivation has a
  patch whose name contains the CVE ID. Other fixes still show as findings.
  NVD's product names do not always match nixpkgs' package names, so a CVE can
  match the wrong product.
- **Misses.** vulnix can't see code an app bundles: vendored libraries, static
  copies, and the whole of a binary app that repackages an upstream build.
  Products whose NVD name differs from the nixpkgs name are not matched.
- **No findings does not mean safe.** It means the feed you downloaded has no
  match for the packages vulnix could see.
- **Derivations must be in the local store.** vulnix needs the `.drv` file of
  each app's outputs. A system built on this machine has them, because Nix
  keeps derivations of live outputs by default. A system deployed from another
  machine does not, and the scan of such an app fails with vulnix's message.
  Run the command where the system is built, or keep the derivations.
- **Nix features.** vulnix's `--closure` mode runs `nix path-info` and
  `nix derivation show`. `flatnix cves` turns on the `nix-command` feature for
  those runs through `NIX_CONFIG`, after your own settings.

## Where the feed comes from, and privacy

vulnix downloads the NVD feed as whole yearly archives, from NVD or from the
mirror given with `--mirror`, and matches locally. The list of your installed
software is never sent anywhere. The server only sees that you downloaded the
public feed.

The first run of a login session downloads the last six years, roughly 100 MB
or more. Later runs in the same session within a week fetch only the
"modified" archive. Runs within two hours of the last update fetch nothing.

## The cache, and why an app must not reach it

vulnix keeps the parsed feed in a database of Python pickles. Loading a planted
pickle runs its code. A sandboxed app that could write the cache at any time
would run code outside its sandbox the next time you run `flatnix cves`.

The command therefore keeps the cache in `$XDG_RUNTIME_DIR/.flatnix/vulnix`,
where no sandbox can reach it. No app can get a grant of
`$XDG_RUNTIME_DIR/.flatnix`, and flatnix hides it below a host-wide grant. It
does the same for its own sockets and the cache of host store paths
([architecture.md 6.3](architecture.md#63-bwrap-argv-canonical-order)). This
holds for every app, whatever its ID or grants.

The command opens the directory by its real path. It refuses to scan when the
directory, or `.flatnix` above it, is a symbolic link, belongs to someone else
or can be written by others. Without `$XDG_RUNTIME_DIR` it scans nothing. It
never uses vulnix's default cache, `~/.cache/vulnix`.

The runtime directory is a memory-backed file system (tmpfs) on most systems
and is emptied when your last login session ends. This has two costs:

- **Memory.** The cache takes about 500 MB after a first run. systemd limits the
  runtime directory to 10 % of RAM by default (`RuntimeDirectorySize=` in
  `logind.conf`). With less than about 6 GB of RAM a first run can fill it, and
  vulnix then fails with its error. Raise the limit, or run the command on a
  machine with more memory. The first run also needs a few GB of memory while
  vulnix parses the feed, wherever the cache is. To get the memory back, run
  `rm -r "$XDG_RUNTIME_DIR/.flatnix/vulnix"` once you have read the list.
- **Downloads.** The first run of each login session downloads the feed again.

Programs outside any sandbox can write the cache, as they can write everything
else you own. The entry in
[smaller trade-offs](security-tradeoffs/09-smaller-trade-offs.md) has the
details.

### Mirrors

`--mirror` takes an `https://` or `http://` URL. The feed is JSON that vulnix
parses itself, so a feed altered on the way can't run code. It can leave out
vulnerabilities and so hide findings. The command warns when a mirror is plain
`http://` and not on the loopback. Use `https://` for any other mirror.

## Why the report does not list the findings

The report (`flatnix report`) is built with the system, has no network access
and is reproducible. The feed changes daily. With `cves.enable` the report only
says that the command exists, in a `CVEs:` line at the top
([interfaces.md 5.4](interfaces.md#54-reports)).
