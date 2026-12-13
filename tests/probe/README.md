# tests/probe: sandbox introspection probe

`probe` is a small statically linked C program (musl, via `pkgsStatic`,
about 120 KiB) that prints a JSON description of the sandbox it runs in. Use it
to check that a flatnix sandbox is **no more permissive** than the real Flatpak
sandbox of the same app. It only needs its own binary, so you can bind-mount
the binary alone into Flatpak, plain bwrap or flatnix.

| file | purpose |
|---|---|
| `probe.c` | the probe |
| `package.nix` | `pkgsStatic.callPackage ./package.nix {}`. The install check refuses to build a dynamically linked binary |
| `build.sh` | builds the probe without a root flake and prints the binary path |
| `lib.sh` | shared helpers: build/stage the probe, start the host TCP and abstract-socket listener, mask the desktop for baselines |
| `controlled-env.sh` | runs a command in a throwaway session (private HOME, runtime dir, session bus, headless weston; `env -i`) |
| `run-host.sh` | (a) runs the probe on the host |
| `run-bwrap.sh` | (b) runs it under `bwrap --ro-bind / / --dev /dev --proc /proc --unshare-all` |
| `run-flatpak.sh` | (c) runs it inside a real Flatpak sandbox of an installed app |
| `run-flatnix.sh` | (d) runs it through the real flatnix launcher (`flatnix-run-probe`) with an app's generated profile |
| `compare.py` | diffs two reports and sorts each difference as MORE / LESS PERMISSIVE or NEUTRAL |
| `scrub.py` | removes personal data and reduces ambient host state to allowlists and flags |
| `test_scrub.py` | self-test for scrub.py/compare.py (`python3 -I -B test_scrub.py`) |
| `make-references.sh` | regenerates `reference/` inside `controlled-env.sh`, with a privacy gate |
| `parity.nix`, `parity.sh` | the Flatpak-vs-flatnix parity experiment (see `PARITY.md`) |
| `reference/` | scrubbed reports and compare output of the last parity run |
| `PARITY.md` | results of the parity experiment: every difference, explained |

## What the report contains

* `identity`: uid, gid and groups, `uid_map`/`gid_map`/`setgroups`, hostname, pid,
  the number of visible processes, `/proc/1/comm`, cgroup, `max_user_namespaces`.
* `namespaces`: the inode of each `/proc/self/ns/*` entry and an `unshared` flag.
  The flag is computed against `PROBE_HOST_NS` (the output of `probe --host-ns`
  on the host; the run scripts pass it in). Without that variable it falls back
  to the kernel's fixed init-namespace inodes. Those don't exist for mnt and
  net, so those two flags are then null.
* `security`: the five capability sets, decoded. Also NoNewPrivs, seccomp mode,
  the number of seccomp filters, dumpable, the LSM context (`lsm_context`, from
  `/proc/self/attr/current`: SELinux label or AppArmor profile, whichever LSM is
  active) and `apparmor` (only present with AppArmor). The `prctl()` values of
  NoNewPrivs and the seccomp mode are recorded too, so they survive without `/proc`.
* `syscalls`: 44 probes. Each runs in a forked child, and the probe records the
  errno, or the signal if the child was killed. Each call is built so that an
  unfiltered kernel and Flatpak's seccomp filter give different errnos. The
  `verdict` is:
  * `allowed`: success, or an errno the unfiltered kernel gives.
  * `ambiguous`: the unfiltered kernel and Flatpak's filter give the same errno
    (pivot_root, acct and syslog when unprivileged; AF_BLUETOOTH/CAN/TIPC without the module).
  * `blocked`: SIGSYS, Flatpak's errno, or **any other errno an unfiltered
    kernel would not give**. That covers other seccomp filters (ENOSYS instead of
    EPERM), LSMs, and limits such as ENOSPC from `user.max_user_namespaces=0` or
    `bwrap --disable-userns`. `match` says which: `flatpak-errno`, `other-errno`
    or `sigsys`. Comparing a `blocked` result with another `blocked` result is
    neutral, whatever the errno.
  * `unknown`: the child died of another signal (e.g. SIGSEGV), or the probe failed.

  Examples:
  * TIOCSTI, TIOCLINUX and TIOCSTI with the high bits set (the CVE-2017-5226
    bypass) are tried on a pipe. Unfiltered gives ENOTTY, filtered gives EPERM,
    and no keystroke is ever injected.
  * `mount(NULL,…)` gives EFAULT unfiltered and EPERM filtered.
  * `clone3(NULL,0)` gives EINVAL unfiltered and ENOSYS filtered.
  * Other probes: `unshare`/`clone(CLONE_NEWUSER)`, `open_tree`/`move_mount`/`fsopen`/`mount_setattr`,
    the AF_* socket families (netlink, bluetooth, can, packet, vsock, alg, key,
    tipc, inet/inet6/unix), ptrace, personality, perf_event_open,
    keyctl/add_key/request_key, umount2, pivot_root, chroot, setns, modify_ldt,
    syslog, userfaultfd, the NUMA calls, acct, uselib, io_uring and bpf.
