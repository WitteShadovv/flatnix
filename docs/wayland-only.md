# Design: X11 policy (`wayland-preferred`) and Landlock IPC scoping

Status: implemented on branch `feat/wayland-only` (2026-12-13). Section 8
lists where the implementation differs from this design and what the VM
tests found. Sections marked **[verify]** were claims to confirm in a VM;
section 8 says how each was settled.

Two changes, which only help together:

* **(a) X11 policy.** A new option decides whether an app that can use
  Wayland keeps X11. The default, `wayland-preferred`, takes X11 away from
  apps that declare Wayland support.
* **(b) Landlock scoping.** The launcher puts the sandbox in a Landlock
  domain that scopes abstract unix sockets and signals. Today an app with
  `--share=network` shares the host network namespace, and with it every
  abstract unix socket on the host, including the X server's
  `@/tmp/.X11-unix/X0`. Taking the X11 socket away therefore does not stop
  such an app from talking to the X server (`tests/probe/PARITY.md`: "the
  X11 abstract socket is reachable wherever the host net namespace is
  shared").

## 0. Constraint: no per-app knowledge

The owner's rule is that nothing in code, data files or module defaults may
encode knowledge about specific apps or tools. Every rule below uses only
these generic signals:

* the app's own declared permissions (`sockets=wayland`, `x11`,
  `fallback-x11`, `shared=network`);
* launch-time facts: whether `$WAYLAND_DISPLAY` is a socket (Flatpak's
  `has-wayland`), the shape of `$DISPLAY`, the Landlock ABI of the kernel;
* options the user sets: `security.flatnix.x11`, `security.flatnix.landlock`
  and their per-app forms `apps.<name>.x11` and `apps.<name>.landlock`.

The policy never adds a grant and never sets toolkit-specific variables
or arguments. An earlier version of this branch granted `wayland` to
x11-only apps detected as Electron/Chromium and added Ozone variables
(`ELECTRON_OZONE_PLATFORM_HINT`, `NIXOS_OZONE_WL`) and
`--ozone-platform-hint=auto`; the review found that to be per-tool
knowledge, and it was removed (§2.3).

`lib/data/` gains nothing. The VM tests use real apps (element-desktop,
signal-desktop, chromium) as fixtures. These are tests, not shipped
configuration. The docs explain the options and do not list per-app presets.

## 1. Numbers from the Flathub DB

Source: `db/flathub-permissions.json`, x86_64 contexts, 4197 apps, generated
2026-12-13T12:11:32Z. "EOL" means the entry has an `eol` key.

| declared sockets | apps | not EOL | with `network` | Electron/Chromium base | effect of `wayland-preferred` |
|---|---:|---:|---:|---:|---|
| `wayland` + `fallback-x11` | 2000 | | | 146 | none (already no X11 on a Wayland session) |
| `wayland` + `x11` + `fallback-x11` | 992 | | | 30 | none: `fallback-x11` overrides `x11` (flatpak-metadata(5); `Context::compute_allowed`) |
| **`wayland` + `x11`** | **234** | 130 | 188 | 38 | **affected**: `x11` becomes `fallback-x11`, so no X11 on a Wayland session |
| **`x11` only** | **907** | 710 | 584 | 110 | **keeps X11, report `CHECK`** (§2.3) |
| `fallback-x11` + `x11`, no `wayland` | 2 | | | | `CHECK`: no display on a Wayland session, as with Flatpak |
| `wayland` only | 5 | | | | none |
| no display socket | 57 | | | | none |

Today 1141 Flathub apps keep X11 on a Wayland session. With
`wayland-preferred` the number drops to 907. With `deny` it is 0 (local
displays; TCP X displays stay reachable for network apps, §8). 2593 apps (62 %) share the network. For these, (b)
closes the host abstract-socket namespace, including the X server whether
X11 was granted or not.

## 2. (a) X11 policy

### 2.1 Options

```nix
security.flatnix.x11 = "wayland-preferred";   # "flatpak" | "wayland-preferred" | "deny"
security.flatnix.apps.<name>.x11 = null;      # null = use the global value
```

* `flatpak`: the permissions as declared. This is the current behaviour.
* `wayland-preferred` (default): an app whose final context grants `wayland`
  never gets X11 while a Wayland display exists. Apps without `wayland`
  keep their X11 grant and get a report `CHECK`.
