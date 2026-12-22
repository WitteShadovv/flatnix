# Performance

What flatnix costs on a desktop-sized NixOS configuration: evaluation time,
the builds it adds, the closure size, the launch latency of a wrapped app and
the memory of the processes that run next to it. `scripts/bench`
(`just bench`) measures all of it and prints the tables below; rerun it to
check a change or your own hardware. It starts no app on the host: the
launch and memory numbers come from the `vm-bench` NixOS VM test.

## Results

Rounded, from one run of `just bench`. Times depend on the hardware and
its load; run it to measure your own.

| flatnix on, compared with off | |
|---|---|
| evaluation | about 2 % more thunks and function calls; roughly 10 % more CPU time and memory allocated |
| builds on each machine | a few dozen small derivations (profiles, wrappers, the report), built in seconds |
| system closure | about 15 MiB more, well under 1 % |
| closures of `flatnix-run` and `zypak` | about 55 MiB and 85 MiB |

In a small VM (2 vCPUs, 2 GiB), for three apps from different toolkits:

| launch | |
|---|---|
| warm start | about 50 to 75 ms more than running the program directly |
| cold start (empty caches) | about 0.3 s more |
| first window | not measurably later |
| memory next to the app | about 4 MiB (PSS) for the launcher, the D-Bus proxy and bwrap together |

How to read them:

* **Evaluation.** Thunks and function calls are exact counts, independent
  of the host; times depend on the machine and its load, so the counts are
  the better guide.
* **Builds.** The wrapper profiles, the wrappers and the report are
  built on each machine (`preferLocalBuild`, not substituted). The launcher,
  the seccomp filters, the database and zypak are ordinary packages: they
  come from the binary cache only when your nixpkgs revision is one CI
  built them with, and are built on your machine otherwise. Of them only
  the launcher (Rust), zypak (C++) and the seccomp filter generator (C)
  are compiled, the launcher taking the longest
  ([When the cache hits](configuration.md#when-the-cache-hits)). The cold
  build below counts only the per-machine derivations, not these.
* **Closure.** The difference holds flatnix's own packages and a wrapper
  per wrapped package. The wrapped apps themselves are unchanged and not
  rebuilt.
* **Launch.** A start is timed from the fork of the launch to the first
  instruction of a program inside the sandbox, against the same program
  run directly. A cold start begins with the launcher's cache
  (`$XDG_RUNTIME_DIR/.flatnix/cache`) and the page cache emptied; after a
  reboot on real hardware it can be slower. The first window was timed
  with software rendering and varies more; the wrapped and unwrapped runs
  also differ in their environment, so read it as "the sandbox does not
  delay the first window", not as a speed-up.
* **Memory.** Sampled while the app's window is up. The launcher stays as
  the sandbox's supervisor (architecture.md 6.12). One `xdg-dbus-proxy`
  serves the session, system and accessibility buses of an instance and
  runs in its own bwrap. PSS divides shared pages among the processes that
  map them, so it is the better measure of what one more app costs.

## What is measured

| step | how |
|---|---|
| evaluation | `nix eval --raw` of `config.system.build.toplevel.drvPath` of [`scripts/bench-desktop.nix`](../scripts/bench-desktop.nix) with `security.flatnix.enable` false and true, with `NIX_SHOW_STATS=1` and import-from-derivation disabled. One warm-up, then the median of `--runs` runs. |
| derivations | The derivations (derivers) of the store paths in the flatnix system's closure that the system without flatnix does not have. Of them, the ones every machine builds itself: `preferLocalBuild` set, or `allowSubstitutes` false. |
| cold build | `nix build --rebuild --keep-going` of those per-machine derivations, which rebuilds each one. |
| closure | `nix path-info --json -r` of both built systems: the sum of the NAR sizes, the difference and the added store paths. `flatnix-run` and `zypak`: their closures as flake packages. |
| launch, memory | `vm-bench` ([`tests/vm/bench.nix`](../tests/vm/bench.nix)), run under a fresh derivation name so that it runs again. Three apps from different toolkits: gnome-text-editor (GTK 4), evince (GTK 3) and qalculate-qt (Qt 6). 10 warm and 3 cold exec runs and 3 windows per app, wrapped and unwrapped. The test's checks are loose bounds that catch a large regression. CI runs it only when asked (`just ci-vm vm-bench`): it is slow, and timings on shared runners say little. |

`scripts/bench-desktop.nix` is a sway desktop with PipeWire, the GTK portal
and 12 graphical apps: Firefox, Thunderbird, LibreOffice, GIMP, Inkscape,
Evince, GNOME Calculator, GNOME Text Editor, Loupe, Celluloid, KeePassXC
and Element, plus git, htop, ripgrep and vim, which stay unwrapped. The
report also sandboxes NixOS's own `nixos-help`
(see [the report excerpt](media/report-excerpt.txt)).

## Rerunning

```sh
just bench                          # everything (the VM step needs KVM)
just bench --only eval,build        # no VM
just bench --out /tmp/bench --runs 5
FLATNIX_VM_LOCK=/tmp/vm.lock just bench --only vm
```

It needs about 4 GiB of free memory (`--min-free-gib`, default 4; it waits
for that before each evaluation and build), the apps above in the store or
the binary cache, and `--max-jobs 2` by default. The results go to
`<out>/bench.json` and `<out>/bench.md`; the VM test's output, with its
own `bench.json`, is linked as `<out>/vm`.

## Earlier measurements

Launch time on a NixOS desktop without a VM agrees: well under a tenth of
a second from `flatnix-run` start to exec inside the sandbox for apps with
hundreds of store mounts, against about a millisecond for a plain exec, and
up to under a second for the first launch after boot
([architecture.md 8.5](architecture.md#8-open-risks-and-verification-items)).
Evaluation counts with a different set of apps were within a few tenths of
a percent of the ones above.