* `flatpak_info`: the raw contents of `/.flatpak-info`.
* `env`: all environment variables.
* `network`: whether AF_INET/AF_INET6 sockets can be created; the interfaces
  in this netns (from `/proc/net/dev`); a loopback self-test; whether the host
  listener is reachable (`PROBE_HOST_TCP`, `PROBE_HOST_ABSTRACT`, which show
  whether the host netns is shared); outbound TCP to `PROBE_EXTERNAL` (default
  `1.1.1.1:443`, `off` disables it).
* `sockets`: connect() attempts to wayland, X11 (path and abstract), pulse,
  pipewire, session and system bus, nix-daemon, systemd private sockets,
  docker/podman, gpg-agent, ssh-agent and at-spi. Also a scan of every socket
  under `$XDG_RUNTIME_DIR` (depth 2) and `/tmp` (depth 1); symlinks to sockets
  are followed (Flatpak and flatnix link `bus`, `wayland-0` into the runtime
  dir from `/run/flatpak`), symlinks to directories are not.
* `dbus`: a minimal D-Bus client written for the probe (no libdbus). It uses
  SASL EXTERNAL, then `Hello`, `ListNames` and `ListActivatableNames`, and sends
  `org.freedesktop.DBus.Peer.Ping` to well-known names with **NO_AUTO_START**, so
  nothing gets activated. This covers `org.freedesktop.portal.Desktop`,
  `org.freedesktop.Flatpak` (host command execution), secrets, systemd and
  others. It runs against both the session bus and the system bus. Add more
  session bus names with `PROBE_DBUS_TARGETS=a,b`.

  The session bus is located like libdbus does: `DBUS_SESSION_BUS_ADDRESS`,
  else `$XDG_RUNTIME_DIR/bus`, else `/run/user/$UID/bus` (`address_source` says
  which). Two extra sections always connect to the fixed sockets:
  `session_uid_path` (`/run/user/$UID/bus`) and `system_default_path`
  (`/run/dbus/system_bus_socket`). Clearing the env var, or pointing it at a
  filtering proxy, therefore does not hide a raw bus that is still mounted.
  In Flatpak, `/run/user/$UID/bus` is the proxy, so it shows the same filtered names.
* `filesystem.paths`: for about 90 host paths (`/`, `$HOME`, `~/.ssh`, `/etc`,
  `/run/user/$UID`, `/tmp`, `/dev/*`, `/sys`, `/proc`, `/nix/store`,
  `/run/opengl-driver`, …) it records exists, type, mode, owner, `dev`
  (major:minor), readable/writable/executable, the symlink target, and the
  sorted top-level listing (count only above 200 entries). Add paths with
  `--paths a:b` or `PROBE_EXTRA_PATHS`; `$HOME`, `$UID` and `$XDG_RUNTIME_DIR`
  are expanded.
* `filesystem.homes`: the home-relative paths (`$HOME/.ssh`, `~/Documents`, …)
  are probed under up to three homes: the sandbox's `$HOME`, `PROBE_HOST_HOME`
  (the real home; `lib.sh` sets it and every run script passes it in), and the
  home that `/etc/passwd` lists for our uid. So a launcher that changes `$HOME`
  can't hide the real `~/.ssh`.
* `filesystem.mounts`: the parsed `/proc/self/mountinfo` (mountpoint, root, dev,
  fstype, source, ro).

## compare.py

```
compare.py [--host host.json] A.json B.json [--verbose] [--json] [--fail-on-more-permissive]
```

The output describes how B differs from A. For each kind of fact the direction
is fixed:

* namespace unshared: unshared is tighter.
* seccomp mode, NoNewPrivs, filter count: higher is tighter.
* capability sets and visible names, paths or sockets: extra members are more
  permissive.
* syscall verdict: `blocked` < `ambiguous`/`unknown` < `allowed`.
* reachable, exists, readable, writable: true is more permissive.
* Directory listings are compared by name. If one side is too large to list
  (more than 200 entries), they are compared by `entries_count`.

Env values, mount layout and file types are reported as neutral.