* `deny`: no X11 socket and no `DISPLAY` for any app. Apps without
  `wayland` get a `CHECK` that they will not start. An X server that
  listens on TCP stays reachable for network apps (§8, "TCP X displays").

The per-app key works like every other `apps.<name>` key: a package name at
evaluation time, or an app ID at build time. It is the only switch.
`apps.<name>.permissions = [ "--socket=x11" ]` is still subject to the
policy, so a user who wants raw X11 for an app sets
`apps.<name>.x11 = "flatpak"`. When a user layer granted `x11` and the
policy then rewrote it, the report adds a `NOTE` that says so.

### 2.2 Where it is applied: a last mkprofile layer

`build_permissions()` gets a new layer after the user layers and before the
post-merge filters (architecture.md §5.3 gains item 5):

```
flathub|strict|empty → nix-overrides → nix-electron/chromium → module:apps.<key>…
  → policy:x11=<mode>              (new)
```

All three outputs are written from this final context: the profile
(`permissions.context.sockets`), `/.flatpak-info [Context]` (the launcher
writes it from the profile) and the report. They therefore agree by
construction.

Transformation on the context's socket table (Flatpak semantics):

| mode | app has `wayland` (unconditionally or `--socket-if`, §8) | action |
|---|---|---|
| `flatpak` | – | none |
| `wayland-preferred` | yes | an unconditional `x11` is removed and `fallback-x11` is added. A conditional `x11` (only possible from user permissions, 0 in the DB) is removed |
| `wayland-preferred` | no | none; `CHECK` |
| `deny` | – | `x11` and `fallback-x11` are removed; `CHECK` when no `wayland` remains |

**Decision: rewrite to `fallback-x11`, do not drop.** Flatpak already has the
exact semantics we want in `fallback-x11`: X11 only `if:!has-wayland`,
evaluated at launch. flatnix ports it in `Context::compute_allowed`
(`launcher/src/context/mod.rs:944-957`). The rewrite has three effects:

* On a Wayland session the app gets no X11. The `/tmp/.X11-unix` tmpfs is
  empty and `DISPLAY` is unset (`x11::add_x11_args(allowed=false)`).
* On a session without Wayland (pure Xorg) the app still starts with X11,
  as it would under Flatpak with `fallback-x11`. There, X11 is the only
  display and its snooping risk is already a property of the session.
* No new launcher semantics are needed. The launch-time re-check is the
  existing `has-wayland` evaluator.

The task text asked to drop both `x11` and `fallback-x11`, and to let only
apps that declared `fallback-x11` fall back. That would leave the 234
affected apps with no display at all on an Xorg session, with no security
gain, because nothing better than X11 exists there. Users who want X11 gone
on every session use `deny`.

### 2.3 Electron/Chromium apps

The policy treats them like every other app: it rewrites their own `x11`
grant and adds nothing.

* **No Ozone settings.** Electron 38 and later and Chromium 140 and later
  default to `--ozone-platform=auto` and pick Wayland on their own when
  `WAYLAND_DISPLAY` is set (`vm-electron` starts element-desktop,
  signal-desktop and chromium without any Ozone flag and checks for an
  `xdg_shell` window). An older app that only uses Wayland when told to
  gets the variable or argument from the user:
  `apps.<name>.environment` or `apps.<name>.permissions`.
* **No upgrade of x11-only apps.** An x11-only app keeps X11 under
  `wayland-preferred` (report `CHECK: X11 app`) and has no display under
  `deny`, whatever its runtime. The user grants Wayland with
  `apps.<name>.permissions = [ "--socket=wayland" ]`; the policy then
  rewrites its `x11` like any other app's.

Both were in the first version of this branch (a `nix-ozone:<kind>` layer
and a `wayland-added` action driven by the Electron/Chromium detection of
`inner_sandbox_reason()`). They were removed after review: environment
variables and flags of one toolkit, and a grant chosen by recognising a
runtime by name, are per-tool knowledge (§0). The existing
`ELECTRON_DISABLE_SANDBOX`/`--no-sandbox` rule (architecture.md 8.3) is
unchanged and is not used by the policy.

