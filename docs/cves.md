# Known vulnerabilities per app (`flatnix cves`)

A sandbox limits what a vulnerable app can reach, but it does not tell you
which of your apps carry known vulnerabilities. `flatnix cves` lists, for
each installed flatnix app, the known vulnerabilities (CVEs) in the app's
package closure, next to the app's broad grants, so that a vulnerable app
with access to your home directory stands out.

It is a diagnostic command. It is off by default, runs only when you start
it, never during a build, and changes no sandbox.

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

The option exists in the NixOS and the Home Manager module. Inside NixOS,
the `flatnix` command is the NixOS module's, so set it there; Home Manager
users inherit the value. Standalone Home Manager installs its own `flatnix`
command, which follows its own `cves.enable`. `cves.package` picks the
vulnix package (default `pkgs.vulnix`).

The option only puts vulnix into the `flatnix` command's configuration and
adds one line to the report. Without it, `flatnix cves` exits with status
125 and says how to turn it on.

## Running it

```sh
flatnix cves                              # every flatnix app installed for you
flatnix cves org.gimp.GIMP                # one or more apps
flatnix cves --json                       # machine-readable output
flatnix cves --mirror https://mirror.example/nvd/   # the feed from a mirror
```

The output has one block per app: the app ID and its package, its broad
grants, and the vulnerable packages of its closure with their CVEs and CVSS
v3 scores. Apps with findings come first, highest score first, then apps
whose scan failed, then the others. An app that has both findings and a
broad grant gets a `NOTE`:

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

(The CVE IDs above are made up.) The broad grants shown are the whole-home,
host and whole-XDG-directory filesystem grants (the same list the report
calls broad, [4.2](security-tradeoffs/04-identity-permissions-and-data.md)),
the network, and all devices.

Each app is scanned by its own vulnix run over its own package outputs, the
ones flatnix wrapped, not the wrapper, and their runtime closure. Apps of
the same package share one run. `--json` prints
`{ schemaVersion, apps: [{ appId, package, outputs, broadGrants, findings,
error }], limits }`.

Exit status: 0 when nothing is known, 2 when an app has a known CVE (as
vulnix), 1 when a scan failed and nothing was found, or when no app is
installed, 125 on a bad command line or when the command is off.

## What it can and cannot tell

vulnix matches package names and versions against the
[NVD](https://nvd.nist.gov/) feed. That has known limits, and the command
prints them below its output:

- **False positives.** nixpkgs often fixes a vulnerability with a patch and
  keeps the version. vulnix leaves a CVE out only when the derivation has a
  patch whose name contains the CVE ID; other fixes still show as findings.
  NVD's product names do not always match nixpkgs' package names, which can
  match the wrong product.
- **Misses.** Code an app bundles is invisible: vendored libraries, static
  copies, and the whole of a binary app that repackages an upstream build.
  Products whose NVD name differs from the nixpkgs name are not matched.
- **No findings does not mean safe.** It means no match in the feed you
  downloaded, for the packages vulnix could see.
- **Derivations must be in the local store.** vulnix needs the `.drv` file
  of each app's outputs. A system built on this machine has them (Nix keeps
  derivations of live outputs by default); a system deployed from another
  machine does not, and the scan of such an app fails with vulnix's message.
  Run the command where the system is built, or keep the derivations.
- **Nix features.** vulnix's `--closure` mode runs `nix path-info` and
  `nix derivation show`; `flatnix cves` turns on the `nix-command`
  experimental feature for those runs through `NIX_CONFIG`, after your own.

## Where the feed comes from, and privacy

vulnix downloads the NVD feed as whole yearly archives (the last six years
on the first run, then only the changes) from NVD or from the mirror given
with `--mirror`, and matches locally. The list of your installed software is
never sent anywhere; the server only sees that you downloaded the public
feed. The first run is a large download, roughly 100 MB or more; later runs
within a week fetch only the "modified" archive, and runs within two hours
of the last update fetch nothing.

## The cache, and why an app must not reach it

vulnix keeps the parsed feed in a database of Python pickles. Loading a
planted pickle runs its code, so a sandboxed app that could write the cache
would run code outside its sandbox the next time you run `flatnix cves`.
The command therefore uses a cache that no installed app can write:

1. Its own cache, `$XDG_CACHE_HOME/flatnix/vulnix` (usually
   `~/.cache/flatnix/vulnix`, mode 0700), when no flatnix app can write it,
   checked as `flatnix info --file-access` checks a path, with your runtime
   overrides applied.
2. Otherwise a new directory in `$XDG_RUNTIME_DIR` for this run only,
   removed afterwards. The feed is downloaded again, and a warning names the
   apps that can write the cache.
3. Otherwise it refuses and scans nothing.

The check covers the installed apps, with their Flathub grants, your
`apps.<name>` settings and runtime overrides. It does not cover
[command-line sandboxes](cli-sandbox.md): what one can write depends on the
directory it starts in, so do not start one with your home directory or
`~/.cache` as its project. Programs outside any sandbox can write the cache
anyway, as they can write everything else you own.

An app with a writable `home` grant can write `~/.cache`, so with such an
app installed every run downloads the feed again. Such an app can already
change your shell start-up files
([4.2](security-tradeoffs/04-identity-permissions-and-data.md)); the command
still keeps its own cache out of reach. The entry in
[smaller trade-offs](security-tradeoffs/09-smaller-trade-offs.md) has the
details.

## Why the report does not list the findings

The report (`flatnix report`) is built with the system, without network
access, and is reproducible; the feed changes daily. With `cves.enable` the
report says only that the command exists, in a `CVEs:` line at the top
([interfaces.md 5.4](interfaces.md#54-reports)). Run `flatnix cves` for the
findings.