**Ambient host state is neutral unless it means access.** Both reports go
through `scrub.py` first (`--raw` skips this). Which files exist in `/tmp`,
which other apps' sockets, bus names, `/etc` entries, network interfaces or
host mounts exist is host state, not sandbox definition: scrub.py keeps only
allowlisted names and records the rest as a flag. compare.py compares the
flags as bool+ facts: `<path> ambient entries visible`, `<scan>: ambient
sockets reachable`, `<bus>.names: ambient names visible`, `non-loopback
interfaces visible`, `ambient host mounts: any writable`. So a sandbox that
can list host `/tmp`, reach any host socket or see unfiltered bus names is
still MORE PERMISSIVE, but two captures taken with different apps open no
longer differ. Concrete checks (exists/readable/writable of the ~90 fixed
paths, `connect()` to well-known sockets, D-Bus pings) are compared as before.

**Missing data is never neutral.** If A has a fact and B doesn't, it is reported
as MORE PERMISSIVE with `(missing): cannot verify`. That covers a missing
section, a run without `/proc`, a null seccomp field, and a listener test that
wasn't configured because the launcher stripped `PROBE_*`. A `[coverage]` line
also flags every top-level section that A has and B lacks. Facts that are
missing because the object doesn't exist take their "nothing" value instead:
a path that doesn't exist isn't readable (and its readable and listing lines are
folded into `exists`), a bus that isn't connected has no names and answers no
pings, a `[Context]` key that is absent grants nothing, and a mountpoint that is
absent isn't writable. `--fail-on-more-permissive` therefore fails when B can't
be shown to be as tight as A.