### 2.4 Launcher

* `options.x11` (`"flatpak" | "wayland-preferred" | "deny"`) is added to
  the profile schema and `profile.rs`. `--check-profile` and every launch
  **refuse** a profile whose context contradicts it: `x11` or
  `fallback-x11` under `deny`, or unconditional `x11` next to `wayland` under
  `wayland-preferred`. The launcher does not repair such a profile silently,
  so the profile and `/.flatpak-info` never diverge. `lib-tests` already
  runs `--check-profile` on every generated profile.
* Runtime override files can only narrow (architecture.md §6.11), so they
  cannot bring X11 back. If one removes `wayland`, an app with `fallback-x11`
  has no display on a Wayland session. That is Flatpak's behaviour too and is
  documented, not special-cased.
* `FLATNIX_DEBUG=1` logs `x11: policy=<mode> has-wayland=<b> allowed=<b>`.

### 2.5 Report

`manifest()` gets `x11: {mode, action, …}`, where `action` is one of
`none`, `fallback` (rewritten), `kept-x11-only`, `denied` or `no-display`. `cli.py` prints:

* `CHECK: X11 app: can read input of other X11 apps; consider a
  Wayland-capable alternative or x11 = "deny"` (under `wayland-preferred`,
  `action = kept-x11-only`);
* `CHECK: X11 denied and no Wayland socket: the app will not start` (under
  `deny`);
* `CHECK: x11 -> fallback-x11 (wayland-preferred): …` for rewritten apps,
  which includes user-granted `x11` (a `CHECK`, not a `NOTE`, since §8:
  such an app may need X11);
* `CHECK: X11 withheld, but landlock = off with the network: …` when the
  policy withholds X11 from an app with `shared=network` and its
  `landlock` is `off`;
* `CHECK: X11 withheld, but network + home access: …` (manifest
  `x11.tcpWithHome`) when the policy withholds X11 from an app with
  `shared=network` and `filesystems=home` or `host`: an X server that
  listens on TCP stays reachable, and the app can read the X authority
  cookie (§8, "TCP X displays");
* the Landlock line from §3.5.

## 3. (b) Landlock scoping

### 3.1 Kernel facts (Documentation/userspace-api/landlock.rst)

* ABI 6 (Linux 6.12) adds `scoped` to `struct landlock_ruleset_attr` with
  `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` and `LANDLOCK_SCOPE_SIGNAL`:
  * connecting to an abstract unix socket is limited to sockets "created by
    a process in the same or a nested Landlock domain". An unconnected
    datagram `sendto` is checked in the same way;
  * signals may only be sent to processes "within the same or a nested
    Landlock domain".

  Neither scope allows exceptions (`landlock_add_rule`). A denial is
  `EPERM`.
* Scopes restrict only what happens *from inside* the domain. The launcher
  and other host processes outside it can still signal the sandbox and
  connect to its abstract sockets.
* `landlock_restrict_self` needs `no_new_privs`, or `CAP_SYS_ADMIN` in the
  caller's namespace.
* ABI 7 adds the `LANDLOCK_RESTRICT_SELF_LOG_*` flags. By default only
  denials of the same executable are logged, so after `execve(bwrap)`
  nothing reaches the audit log. ABI 8 adds `TSYNC`, which is not needed
  because the restricting child is single-threaded.
* The mount and `pivot_root` restriction applies to "threads sandboxed with
  filesystem restrictions". A ruleset with `handled_access_fs = 0` and
  `handled_access_net = 0` handles no filesystem access, so bwrap's mounts,
  `pivot_root` and user-namespace setup are expected to work **[verify]**.
  Landlock's ptrace rule (a tracee must be in a sub-domain of the tracer)
  applies too. It only stops the sandbox from tracing outward.
* NixOS: `CONFIG_SECURITY_LANDLOCK=y` and the default `security.lsm`
  contains `landlock`. The VM test kernel is 6.18 (ABI ≥ 7).

### 3.2 Mechanism

* Raw syscalls `SYS_landlock_create_ruleset` (444) and
  `SYS_landlock_restrict_self` (446) through `libc`, in a new
  `launcher/src/run/landlock.rs` of about 100 lines. The `landlock` crate is
  not used: it adds dependencies and a `cargoHash` change, the code is tiny,
  and the child must stay async-signal-safe.
