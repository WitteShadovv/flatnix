# Performance

What flatnix costs on a desktop-sized NixOS configuration: evaluation time,
the builds it adds, the closure size, the launch latency of a wrapped app and
the memory of the processes that run next to it. `scripts/bench`
(`just bench`) measures all of it and prints the tables below; rerun it to
check a change or your own hardware. It starts no app on the host: the
launch and memory numbers come from the `vm-bench` NixOS VM test.

## Results

Measured 2026-12-17 on Intel(R) Core(TM) i7-9750H CPU @ 2.60GHz (12 threads, 15.4 GiB), Linux 7.3.7, nix (Nix) 2.35.6; flatnix `dc452764913c`, nixpkgs `a349d4b3ce42` (2026-12-09); `--max-jobs 2`.

| `nix eval` of the toplevel `drvPath` | flatnix off | flatnix on | change |
|---|---:|---:|---:|
| wall time (median) | 62.76 s | 47.19 s | -24.8 % |
| CPU time (median) | 18.24 s | 20.65 s | +13.2 % |
| thunks | 7,071,250 | 7,190,297 | +1.7 % |
| function calls | 4,002,422 | 4,085,476 | +2.1 % |
| allocated | 737 MiB | 802 MiB | +8.7 % |

| Builds and closure |  |
|---|---:|
| packages: sandboxed / passed through / excluded | 13 / 89 / 14 |
| derivations of the added store paths | 172 |
| of them built on each machine | 41 |
| cold build of those 41 | 9 s |
| system closure, flatnix off | 9,098 MiB (1277 paths) |
| system closure, flatnix on | 9,112 MiB (1470 paths) |
| difference | +14.4 MiB (+0.2 %; 212 paths added, 20.9 MiB) |
| closure of `flatnix-run` | 54.3 MiB |
| closure of `zypak` | 85.1 MiB |

In the vm-bench VM (2 vCPUs, 1965 MiB, Linux 6.18.67); medians, milliseconds:

| app (toolkit) | exec, warm: wrapped / unwrapped | exec, cold: wrapped / unwrapped | launcher until bwrap (warm) | first window: wrapped / unwrapped |
|---|---:|---:|---:|---:|
| gnome-text-editor (GTK 4 (libadwaita)) | 78.7 / 6.5 | 335.8 / 5.1 | 30.7 | 533 / 1204 |
| evince (GTK 3) | 66.1 / 5.4 | 397.3 / 5.6 | 25.0 | 334 / 671 |
| qalculate-qt (Qt 6) | 55.7 / 5.4 | 285.9 / 5.4 | 24.0 | 274 / 290 |

| app | launcher RSS / PSS | xdg-dbus-proxy RSS / PSS | bwrap RSS / PSS |
|---|---:|---:|---:|
| gnome-text-editor | 4.3 / 2.3 MiB | 6.2 / 1.0 MiB | 6.5 / 0.9 MiB (3 processes) |
| evince | 4.3 / 2.4 MiB | 6.2 / 1.0 MiB | 6.4 / 0.9 MiB (3 processes) |
| qalculate-qt | 4.1 / 2.2 MiB | 6.1 / 1.0 MiB | 6.4 / 0.8 MiB (3 processes) |

How to read them:

* **Evaluation.** Thunks and function calls are exact counts, independent
  of the host. Wall and CPU time depend on the machine and its load. The
  machine above was running other builds at the same time, and the wall
  time of single runs varied by more than 20 s, so the wall-time row says
  nothing about flatnix; the CPU time is the better guide.
* **Builds.** The wrapper profiles, the wrappers and the report are
  built on each machine (`preferLocalBuild`, not substituted). The launcher,
  the seccomp filters, the database and zypak are ordinary packages from
  the binary cache. The cold build time is `nix build --rebuild` of the
  per-machine derivations, with `--max-jobs` as shown.
* **Closure.** The difference holds flatnix's own packages and a wrapper
  per wrapped package. The wrapped apps themselves are unchanged and not
  rebuilt.
* **Launch.** "exec" is the time from the fork of the launch to the first
  instruction of a program inside the sandbox (a `bash` from the app's own
  closure printing `$EPOCHREALTIME`), against the same `bash` run directly.
  "cold" runs start with the launcher's cache
  (`$XDG_RUNTIME_DIR/.flatnix/cache`) removed and the guest's page cache
  dropped. The VM reads the store from the host, whose page cache stays
  warm, so a cold start after a reboot on real hardware is slower.
  "launcher until bwrap" is the `FLATNIX_DEBUG=1` timestamp of the
  launcher's last step, the exec of bwrap, in a warm run. "first window" is
  the time to sway's `window` event `new`, with software rendering in the
  VM, so it varies more than the exec times. The two GTK apps showed their
  first window sooner wrapped than unwrapped in every run, whichever ran
  first. The two runs differ in more than the sandbox: the unwrapped one
  has the login environment (`XDG_DATA_DIRS`, `GTK_PATH` and the rest of
  the system profile), the wrapped one the app's own. The cause is not
  known, so read the column as "the sandbox does not delay the first
  window", not as a speed-up.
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
13th sandboxed package in the results is NixOS's own `nixos-help`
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

* Launch time on a NixOS desktop without a VM: 45 to 100 ms from
  `flatnix-run` start to exec inside the sandbox for gnome-calculator, GIMP
  and LibreOffice (400 to 670 store mounts), about 1 ms for a plain exec,
  and 200 to 700 ms for the first launch after boot
  ([architecture.md 8.5](architecture.md#8-open-risks-and-verification-items)).
* Earlier measurements with 10 apps gave 1.6 % more thunks and 2 % more
  function calls at evaluation, a launcher closure of 53.9 MiB and a zypak
  closure of 85 MiB. The run above agrees: 1.7 % more thunks and 2.1 %
  more function calls with 13 apps sandboxed, 54.3 MiB and 85.1 MiB.