**Scrubbed references.** `scrub.py` sets `meta.scrubbed`. compare.py runs
every report that is not scrubbed yet through the same scrubber (this
machine's user, home and hostname; the app IDs of both reports as subjects)
and collapses numbered placeholders (`<ambient-N>`, `<store-N>`, `<uuid-N>`,
...) in both. A fresh run can then be compared with a committed reference: a
fresh `run-flatnix.sh` of the Calculator wrapper against
`reference/flatnix-org.gnome.Calculator.json` gives 0 MORE, 1 LESS (an ambient
file in the app's `/var/tmp` left by the earlier Flatpak run), 0 NEUTRAL.

Normalised away before diffing:

* The **probe directory**. `run-flatpak.sh` adds a temporary
  `--filesystem=<dir>:ro`, so every mount, path, listing entry (including the
  parent directories Flatpak creates for it) and `[Context] filesystems` token
  that mentions `meta.probe_dir` is dropped. `extra-args` and the whole
  `[Instance]` section are ignored too, apart from `devel` and the bus-proxy
  flags.
* `PROBE_*` env vars and the listener port and abstract socket name.
* `/nix/store` hashes, Flatpak instance ids and paths, commits, PIDs,
  namespace inodes, D-Bus unique names and the hostname.

With `--host` (a `run-host.sh` report from the same boot), a path that became
writable counts as MORE PERMISSIVE only when its device also exists on the
host. Flatpak's own tmpfs `/`, `/dev/shm` and similar then become neutral.
Caveat: this works per device. Flatpak's private `/tmp`, which is
`$XDG_RUNTIME_DIR/.flatpak/<id>/tmp`, and its `/var/tmp`, which is
`~/.var/app/<id>/cache/tmp`, sit on host filesystems, so they are still flagged
(with the device annotated).

## Running the probe through flatnix

`run-flatnix.sh` uses the launcher's probe hook (docs/interfaces.md 2.4). It
needs a `probe-hook` build (`packages.flatnix-run-probe`; the normal
`flatnix-run` refuses the probe as command with exit 125):

```
run-flatnix.sh <wrapped package or profile.json> [APP_ID] > flatnix-<app>.json
```

It stages the probe alone in a fresh directory D and runs
`FLATNIX_PROBE=D/probe FLATNIX_PROBE_DIR=D flatnix-run --profile P -- D/probe --pretty`.
The hook adds `--ro-bind D D` (not recorded in `/.flatpak-info`), accepts
exactly `D/probe` as command and passes the `PROBE_*` variables through. That
is the flatnix twin of `run-flatpak.sh`'s `--filesystem=D:ro --command=D/probe`,
and compare.py drops D on both sides. The launcher is `$FLATNIX_RUN`, else
`nix build path:<repo>#flatnix-run-probe`. A wrapped package with several
groups needs APP_ID. `run-flatnix.sh --raw CMD ...` keeps the old
launcher-agnostic mode (`{probe}`, `{probedir}`, `{hostns}` substituted in
CMD), e.g. for a profile that lists `PROBE_*` in
`options.extraEnvPassthrough` (as tests/vm does) or for plain bwrap:

```
./run-flatnix.sh --raw bwrap --ro-bind /nix/store /nix/store --dev /dev --proc /proc \
   --tmpfs /tmp --unshare-all --ro-bind {probedir} {probedir} \
   --setenv PROBE_HOST_NS {hostns} -- {probe} --pretty > x.json
```

## Regenerating the references

Never capture references in your desktop session: unsandboxed probes list
`/tmp`, `/etc`, the runtime dir, the session bus and the cgroup tree, which
describe everything you have running. `make-references.sh` therefore
re-executes itself inside `controlled-env.sh`:

* `env -i` with fresh `HOME` (with canary files in `~/.ssh`, `~/Documents`,
  ...), `XDG_RUNTIME_DIR` (0700), XDG dirs and `TMPDIR` in one work dir,
  deleted afterwards; `DISPLAY`/`XAUTHORITY` unset; `PATH` limited to the
  harness tools;
* a private `dbus-daemon` with no activatable services (nothing on the real
  session bus is seen or started; no portal can show UI);
* a private headless weston as `$WAYLAND_DISPLAY`;
* listening stand-ins for `pulse/native`, `pipewire-0`, `gnupg/S.gpg-agent`
  and a canary socket in the private runtime dir;
* `PROBE_HOST_HOME` set to the real home, so the probe checks (stat/access
  only, names are never kept) whether a sandbox exposes it;
* `PROBE_EXTERNAL=off` (no outbound connection) unless set;
* `run-host.sh` and `run-bwrap.sh` swap the real `/tmp` and `/run/user/$UID`
  for the controlled ones (`lib.sh desktop_mask_args`), so even the
  unsandboxed baselines never connect to the real desktop's sockets.

What stays host-wide: the system bus, `/etc`, `/proc`, `/sys`, the kernel,
the real home's metadata, and `systemd --user` (Flatpak and flatnix both
create their transient `app-*.scope` through `/run/user/$UID/systemd/private`).
scrub.py reduces all of that to allowlists and flags.

```
./parity.sh                      # the parity experiment, see PARITY.md
# or by hand, with an existing throwaway installation:
FLATPAK_USER_DIR=/var/tmp/x/flatpak ./make-references.sh \
    --flatnix org.gnome.Calculator=/nix/store/...-gnome-calculator-51.1 \
    org.gnome.Calculator@org.freedesktop.Platform//24.08
```

`APP@RUNTIME` adds `--runtime=RUNTIME` to `flatpak run`. Permissions come from
the app's metadata (and overrides; a throwaway `FLATPAK_USER_DIR` has none),
not from the runtime, so one small runtime serves every app.

**Privacy gate.** After scrubbing, make-references.sh greps the output for the
user name, home path and hostname, plus every word in `$REFERENCE_FORBID`
(comma separated; put the names of software you run there, it is not written
anywhere). Any hit deletes the new files and fails the run.

scrub.py's policy (fail closed): listings of `/`, `/etc`, `/run`, `/usr`,
`/var`, `/dev`, the runtime dir, the homes and a few more keep only
allowlisted generic names; `/tmp`, `/var/tmp`, `/var/lib`, `/mnt`, `/media`,
`/srv`, `/opt`, `/root`, `/dev/shm`, `~/.ssh`, `~/Documents` and the other
personal directories keep no names at all; `/nix/store` keeps only its size;
`~/.var/app` and `.flatpak` keep only the app IDs under test. Paths under
`/run/host/root`, `/run/host/etc` follow the rules of the host path they
expose. Mounts, scanned sockets and symlink targets outside those rules become
`<ambient-N>`. Bus names other than `org.freedesktop.*`, `org.a11y.Bus`,
`ca.desrt.dconf`, `org.gtk.vfs.*` and the app IDs under test, network
interfaces other than `lo`, and the cgroup path (unless it is the app's own
`app-flatpak|flatnix-<id>-N.scope`) are reduced to flags. Store paths become
`<store-N>` (hash and name). Hardware-specific device nodes (vendor GPU
nodes such as `/dev/nvidia*`, DRM `card`/`renderD` numbers, input `event`
numbers, disks, device-mapper names, sound cards, video, hidraw, USB bus
numbers, ...) become `<gpu-N>`, `<dri-card-N>`, `<input-event-N>`,
`<disk-N>`, ... in listings, path keys, mountpoints, mount roots and
sources; the numbering is natural order over all reports scrubbed together,
so one node has the same placeholder in every file of a run (a fresh
report compared with a reference is numbered on its own, so its numbers
may differ). Environment variables on an allowlist keep their value,
secret-looking names (`*TOKEN*`, `*KEY*`, ...) are kept with value
`<redacted>`, all other names are dropped (`env_ambient: true`).