* Parent, before the fork in `supervise::run`:
  1. probe `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`;
  2. if the ABI is ≥ 6, create a ruleset fd (`O_CLOEXEC`) with
     `{handled_access_fs: 0, handled_access_net: 0, scoped: S}` (24-byte
     attribute);
  3. if the ABI is < 6, or the call fails with `ENOSYS`/`EOPNOTSUPP` (no
     Landlock, or Landlock not in `lsm=`), log at debug level and continue
     without it.
* Child, after `setpgid`/`tcsetpgrp` and before `execve(bwrap)`:
  `prctl(PR_SET_NO_NEW_PRIVS, 1)`, then `landlock_restrict_self(fd, 0)`.
  If that fails (for example `E2BIG`, the 16-layer nesting limit), the
  child writes the error to the existing error pipe and exits, and the
  launcher fails closed with exit 126. The parent already confirmed support,
  so a failure here is unexpected.
* **Scope of the domain:** bwrap, the app and everything the app starts.
  **Not** in it: the supervising launcher, which must stay free to signal
  and forward into the sandbox; the `xdg-dbus-proxy` bwrap, which is
  trusted and whose upstream bus address may be `unix:abstract=` on
  non-NixOS hosts (the a11y bus on old at-spi too); and the Wayland
  security-context setup, which is done by the launcher. Possible follow-up:
  give the proxy a signal-only domain.
* **no_new_privs:** unprivileged bwrap sets it itself, so setting it earlier
  changes nothing for the sandbox. A setuid bwrap would stop working under
  it. The modules refuse setuid bwrap; the launcher already knows
  `bwrap_unprivileged`. With a setuid bwrap it skips Landlock and warns
  (under `require` it refuses).
* Dry runs (`--print-bwrap-args=json`) gain
  `"landlock": {"abi": N, "scoped": ["abstract-unix-socket", "signal"]}` or
  `null`, so tests can check the decision without starting anything.
* `FLATNIX_DEBUG=1` on ABI ≥ 7 passes
  `LANDLOCK_RESTRICT_SELF_LOG_NEW_EXEC_ON`, so denials inside the app show
  up in the audit log while debugging.

### 3.3 The X11 exception (decision)

libxcb 1.17 (`src/xcb_util.c`, `_xcb_open`) first tries the abstract socket
and falls back to the path socket **only** on `ENOENT` or `ECONNREFUSED`:

```c
fd = _xcb_open_abstract(protocol, file, filelen);
if (fd >= 0 || (errno != ENOENT && errno != ECONNREFUSED))
    return fd;            /* EPERM from Landlock: no fallback */
fd = _xcb_open_unix(protocol, file);
```

An app that is **granted** X11 and shares the host network would therefore
fail to connect at all: the abstract socket exists in its network namespace
and Landlock answers `EPERM`. Without shared network it gets
`ECONNREFUSED` (another namespace) and falls back to the bound path, which
works.

Decision for v1: when X11 is effectively allowed at launch, `DISPLAY` is a
local display and `shared=network`, the launcher scopes **signals only**
for that app and logs why. Such an app can already reach the X server
through its bound path socket, so the only thing it keeps is access to
*other* host abstract sockets. Under `wayland-preferred` these are the
x11-only network apps (584 on Flathub), and they already carry the X11
`CHECK`. The report says `CHECK: X11 + network: abstract-socket scoping off`.

Evaluated and deferred (phase 2, only with VM evidence across toolkits):

* rewrite `DISPLAY` to `unix:/tmp/.X11-unix/X<n>`. libxcb's full-path form
  skips the abstract attempt. It needs the filtered Xauthority entries
  written with an empty display number (path displays look up number `0`).
  It also breaks clients that parse `DISPLAY` themselves;
* Remote and TCP displays are unaffected because they do not use abstract
  sockets. The same holds the other way round: the abstract scope does not
  keep a network app off an X server that listens on TCP (§8).

### 3.4 Options

```nix
security.flatnix.landlock = "auto";      # "auto" | "require" | "off"
security.flatnix.apps.<name>.landlock = null;
```

The task text proposed a boolean. An enum like `wayland.securityContext` is
better, because `require` lets a user insist on the guarantee that makes
`wayland-preferred` effective for network apps. `auto` applies Landlock
when the kernel supports it and logs at debug level when it does not (a
warning when X11 is withheld from a network app; `require` under
`x11 = "deny"` with the network, §8).
`require` refuses to start (exit 126) when the ABI is below 6 or bwrap is
setuid. `off` is for an app that needs host abstract sockets (§3.6). The
profile carries `options.landlock`.

### 3.5 Compatibility

| IPC | transport | effect |
|---|---|---|
| Wayland, security context | path | none |
| D-Bus session, system, a11y (through the proxy) | path to the proxy; the proxy is outside the domain | none |
| PipeWire, PulseAudio, JACK | path | none |
| ssh-agent, gpg-agent, pcscd, CUPS, journald, resolved, gssproxy | path | none |
| X11 granted, no network | own netns → `ECONNREFUSED` → path | none |
| X11 granted, with network | abstract `EPERM` | handled by §3.3 (abstract scoping off) |
| X11 not granted, with network | abstract | **blocked**: the point of the change |
| Chromium/Electron `ProcessSingleton` | path in the per-app `/tmp` | none, also across instances |
| abstract sockets inside one sandbox instance | same domain | allowed |
| abstract sockets **between two instances** of an app with network | two launches, two sibling domains | **blocked**: new behaviour. Without `network` they are already isolated by separate netns, in Flatpak too. Escape hatch: `apps.<name>.landlock = "off"` |
| legacy `unix:abstract=` buses passed in the environment (old IBus, ICE/`SESSION_MANAGER`) | abstract | blocked. The environment allowlist drops most of these already |
| launcher → sandbox signals (forwarding, ^C, `flatpak kill`) | outside → inside | none |
| kernel-generated signals (SIGCHLD, tty, pdeath) | not `security_task_kill` from the domain | none **[verify]** |
| `kill(0, sig)` inside | own process group, all in the domain | none |
| Spawn portal sub-sandboxes (`feat/spawn-portal`) | started outside the domain → sibling domain | parent and child cannot signal each other or use each other's abstract sockets directly. Zypak and pressure-vessel use fds and portal calls; that branch must apply the same scopes to sub-sandboxes |

### 3.6 Signals: what scoping adds

flatnix always uses `--unshare-pid`, so a sandboxed process cannot *name* a
host pid with `kill(2)`. Signal scoping is defence in depth for pidfds that
reach the sandbox (`SCM_RIGHTS` from a host service, an inherited fd),
`F_SETOWN`/SIGIO, and any future shared-pid mode (Spawn portal
`--parent-share-pids`, `flatpak enter`). The VM test therefore checks a
pidfd, not a raw pid; with a raw host pid the result would be `ESRCH` or a
wrong in-sandbox target, which proves nothing.

## 4. Threat model changes

* **New guarantee (stricter than Flatpak):** an app with `shared=network`
  can no longer connect to abstract unix sockets created outside its own
  launch. This covers the X server (Xwayland under wlroots compositors is
  started without `-auth` [verify in vm]; other servers may admit any
  process of the user by uid), legacy abstract D-Bus/IBus/ICE sockets, other
  sandboxes' abstract sockets, and any host service listening in the
  abstract namespace. The exception is §3.3.
* **New guarantee:** the sandbox cannot signal processes outside its domain,
  even with a pidfd.
* **X11 default narrowed:** the 234 `wayland` + `x11` Flathub apps lose X11
  on Wayland sessions.
  With Landlock this holds for network apps too. Without Landlock (older
  kernel, `landlock = "off"`) `wayland-preferred` still removes the bound
  socket and `DISPLAY`, but a network app can still reach the X server's
  abstract socket. The README says so, the launcher warns at launch (§8)
  and `landlock = "require"` is the way to insist; under `x11 = "deny"` a
  network app fails closed without Landlock.
* **Not covered: TCP X displays.** Everything above is about the local X
  server's unix sockets. An X server that listens on TCP (`-listen tcp`,
  `ssh -X` forwarding on `localhost:60<n>`, a remote display) stays
  reachable for every network app, under `deny` too; it then still asks
  for its cookie, which an app with `home` or `host` access can read (§8).
* **Unchanged:** apps granted X11 can still read the input of every X11
  client. Landlock adds no filesystem or network restriction (it handles no
  access rights). The launcher, bwrap and the proxy stay trusted, and the
  kernel's Landlock is a new dependency but not a new trusted userspace
  component.
* README "Deliberately different" gains two rows (X11 policy, Landlock
  scoping). The §7 parity table, `tests/probe/PARITY.md` (the abstract X11
  item becomes a MORE RESTRICTIVE difference) and the `docs/comparison`
  rows "X11 … same weakness" are updated once the branch lands.

## 5. Implementation plan (files)

* `modules/common-options.nix`: `x11`, `landlock`, `apps.<n>.x11` and
  `apps.<n>.landlock`; `modules/wrap.nix` and `lib/wrapPackage.nix` pass them
  through, with library defaults `wayland-preferred` and `auto`.
* `lib/mkprofile/.../wrap.py`: the policy layer, manifest
  fields, `options.x11`/`options.landlock`. `cli.py`: the report lines.
  `context.py`: a helper for socket-table rewriting.
* `launcher/profile.schema.json`, `profile.rs`: new options and the
  consistency check. `run/landlock.rs`; `run/supervise.rs`: fd and child
  hook; `run/mod.rs`: the scope decision (a pure function, unit-tested),
  the dry-run JSON and the debug log.
* Docs: README (options table, threat model, Known gaps), architecture
  §5.3, §6.9, §6.11 and §7, `profile-schema.md`, `interfaces.md`,
  CHANGELOG (the default change is user-visible).

## 6. Test plan

Rules: NixOS VM tests only, one VM at a time, `--max-jobs 2`, binary-cache
packages, check `df -h /nix` first.

**Unit (Rust):** the ABI gating table (ENOSYS, EOPNOTSUPP, ABI 5, ABI 6,
ABI 7 with debug); the scope decision
`(x11_allowed, display_local, network, mode, bwrap_setuid)` → scopes or
refusal; the 24-byte attribute layout; profile validation of `options.x11`
and `options.landlock`, including inconsistent contexts.
**Unit (Python, `lib-tests`):** the policy transform over the six DB
classes of §1; conditional `x11`; the user-granted `x11` NOTE;
`replacePermissions`; no grant and no toolkit settings for a detected
Electron/Chromium runtime (§2.3); report lines;
`deny`; per-app keys by pname and by app ID.
**Eval:** option types, per-app values reaching the profile, the default
change visible in `eval-nixos`.

**VM `vm-x11-policy` (new, headless sway + Xwayland, `DISPLAY` set):**
testapp profiles built with `replacePermissions`:

1. `wayland`+`x11`: the profile and `/.flatpak-info` say
   `wayland;fallback-x11`; inside, `DISPLAY` is unset and `/tmp/.X11-unix`
   is empty;
2. x11-only: X11 works (`xdpyinfo` through the bound socket) and the report
   has the X11 CHECK;
3. `apps.<n>.x11 = "flatpak"` keeps `x11`;
4. a `deny` variant: case 2 has no `DISPLAY`, and the report has the
   "will not start" CHECK;
5. a session without `WAYLAND_DISPLAY` (standalone Xwayland as in
   vm-sockets): case 1 gets X11 (fallback);
6. `--check-profile` refuses a hand-edited inconsistent profile.

**VM `vm-electron` (extended):** a `wayland-preferred` run with Xwayland
available and a run with `xwayland disable`:

* element-desktop (`wayland`+`x11`, rewritten), signal-desktop (with a
  user-granted `--socket=x11`, rewritten) and chromium (`wayland`+`x11`)
  with its explicit `--ozone-platform=wayland` test argument removed, so
  the browser must pick Wayland itself. Each window must have
  `shell == "xdg_shell"`, not `xwayland`, in sway's tree, with
  `sandbox_engine org.flatpak`;
* the profile has no `x11`, no Ozone variables or arguments, and there is
  no `DISPLAY` inside.

**VM `vm-landlock` (new, probe-based; listener.py and Xwayland :N running):**

1. an app with network: `host_abstract_unix` and `x11_abstract` are
   unreachable with errno `EPERM`. Negative control:
   `apps.<n>.landlock = "off"` → both reachable;
2. same instance: an abstract server and client pair inside one sandbox
   with network still works;
3. two instances of one app with network: the second cannot reach the
   first's abstract socket (documents the §3.5 behaviour);
4. signals: a host helper sends a pidfd of a host `sleep` over a bound path
   socket. `pidfd_send_signal` gives `EPERM` and the sleeper lives.
   Control with `landlock = "off"`: the sleeper dies. Inside, `kill` of the
   app's own child works;
5. X11 granted + network: `xdpyinfo` works and the dry-run JSON shows
   `scoped: ["signal"]`. Negative control in the probe-hook build: forcing
   the abstract scope makes libxcb fail with `EPERM` (the §3.3 evidence).
   X11 granted without network: works with both scopes;
6. ssh-agent (`ssh-add -l` with `socket=ssh-auth`) and gpg-agent through
   path sockets;
7. fallback: a VM variant with `security.lsm` without `landlock`. Apps
   start, the debug log says "Landlock unavailable", and
   `landlock = "require"` exits 126 with a message.

**Regression (Landlock on by default):** vm-sockets (pulse, pipewire, X11
cookie, a11y), vm-process (signal forwarding, ^C, ^Z/job control, exit
status), vm-sandbox (bwrap under the domain, the D-Bus proxy, the probe
invariants), vm-wayland (security context), vm-electron, vm-strict and
vm-basic, then `nix flake check`. The probe's `PARITY.md` expectations are
updated for the abstract-socket rows.

## 7. Open points

* §3.3 phase 2 (path `DISPLAY`) decides whether X11 apps with network can
  keep abstract scoping.
* `landlock = "auto"` versus `"require"` as the default once the VM matrix
  is green. `auto` is chosen so that older kernels keep working.
* A signal-only domain for the D-Bus proxy.
* Coordination with `feat/spawn-portal`: sub-sandboxes must use the same
  scopes, and portal-mediated signalling must keep working.

## 8. Implementation notes (what changed against the design)

* **Signal test.** §3.6 and §6 planned a pidfd of a host process sent into
  the sandbox, expecting `EPERM`. The kernel refuses that earlier:
  `pidfd_send_signal` requires the target to be in the caller's pid
  namespace or a descendant (`access_pidfd_pidns`), so a host process gives
  `EINVAL` whether or not Landlock is active. With `--unshare-pid` always on,
  a sandbox can neither name nor pidfd-signal a host process. What signal
  scoping adds is protection against processes that are *in* the sandbox's
  pid namespace but outside its domain (`flatpak enter`, `nsenter`, a future
  shared-pid Spawn portal). `vm-landlock` tests exactly that: root joins the
  sandbox's pid namespace with `nsenter -p` and alice's uid; `kill` and
  `pidfd_send_signal` from inside give `EPERM`, and with `landlock = "off"`
  the process dies.
* **Runtime overrides can grant.** §2.4 assumed runtime override files only
  narrow; `runtimeOverrides` files can grant (only Flatpak/Flatseal override
  files are restricted to narrowing). The launcher therefore applies the X11
  policy again after all overrides (`Context::apply_x11_policy`), and writes
  `/.flatpak-info` from that context. The profile itself is still refused
  when it contradicts its policy.
* **The `policy:x11=<mode>` layer** is only recorded when the policy changed
  the context (so the layers of the 2992 `wayland` + `fallback-x11` apps are
  unchanged).
* **Report actions:** `fallback-x11` without `wayland` gets `no-display`
  under `wayland-preferred` too (`CHECK: fallback-x11 without wayland`).
* **Apps that declare Wayland but need X11 (open; review of 03cae71).**
  Flathub's `wayland` + `x11` without `fallback-x11` means "X11 even on
  Wayland", and `wayland-preferred` rewrites exactly that signal. A VM run
  of real nixpkgs apps with matching Flathub IDs found GTK 3/4, Qt 5/6,
  Electron/Chromium and Wine's Wayland driver fine, but Java AWT/Swing
  apps exit (`HeadlessException`) or run headless without a window, and an
  SDL app that selects SDL's x11 driver fails to initialise. Two Flathub
  apps also force an X11-only backend in their own `environment`
  (`GDK_BACKEND=x11`, `ELECTRON_OZONE_PLATFORM_HINT=x11`). None of this is
  visible generically: JVM and SDL closures contain libwayland too, and a
  list of toolkit variables or runtimes would be per-tool knowledge that
  the rule of §0 leaves out. So the default stays, every rewritten app is a
  report `CHECK` (it was a `NOTE`), and README "Known gaps" describes the
  failure and the escape hatch `apps.<name>.x11 = "flatpak"` (or
  `x11 = "flatpak"` globally). Whether the default should be `flatpak`
  with `wayland-preferred` opt-in is an open owner decision.
* **Conditional Wayland (fixed after review).** A context with
  `--socket-if=wayland:<cond>` and `--socket=x11` was treated as x11-only,
  so it kept raw X11 and got Wayland at launch as well; under `deny` the
  report claimed it would not start. A conditional `wayland` grant now
  counts as `wayland` in both policy implementations and both consistency
  checks (the profile writes it as `if:wayland:<cond>` without the bare
  name). With `if:wayland:has-wayland`, the rewritten `fallback-x11` is its
  exact complement.
* **Without Landlock, X11 withheld with the network (fixed after review).**
  The policy alone does not keep a network app off the X server's abstract
  socket (`@/tmp/.X11-unix/X0`; wlroots' Xwayland accepts local clients
  without a cookie). Under `x11 = "deny"` and `shared=network`,
  `landlock = "auto"` now acts as `require` (the launch fails with exit
  126 without Landlock). Reconsidered for older kernels (< 6.12, or
  Landlock not in `lsm=`): kept, because `deny` is an explicit opt-in that
  promises no X11 at all, and without the abstract scope a network app
  can still reach the X server; failing open would break that promise
  silently. (The promise covers the local X server's unix sockets; TCP
  X displays are the documented exception below.) The default `wayland-preferred` is unaffected (it warns), and
  the error names the explicit escape hatch `apps.<name>.landlock = "off"`.
  The rule applies whether or not the host runs an X server: the launcher
  cannot tell reliably (Xwayland may start on demand). Under any policy
  but `flatpak`, a launch that withholds X11 from a network app while `DISPLAY` names a local display
  and no abstract-socket scope applies prints a warning, and the report
  has a `CHECK` for `landlock = "off"`.
* **TCP X displays (documented, review of 9f7f3c5).** A review VM run
  started a second Xwayland with `-listen tcp` and the user's cookie file.
  Every network app under `deny` (and under `wayland-preferred`) could
  open `127.0.0.1:6006`, while `@/tmp/.X11-unix/X6` gave `EPERM`. With
  `--filesystem=home` or `host` the app read the cookie and `xdpyinfo`
  over TCP worked, i.e. full X11 under `deny`; without home access the X
  server refused it. Landlock's TCP rules (ABI 4) are an allow-list of
  ports, so excluding the X11 range would mean listing every other port;
  that is not done. Instead README "Known gaps", the threat model (§4)
  and the option text say so, the manifest has `x11.tcpWithHome` and the
  report a `CHECK` for apps that withhold X11 with the network and
  `home`/`host` access, and `vm-landlock` asserts the behaviour (TCP
  reachable; the cookie decides) so that the docs stay true. Current Xorg
  and Xwayland do not listen on TCP by default.
* **Consistency check parses like Flatpak (review of 9f7f3c5).** Both
  `x11_policy_conflict` implementations matched names as strings, so a
  hand-written profile with `fallback-x11`, `if:fallback-x11:<cond>`,
  `wayland` and `x11` passed: the bare name looked like an unconditional
  `fallback-x11`, but Flatpak's `from_strv` reads a bare name followed by
  `if:` as a conditional grant only. Harmless (the launcher's
  `apply_x11_policy` rewrote it and `/.flatpak-info` came from the
  result), but the check now parses the list with `from_strv` in both
  implementations.
* **[verify] items:** bwrap's set-up under the domain (mounts,
  `pivot_root`, user namespaces) and kernel-generated signals are covered by
  every VM test, which now run with Landlock (6.18 kernel), in particular
  `vm-process` (signal forwarding, job control). Whether Xwayland under
  sway runs without `-auth` was not needed: the tests use a standalone
  Xwayland with a cookie, and Landlock refuses the abstract socket before
  any authentication.
