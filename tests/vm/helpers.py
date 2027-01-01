# SPDX-License-Identifier: GPL-3.0-or-later
# Prelude of every flatnix VM testScript. The Nix side defines CFG_JSON before
# this file is inlined, and the driver provides `machine`.
import configparser
import json
import re
import shlex
from typing import Any

CFG: dict[str, Any] = json.loads(CFG_JSON)
UID: int = CFG["uid"]
HOME: str = CFG["home"]
RUNTIME: str = f"/run/user/{UID}"

# Host variables exported for every sandboxed run. None of them is in the
# allowlist of architecture.md 6.6 (or the test profiles' envPassthrough), so
# each one must be absent inside the sandbox; exporting them makes the
# absence meaningful.
LEAK_ENV: dict[str, str] = {
    "VMTEST_LEAK": "leaked",
    "LD_PRELOAD": "/nonexistent/vmtest-preload.so",
    "LD_LIBRARY_PATH": "/nonexistent/vmtest-lib",
    "LD_AUDIT": "/nonexistent/vmtest-audit.so",
    "SSH_AUTH_SOCK": f"{RUNTIME}/vmtest-ssh-agent",
    "GIO_EXTRA_MODULES": "/nonexistent/vmtest-gio",
    "GTK_MODULES": "vmtest-module",
    "PYTHONPATH": "/nonexistent/vmtest-pythonpath",
    "NIX_PATH": "nixpkgs=/nonexistent/vmtest",
    "GDK_BACKEND": "x11",
    "XAUTHORITY": f"{HOME}/.Xauthority-vmtest",
    "DISPLAY": ":97",
    # interpreter / loader / toolkit hooks a bash wrapper, glibc, GTK, Qt or
    # GStreamer inside the sandbox would honour. BASH_ENV and ENV point at a
    # file that sets VMTEST_BASH_ENV_RAN (the host control run proves the hook
    # fires; the variable must then be absent inside).
    "BASH_ENV": CFG["bashEnv"],
    "ENV": CFG["bashEnv"],
    "GCONV_PATH": "/nonexistent/vmtest-gconv",
    "GTK_PATH": "/nonexistent/vmtest-gtk",
    "GST_PLUGIN_PATH": "/nonexistent/vmtest-gst",
    "QT_PLUGIN_PATH": "/nonexistent/vmtest-qt",
    "MALLOC_PERTURB_": "0",
    "MALLOC_CHECK_": "0",
    # Flatpak unsets TMPDIR; an existing directory, so host-side tools work
    "TMPDIR": "/tmp/vmtest-tmpdir",
}
# Entries of PATH / XDG_DATA_DIRS / XDG_CONFIG_DIRS that would mean a host
# value leaked (the launcher builds these from the profile, architecture.md
# 6.6 step 2).
HOST_SEARCH_PREFIXES: tuple[str, ...] = (
    "/run/current-system",
    "/run/booted-system",
    "/etc/profiles",
    "/nix/var/nix/profiles",
    f"{HOME}/.nix-profile",
    f"{HOME}/.local",
    "/run/wrappers",
    "/usr/local",
    "/var/lib/flatpak",
)
LEAK_ENV_SH: str = " ".join(f"{k}={shlex.quote(v)}" for k, v in LEAK_ENV.items())

# Every variable the launcher may set (architecture.md §6.6 steps 1, 2, 4, 5),
# plus what a POSIX shell adds on its own (PWD SHLVL _ OLDPWD). Checked on the
# probe's environment (the probe is a static binary behind a bash exec, so no
# interpreter adds variables of its own).
ENV_ALLOWED: set[str] = set(
    """
    HOME USER LOGNAME USERNAME REAL_NAME HOSTNAME EMAIL_ADDRESS TERM COLORTERM LANG LANGUAGE
    GDMSESSION XDG_CURRENT_DESKTOP XDG_SESSION_DESKTOP XDG_SESSION_TYPE XDG_SESSION_CLASS
    DESKTOP_SESSION XDG_SEAT XDG_VTNR TZ DISPLAY WAYLAND_DISPLAY
    GTK_THEME GTK_IM_MODULE QT_IM_MODULE QT_IM_MODULES XMODIFIERS SDL_IM_MODULE GDK_SCALE
    GDK_DPI_SCALE QT_SCALE_FACTOR QT_SCREEN_SCALE_FACTORS QT_AUTO_SCREEN_SCALE_FACTOR
    QT_ENABLE_HIGHDPI_SCALING QT_QPA_PLATFORM QT_QPA_PLATFORMTHEME
    QT_WAYLAND_DISABLE_WINDOWDECORATION QT_STYLE_OVERRIDE XCURSOR_THEME XCURSOR_SIZE XCURSOR_PATH
    MOZ_ENABLE_WAYLAND NIXOS_OZONE_WL ELECTRON_OZONE_PLATFORM_HINT SDL_VIDEODRIVER
    _JAVA_AWT_WM_NONREPARENTING GTK_USE_PORTAL NO_AT_BRIDGE ACCESSIBILITY_ENABLED
    QT_LINUX_ACCESSIBILITY_ALWAYS_ON DRI_PRIME __NV_PRIME_RENDER_OFFLOAD
    __NV_PRIME_RENDER_OFFLOAD_PROVIDER __GLX_VENDOR_LIBRARY_NAME __VK_LAYER_NV_optimus
    LIBVA_DRIVER_NAME VDPAU_DRIVER MESA_LOADER_DRIVER_OVERRIDE LOCALE_ARCHIVE
    XDG_ACTIVATION_TOKEN DESKTOP_STARTUP_ID GIO_LAUNCHED_DESKTOP_FILE GIO_LAUNCHED_DESKTOP_FILE_PID
    http_proxy https_proxy ftp_proxy no_proxy all_proxy
    HTTP_PROXY HTTPS_PROXY FTP_PROXY NO_PROXY ALL_PROXY
    PATH XDG_CONFIG_DIRS XDG_DATA_DIRS SHELL
    FLATPAK_ID PS1 FLATPAK_SANDBOX_DIR XDG_DATA_HOME XDG_CONFIG_HOME XDG_CACHE_HOME XDG_STATE_HOME
    HOST_XDG_DATA_HOME HOST_XDG_CONFIG_HOME HOST_XDG_CACHE_HOME HOST_XDG_STATE_HOME container
    XDG_RUNTIME_DIR XAUTHORITY PULSE_SERVER PULSE_CLIENTCONFIG SSH_AUTH_SOCK PCSCLITE_CSOCK_NAME
    DBUS_SESSION_BUS_ADDRESS DBUS_SYSTEM_BUS_ADDRESS AT_SPI_BUS_ADDRESS FONTCONFIG_FILE
    PWD OLDPWD SHLVL _
    """.split()
)

# Flatpak 1.18.6's verdicts for a profile without devel/multiarch, from the
# Flatpak probe captures (tests/probe/reference/flatpak-*.json): probe key ->
# errno the filter returns. Every listed
# call must be blocked with exactly that errno. bpf, io_uring_setup,
# userfaultfd and socket(AF_NETLINK) are *not* filtered by Flatpak
# (io_uring_setup is ENOSYS with hardening.ioUring = "deny").
FLATPAK_BLOCKED: dict[str, str] = {
    "unshare_newuser": "EPERM",
    "unshare_newuser_newnet": "EPERM",
    "clone_newuser": "EPERM",
    "clone3": "ENOSYS",
    "ioctl_tiocsti": "EPERM",
    "ioctl_tiocsti_highbits": "EPERM",
    "ioctl_tioclinux": "EPERM",
    "socket_af_packet": "EAFNOSUPPORT",
    "ptrace_traceme": "EPERM",
    "personality_addr_no_randomize": "EPERM",
    "personality_linux32": "EPERM",
    "perf_event_open": "EPERM",
    "keyctl": "EPERM",
    "add_key": "EPERM",
    "request_key": "EPERM",
    "mount": "EPERM",
    "umount2": "EPERM",
    "chroot": "EPERM",
    "setns": "EPERM",
    "open_tree": "ENOSYS",
    "move_mount": "ENOSYS",
    "fsopen": "ENOSYS",
    "mount_setattr": "ENOSYS",
    "modify_ldt": "EPERM",
    "move_pages": "EPERM",
    "get_mempolicy": "EPERM",
    "mbind": "EPERM",
    "uselib": "EPERM",
}
# Allowed with `--allow=devel` (Flatpak skips these rules), never asserted then.
DEVEL_ONLY: set[str] = {
    "ptrace_traceme",
    "personality_addr_no_randomize",
    "personality_linux32",
    "perf_event_open",
}

# /dev for `devices=dri` (Flatpak: --dev /dev plus the dri nodes).
DEV_STD: set[str] = {
    "core",
    "fd",
    "full",
    "null",
    "ptmx",
    "pts",
    "random",
    "shm",
    "stderr",
    "stdin",
    "stdout",
    "tty",
    "urandom",
    "zero",
}
DEV_DRI: set[str] = {"dri", "udmabuf", "ntsync"}

# Host sockets no test profile grants (probe "sockets" keys).
FORBIDDEN_SOCKETS: tuple[str, ...] = (
    "pulseaudio",
    "pipewire",
    "pipewire_manager",
    "x11",
    "x11_abstract",
    "system_bus",
    "nix_daemon",
    "systemd_user_private",
    "systemd_private",
    "docker",
    "podman_user",
    "gpg_agent",
    "at_spi",
)
# Host sockets the probe has no key for, each with the [Context] socket that
# would grant it: the checker connect()s to them (checker_cmd), and
# start_host_socket_standins() puts listeners there, so that a sandbox's
# failure to connect means something. The ssh-agent one is LEAK_ENV's
# SSH_AUTH_SOCK, the path the launcher would bind for ssh-auth.
FORBIDDEN_HOST_SOCKETS: dict[str, str] = {
    "/run/pcscd/pcscd.comm": "pcsc",
    "/run/cups/cups.sock": "cups",
    f"{RUNTIME}/vmtest-ssh-agent": "ssh-auth",
}


def sh(cmd: str) -> str:
    return machine.succeed(cmd)


def as_alice(cmd: str) -> str:
    """Host command line that runs the shell command line `cmd` as the test
    user, in the user session environment (runtime dir, bus, wayland)."""
    return f"{CFG['asAlice']} {shlex.quote(cmd)}"


def alice(cmd: str) -> str:
    return machine.succeed(as_alice(cmd))


def alice_run(cmd: str, err_file: str) -> str:
    """Run `cmd` as alice with stderr to `err_file`; on failure the error
    includes the stderr (flatnix-run's own diagnostics, exit 125-127)."""
    status, out = machine.execute(as_alice(f"{cmd} 2>{err_file}"))
    if status != 0:
        err = machine.execute(f"cat {err_file}")[1]
        raise AssertionError(
            f"`{cmd}` exited {status}\nstdout:\n{out[-4000:]}\nstderr:\n{err[-4000:]}"
        )
    return out


# Time limit of one bounded launch (alice_launch), in seconds: far above a
# launch on a busy CI runner (a few seconds), far below the test's global
# timeout.
LAUNCH_TIMEOUT = 120


def alice_launch(cmd: str, tag: str, timeout: int = LAUNCH_TIMEOUT) -> tuple[int, str, str]:
    """Run `cmd` as alice with a time limit; return (status, stdout, stderr).

    stdout and stderr go to /tmp/<tag>.out and /tmp/<tag>.err, stdin is
    /dev/null. A launch that hangs (a compositor or bus that never answers,
    a lock that is never released) fails after `timeout` s with the state
    and kernel stack of each of its processes, instead of blocking the test
    until its global timeout: the driver's own command timeout cannot end
    it (bounded.py)."""
    out_f, err_f, rep_f = f"/tmp/{tag}.out", f"/tmp/{tag}.err", f"/tmp/{tag}.bounded"
    inner = f"{{ {cmd}\n}} >{out_f} 2>{err_f}"
    # no output of an earlier run with the same tag may pass for this one's
    machine.execute(f"rm -f {out_f} {err_f} {rep_f}")
    status, _ = machine.execute(f"{CFG['bounded']} {timeout} {rep_f} -- {as_alice(inner)}")
    out = machine.execute(f"cat {out_f}")[1]
    err = machine.execute(f"cat {err_f}")[1]
    report = machine.execute(f"cat {rep_f}")[1] if status == 124 else ""
    if "bounded: timed out" in report:
        raise AssertionError(
            f"`{cmd}` did not finish within {timeout} s and was killed\n"
            f"stdout:\n{out[-2000:]}\nstderr:\n{err[-4000:]}\n{report[-8000:]}"
        )
    return status, out, err


def alice_launch_ok(cmd: str, tag: str, timeout: int = LAUNCH_TIMEOUT) -> tuple[str, str]:
    """alice_launch that must succeed; return (stdout, stderr)."""
    status, out, err = alice_launch(cmd, tag, timeout)
    if status != 0:
        # what runuser, the session wrapper and bounded.py itself wrote
        # (the command's own output is in stdout and stderr)
        wrapper = machine.execute(f"cat /tmp/{tag}.bounded")[1]
        raise AssertionError(
            f"`{cmd}` exited {status}\nstdout:\n{out[-4000:]}\nstderr:\n{err[-4000:]}\n"
            f"outside the command:\n{wrapper[-4000:]}"
        )
    return out, err


def read_json(path: str) -> Any:
    return json.loads(sh(f"cat {shlex.quote(path)}"))


class _KeyFile(configparser.ConfigParser):
    def optionxform(self, optionstr: str) -> str:
        return optionstr


def parse_keyfile(text: str) -> dict[str, dict[str, str]]:
    cp = _KeyFile(interpolation=None, strict=False, delimiters=("=",))
    cp.read_string(text)
    return {s: dict(cp[s]) for s in cp.sections()}


def klist(v: str | None) -> list[str]:
    return [x for x in (v or "").split(";") if x != ""]


def check(cond: bool, msg: str) -> None:
    if not cond:
        raise AssertionError(msg)


def wait_for(fn: Any, timeout: float = 30, interval: float = 0.5) -> Any:
    """Poll `fn()` every `interval` s until it returns something truthy or
    `timeout` seconds pass; return the last value (falsy on a timeout), so
    that the caller reports what it saw. For conditions read in the test
    script itself (a parsed `swaymsg -t get_tree`, a process list); a shell
    condition is `machine.wait_until_succeeds`. tests/vm/README.md, "Waits,
    not sleeps"."""
    import time

    deadline = time.monotonic() + timeout
    while True:
        got = fn()
        if got or time.monotonic() >= deadline:
            return got
        time.sleep(interval)  # sleep-ok: the poll interval of wait_for


def wait_gone(fn: Any, timeout: float = 30) -> list[Any]:
    """Poll `fn()` (what is left: processes, records) every 0.5 s until it
    returns an empty list or `timeout` seconds pass; return the last list, so
    that the caller reports it (soft or check). On a timeout the host's
    process table is logged too."""
    import time

    deadline = time.monotonic() + timeout
    while True:
        left = fn()
        if not left or time.monotonic() >= deadline:
            break
        time.sleep(0.5)  # sleep-ok: the poll interval of wait_gone
    if left:
        ps = machine.execute("ps -eo pid,ppid,user,stat,etimes,args --forest")[1]
        machine.log(f"wait_gone: still there after {timeout} s: {left}\nprocess table:\n{ps}")
    return left


def unlocked(path: str, missing_ok: bool = False) -> str:
    """Shell condition: no process holds a POSIX lock on `path` (hostcheck
    `locked`, run as root). It is false, not true, when hostcheck fails (an
    unreadable path): a negated `hostcheck locked P | grep -qx locked`
    passed on any error. With `missing_ok`, a path that does not exist
    counts as unlocked (nothing created it, or it went away)."""
    q = shlex.quote(path)
    cond = f'out=$({CFG["hostcheck"]} locked {q}) && test "$out" = unlocked'
    return f"test ! -e {q} || {{ {cond}; }}" if missing_ok else cond


def no_process(pgrep_args: str) -> str:
    """Shell condition: `pgrep PGREP_ARGS` matches no process. pgrep exits 1
    for no match and 2 or 3 on an error (a bad pattern or option), which a
    bare `! pgrep` would count as no match. (`||` keeps the status: the
    driver runs a command under `set -e`.)"""
    return f"rc=0; pgrep {pgrep_args} >/dev/null || rc=$?; test $rc -eq 1"


def no_match(cmd: str, pattern: str, fixed: bool = False) -> str:
    """Shell condition: `cmd` succeeds and no line of its output matches the
    grep pattern `pattern` (a fixed string with `fixed`). A negated `cmd |
    grep -q x` is true on any error of `cmd`; and under the driver's
    pipefail, a match early in a long output would make `cmd` die of
    SIGPIPE, a pipeline failure that `!` turns into a pass. So the output is
    read whole first, then searched."""
    flags = "-qF" if fixed else "-q"
    return f'out=$({cmd}) && ! grep {flags} -e {shlex.quote(pattern)} <<<"$out"'


def unit_stopped(unit: str, transient: bool = False) -> str:
    """Shell condition (to run as the user, through as_alice): the user unit
    `unit` is inactive or failed. A negated `systemctl --user is-active U`
    is also true when systemctl cannot reach the manager, and is-active
    exits non-zero for a stopped unit, so the state it prints decides.
    is-active also says "inactive" for a unit that does not exist (a
    misspelled name), so the unit must be loaded as well. A transient unit
    (systemd-run) that exited cleanly is unloaded at once: `transient=True`
    takes LoadState=not-found too, and the caller must have seen the unit
    run."""
    q = shlex.quote(unit)
    loads = "loaded" + (" not-found" if transient else "")
    return (
        f"s=$(systemctl --user is-active {q}) || :; "
        f"l=$(systemctl --user show -P LoadState {q}) || :; "
        '{ test "$s" = inactive || test "$s" = failed; } && '
        f'case " {loads} " in *" $l "*) test -n "$l" ;; *) false ;; esac'
    )


def report_entries(text: str) -> list[str]:
    """report.txt with each logical line on one line: a line indented by 2,
    6 or 8+ columns (a wrapped continuation, or a group's CHECK/NOTE line)
    joins the line above it with one space (lib/tests/report-entries.awk)."""
    out: list[str] = []
    for ln in text.splitlines():
        ind = len(ln) - len(ln.lstrip(" "))
        if out and ln.strip() and (ind in (2, 6) or ind >= 8):
            out[-1] += " " + ln.strip()
        else:
            out.append(ln)
    return out


def wrapper_script(bin_path: str) -> tuple[str, str, str]:
    """Parse a wrapped bin/ entry: (flatnix-run path, profile path, original program)."""
    text = sh(f"cat {shlex.quote(bin_path)}")
    m = re.search(
        r"exec\s+'?(\S+?/flatnix-run)'?\s.*--profile[ =]'?([^'\s]+)'?.*\s--\s+'?([^'\s]+)'?", text
    )
    check(m is not None, f"{bin_path} is not a flatnix wrapper script:\n{text}")
    assert m is not None
    return m.group(1), m.group(2), m.group(3)


def store_root(p: str) -> str:
    return "/".join(p.split("/")[:4])


def realpath_root(p: str) -> str | None:
    """Store root of realpath(p) on the VM, or None (missing / not in the store)."""
    out = sh(f"{CFG['hostcheck']} store-roots {shlex.quote(p)}").split()
    return out[0] if out else None


# ---------------------------------------------------------------- store bound


def expected_host_roots() -> set[str]:
    """Host closure roots computed independently of the module under test
    (architecture.md §6.4): store roots of the host paths the launcher exposes."""
    roots = set(
        sh(
            f"{CFG['hostcheck']} chain-roots /run/opengl-driver /run/opengl-driver-32 "
            "/etc/fonts /etc/asound.conf /etc/alsa /etc/alsa/conf.d"
        ).split()
    )
    # every hop of the chain counts (host.json keys environment.etc.*.source,
    # the launcher realpath()s further), except the /etc/static tree itself
    return roots - forbidden_store_roots()


def host_closures() -> set[str]:
    """Closures of the host roots. The roots listed in /etc/flatnix/host.json
    (written by the module under test) must be a subset of the independently
    computed roots, and each closure file must equal `nix-store -qR root`."""
    out: set[str] = set()
    # security.flatnix.extraHostClosureRoots (taken from the node config)
    extra = set(CFG.get("extraHostClosureRoots", []))
    roots = expected_host_roots() | extra
    if machine.execute("test -e /etc/flatnix/host.json")[0] == 0:
        idx = read_json("/etc/flatnix/host.json")
        listed = set(idx.get("closures", {}))
        check(
            listed <= roots,
            "host.json lists roots that are neither host paths of §6.4 nor "
            f"extraHostClosureRoots: {sorted(listed - roots)}",
        )
        check(
            extra <= listed,
            f"extraHostClosureRoots missing from host.json: {sorted(extra - listed)}",
        )
        for root, spfile in idx.get("closures", {}).items():
            got = set(sh(f"cat {shlex.quote(spfile)}").split())
            want = set(sh(f"nix-store -qR {root}").split())
            check(
                got == want,
                f"host.json closure of {root} differs from nix-store -qR: "
                f"+{sorted(got - want)[:5]} -{sorted(want - got)[:5]}",
            )
    for r in roots:
        out |= set(sh(f"nix-store -qR {r}").split())
    return out


def forbidden_store_roots() -> set[str]:
    """Profile roots and the /etc tree: their symlink farms list every
    installed package (or all of /etc), and §6.4 binds only the farms'
    symlink *targets*."""
    out: set[str] = set()
    for p in (
        "/run/current-system",
        "/run/current-system/sw",
        f"/etc/profiles/per-user/{CFG['user']}",
        "/nix/var/nix/profiles/default",
        "/etc/static",
    ):
        r = realpath_root(p)
        if r:
            out.add(r)
    return out


def font_link_ok(dst: str, target: str) -> bool:
    """[+] A link of a wrapper package that a profile's font farm leads
    through (launcher/src/run/host.rs `wrapper_links`): the same link on the
    host, at a store root or its share, share/fonts or below."""
    r = store_root(dst)
    if not r or not re.fullmatch(r"(/share(/fonts(/.*)?)?)?", dst[len(r) :]):
        return False
    return sh(f"readlink {shlex.quote(dst)} || true").strip() == target


def allowed_store_paths(profile: dict[str, Any]) -> set[str]:
    """Upper bound of what the launcher may mount under /nix/store for `profile`
    (architecture.md 6.3 A, 6.4): the group closure, the host closures of
    GPU/fonts/alsa, the store roots of the icon-farm symlink targets (not the
    farms themselves), the LOCALE_ARCHIVE store root."""
    allowed = set(sh(f"cat {shlex.quote(profile['storeClosure'])}").split())
    allowed |= host_closures()
    # The user's Nix profiles are not walked (tests/probe/PARITY.md F1):
    # their packages must not show up under /nix/store; only their icon
    # themes are mounted, at /run/host/profile-share/<n>/icons/<theme>
    # (check_bwrap_argv).
    allowed |= set(
        sh(
            f"{CFG['hostcheck']} icon-roots /run/current-system/sw/share/icons "
            "/run/current-system/sw/share/pixmaps "
            f"{HOME}/.local/share/icons {HOME}/.icons"
        ).split()
    )
    # [+] Font farms of the user's profiles (launcher/src/run/fonts.rs): the
    # font packages they link to are bound (their share/fonts), never the
    # profile itself, which is mounted at /run/host/profile-fonts/<n>
    for prof in (
        f"/etc/profiles/per-user/{CFG['user']}",
        f"{HOME}/.nix-profile",
        f"{HOME}/.local/state/nix/profile",
    ):
        own = realpath_root(prof)
        roots = set(
            sh(f"{CFG['hostcheck']} icon-roots {shlex.quote(prof + '/share/fonts')}").split()
        )
        allowed |= roots - {own}
    # The launcher binds realpath(LOCALE_ARCHIVE); alice's value is usually
    # /run/current-system/sw/lib/locale/locale-archive (not a store path).
    la = alice("printenv LOCALE_ARCHIVE || true").strip()
    if la:
        r = realpath_root(la)
        if r:
            allowed.add(r)
    # Profile roots are never acceptable, even if a closure drags one in.
    return allowed - forbidden_store_roots()


# ---------------------------------------------------------------- bwrap argv

# Number of arguments of every bwrap 0.13 option.
BWRAP_ARGC: dict[str, int] = {
    **dict.fromkeys(
        "--unshare-user --unshare-user-try --unshare-ipc --unshare-pid --unshare-net --unshare-uts "
        "--unshare-cgroup --unshare-cgroup-try --unshare-all --share-net --die-with-parent "
        "--as-pid-1 "
        "--new-session --clearenv --disable-userns --assert-userns-disabled --level-prefix".split(),
        0,
    ),
    **dict.fromkeys(
        "--args --argv0 --userns --userns2 --pidns --uid --gid --hostname --chdir --unsetenv "
        "--lock-file --sync-fd --remount-ro --exec-label --file-label --proc --dev --tmpfs "
        "--mqueue --dir --seccomp --add-seccomp-fd --info-fd --json-status-fd --block-fd "
        "--userns-block-fd --cap-add --cap-drop "
        "--perms --size --overlay-src --tmp-overlay --ro-overlay".split(),
        1,
    ),
    **dict.fromkeys(
        "--setenv --bind --bind-try --dev-bind --dev-bind-try --ro-bind --ro-bind-try --bind-fd "
        "--ro-bind-fd --file --bind-data --ro-bind-data --symlink --chmod".split(),
        2,
    ),
    "--overlay": 3,
}
BIND_OPTS: set[str] = {
    "--bind",
    "--bind-try",
    "--dev-bind",
    "--dev-bind-try",
    "--ro-bind",
    "--ro-bind-try",
    "--bind-fd",
    "--ro-bind-fd",
}
# FHS mode: top-level entries of the root that may be bound at "/<name>"
# (launcher/src/run/fhs.rs TOP_LEVEL).
FHS_TOP_LEVEL: set[str] = {f"/{n}" for n in "bin lib lib32 lib64 libexec opt sbin usr".split()}
# Destinations that would expose the host system or the whole store.
# ($HOME and /home are legitimate destinations: filesystems=home/host.)
FORBIDDEN_DST_EXACT: set[str] = {
    "/",
    "/nix",
    "/nix/store",
    "/run",
    "/etc",
    "/usr",
    "/run/user",
    RUNTIME,
}
FORBIDDEN_DST_PREFIX: tuple[str, ...] = (
    "/nix/var",
    "/run/current-system",
    "/run/wrappers",
    "/etc/static",
    "/run/booted-system",
)


def parse_bwrap_argv(argv: list[str]) -> tuple[list[tuple[str, list[str]]], list[str]]:
    """Split a bwrap argv (without argv[0]) into (option, args) pairs and the
    command after `--`. Unknown options are an error."""
    ops: list[tuple[str, list[str]]] = []
    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "--":
            return ops, argv[i + 1 :]
        check(a in BWRAP_ARGC, f"unknown bwrap option or stray argument {a!r} at {i}")
        n = BWRAP_ARGC[a]
        check(i + n < len(argv), f"{a} lacks its {n} argument(s)")
        ops.append((a, argv[i + 1 : i + 1 + n]))
        i += 1 + n
    raise AssertionError("bwrap argv has no `--`")


def under(p: str, root: str) -> bool:
    return p == root or p.startswith(root.rstrip("/") + "/")


# --dev-bind(-try) destinations and the [Context] entry that allows each
# (launcher/src/run/base.rs, flatpak-run.c flatpak_run_add_environment_args).
DEV_BIND_RULES: tuple[tuple[str, str | None], ...] = (
    (r"/dev/ntsync", None),
    (r"/dev/(dri|udmabuf|mali\d*|umplock|nvidia[a-z0-9-]*|kfd)", "devices:dri"),
    (r"/dev/bus/usb", "devices:usb"),
    (r"/dev/input", "devices:input"),
    (r"/dev/kvm", "devices:kvm"),
    (r"/dev/snd", "sockets:pulseaudio"),
)
RO_BIND_OPTS: set[str] = {"--ro-bind", "--ro-bind-try", "--ro-bind-fd"}


def check_bwrap_argv(
    argv: list[str],
    app_id: str,
    allowed: set[str],
    file_roots: set[str],
    farm_roots: set[str],
    context: dict[str, Any],
    fhs: dict[str, Any] | None = None,
    io_uring: str | None = None,
) -> None:
    """Invariants I3-I6 on a --print-bwrap-args argv (without argv[0]).
    `allowed`: store paths that may be identity-bound; `file_roots`: roots of
    host files bound at other destinations by content (CA bundles, zoneinfo,
    fonts); `farm_roots`: roots of icon farms (only under /run/host/*/icons);
    `context`: the profile's permissions.context (devices, sockets); `fhs`:
    the profile's `fhs` section. In FHS mode (architecture.md 6.14) the root's
    top-level entries are bound read-only at /usr, /lib*, ... and each
    fhs.glibcEtc directory gets a read-only tmpfs with the two ld.so links:
    the only mounts onto store subpaths; each fhs.launcherInits path (a
    bubblewrap script outside the closure) is a link to its launcher's init
    (in the closure). `io_uring`: the profile's
    options.ioUring."""
    rootfs = (fhs or {}).get("rootfs")
    glibc_etc = set((fhs or {}).get("glibcEtc") or []) if rootfs else set()
    fhs_links = {f"{g}/ld.so.conf": "/etc/ld.so.conf" for g in glibc_etc} | {
        f"{g}/ld.so.cache": "/etc/ld.so.cache" for g in glibc_etc
    }
    # fhs.launcherInits: the path of a bubblewrap script of the package
    # (outside the closure) as a link to its launcher's init (in it)
    launcher_links = {
        script: init
        for script, init in ((fhs or {}).get("launcherInits") or {}).items()
        if rootfs and store_root(script) not in allowed and store_root(init) in allowed
    }
    granted = {f"devices:{d}" for d in context.get("devices", [])} | {
        f"sockets:{x}" for x in context.get("sockets", [])
    }
    ops, cmd = parse_bwrap_argv(argv)
    check(cmd != [], "no command after --")
    names = [o for o, _ in ops]
    # Flatpak's filter through --seccomp; only with options.ioUring = "deny"
    # (docs/security-tradeoffs.md 1.5) it and the stacked filter through two
    # --add-seccomp-fd (bwrap refuses the two options together)
    sec = [o for o in names if o in ("--seccomp", "--add-seccomp-fd")]
    want = ["--add-seccomp-fd", "--add-seccomp-fd"] if io_uring == "deny" else ["--seccomp"]
    check(sec == want, f"seccomp options {sec}, expected {want} for ioUring {io_uring} (I4)")
    check(
        "--unshare-user" in names and "--disable-userns" in names,
        "no --unshare-user --disable-userns (I4)",
    )
    check("--unshare-pid" in names, "no --unshare-pid")
    check("--info-fd" in names, "no --info-fd")
    check(names.count("--lock-file") >= 2, "instance and per-app .ref not locked (I6)")
    # /.flatpak-info: --perms 0600 --file <fd> then --ro-bind-data <fd> (I3)
    placed = any(
        ops[k] == ("--perms", ["0600"])
        and ops[k + 1][0] == "--file"
        and ops[k + 1][1][1] == "/.flatpak-info"
        and ops[k + 2][0] == "--ro-bind-data"
        and ops[k + 2][1][1] == "/.flatpak-info"
        for k in range(len(ops) - 2)
    )
    check(placed, "/.flatpak-info not placed with --perms 0600 --file + --ro-bind-data (I3)")
    check(
        all(
            o in ("--perms", "--file", "--ro-bind-data", "--bind-data")
            for o, a in ops
            if a and a[-1] == "/.flatpak-info"
        ),
        "/.flatpak-info mounted by another option",
    )
    # --remount-ro / is the last mount operation: only --setenv follows (§6.3 O, P)
    ro = [k for k, (o, a) in enumerate(ops) if o == "--remount-ro" and a == ["/"]]
    check(ro != [], "no --remount-ro / (readOnlyRoot)")
    tail = {o for o, _ in ops[ro[-1] + 1 :]}
    check(
        tail <= {"--setenv", "--unsetenv"},
        f"options after --remount-ro / (§6.3 O before P): {sorted(tail)}",
    )
    envs = {a[0]: a[1] for o, a in ops if o == "--setenv"}
    check(envs.get("FLATPAK_ID") == app_id, f"FLATPAK_ID={envs.get('FLATPAK_ID')} != {app_id}")
    check(envs.get("container") == "flatpak", f"container={envs.get('container')}")
    for k in LEAK_ENV:
        if k == "QT_PLUGIN_PATH" and k in envs:
            # host theming: only the sandbox's own Qt plugin directories
            check(
                all(re.fullmatch(r"/run/host/qt-plugins/\d+", d) for d in envs[k].split(":")),
                f"QT_PLUGIN_PATH={envs[k]} in the sandbox env",
            )
        elif k not in ("DISPLAY", "SSH_AUTH_SOCK", "XAUTHORITY"):
            check(k not in envs, f"{k} set in the sandbox env")
    # tmpfs that hide host subtrees (e.g. /run/host/root/nix over a / export)
    tmpfs = [(k, a[0]) for k, (o, a) in enumerate(ops) if o == "--tmpfs"]
    n_store = 0
    for k, (o, a) in enumerate(ops):
        if o not in BIND_OPTS:
            continue
        src, dst = a
        where = f"{o} {src} {dst}"
        # device nodes only as Flatpak grants them
        if o.startswith("--dev-bind"):
            if "devices:all" in granted and src == dst == "/dev":
                pass
            else:
                rule = next(
                    (need for rx, need in DEV_BIND_RULES if re.fullmatch(rx, dst)), "no-rule"
                )
                check(
                    src == dst and rule != "no-rule" and (rule is None or rule in granted),
                    f"device bind not granted by the profile: {where}",
                )
        # nothing from the store is ever writable
        if src.startswith("/nix/store/") or under(dst, "/nix"):
            check(o in RO_BIND_OPTS, f"writable bind of a store path: {where} (I5)")
        fhs_top = (
            rootfs is not None and o == "--ro-bind" and dst in FHS_TOP_LEVEL and src == rootfs + dst
        )
        check(
            dst not in FORBIDDEN_DST_EXACT
            or (dst == RUNTIME and src.endswith("/xdg-run"))
            or fhs_top,
            f"forbidden destination: {where} (I4/I5)",
        )
        check(
            not any(under(dst, p) for p in FORBIDDEN_DST_PREFIX),
            f"forbidden destination: {where} (I5)",
        )
        check(
            not any(under(src, p) for p in FORBIDDEN_DST_PREFIX), f"forbidden source: {where} (I5)"
        )
        # proxy dir, instance dir (I3): never writable, never exported elsewhere
        check(
            ".dbus-proxy" not in src and ".dbus-proxy" not in dst,
            f"proxy dir exposed: {where} (I3)",
        )
        check(
            not under(dst, f"{RUNTIME}/.flatpak"),
            f"instance dir exposed at its host path: {where} (I3)",
        )
        # the rest of the runtime-directory guard (export_guard): the Spawn
        # instance records (.flatnix) and flatpak-session-helper's directory,
        # of which only its monitor directory and p11-kit socket go in,
        # read-only, at Flatpak's places
        for g in (".flatnix", ".flatpak-helper"):
            gp = f"{RUNTIME}/{g}"
            helper_ok = o == "--ro-bind" and (
                (src == f"{gp}/monitor" and dst == "/run/host/monitor")
                or (
                    re.fullmatch(rf"{re.escape(gp)}/pkcs11-flatpak-\d+", src) is not None
                    and dst == "/run/flatpak/p11-kit/pkcs11"
                )
            )
            check(
                not (under(src, gp) or under(dst, gp)) or (g == ".flatpak-helper" and helper_ok),
                f"runtime-directory guard {gp} exposed: {where}",
            )
        inst = re.fullmatch(rf"{re.escape(RUNTIME)}/\.flatpak/(\d+|\{{instance-id\}})", src)
        if inst or under(dst, "/run/flatpak/.flatpak"):
            check(o == "--ro-bind", f"instance dir must be --ro-bind: {where} (§6.3 D)")
        # [+] without flatpak-session-helper: the launcher's copy of resolv.conf
        monitor = (
            o == "--ro-bind"
            and dst == "/run/host/monitor"
            and re.fullmatch(
                rf"{re.escape(RUNTIME)}/\.flatpak/(\d+|\{{instance-id\}})-private/monitor", src
            )
        )
        if under(src, f"{RUNTIME}/.flatpak") and not inst and not monitor:
            ok = re.fullmatch(
                rf"{re.escape(RUNTIME)}/\.flatpak/{re.escape(app_id)}/(xdg-run|tmp|\.ref)", src
            )
            check(ok is not None, f"unexpected bind from {RUNTIME}/.flatpak: {where}")
        # whole-tree sources: only with a tmpfs over their /nix afterwards
        if src in ("/", "/nix"):
            cover = dst.rstrip("/") + ("/nix" if src == "/" else "/store")
            check(
                any(j > k and t == cover for j, t in tmpfs),
                f"{where} without a later --tmpfs {cover} (I5)",
            )
        check(
            src != "/nix/store" and not src.startswith("/nix/var"),
            f"store/state tree bound: {where} (I5)",
        )
        # store paths
        if under(dst, "/nix"):
            check(src == dst, f"bind into /nix from elsewhere: {where} (I5)")
            check(
                dst.startswith("/nix/store/") and store_root(dst) in allowed,
                f"store path outside the closure bound: {where} (I5)",
            )
            n_store += 1
        elif src.startswith("/nix/store/"):
            r = store_root(src)
            theme = re.fullmatch(r"/run/host/profile-share/\d+/icons/([^/]+)", dst)
            # [+] a profile's font directory (launcher/src/run/fonts.rs): its
            # share/fonts only, never the rest of the profile
            profile_fonts = re.fullmatch(r"/run/host/profile-fonts/\d+", dst)
            # host theming (architecture.md 6.13): one theme directory, one
            # configuration file or directory entry resolved into the store
            host_theme = re.fullmatch(
                r"/run/host/(share|user-share|user-home-share|profile-share/\d+)/(themes|icons|Kvantum|color-schemes)/[^/]+"
                r"|/run/host/user-config/[^/]+",
                dst,
            ) or re.fullmatch(
                rf"{re.escape(HOME)}/\.var/app/{re.escape(app_id)}/config/"
                r"(gtk-3\.0|gtk-4\.0|qt5ct|qt6ct|Kvantum)(/.+)?",
                dst,
            )
            if profile_fonts is not None:
                check(src == f"{r}/share/fonts", f"profile font bind is not a share/fonts: {where}")
            elif host_theme is not None and theme is None:
                check(r not in farm_roots, f"host theming bind of a profile: {where}")
            elif theme is not None:
                # an icon theme of the user's profile: one theme directory of
                # one package, never hicolor (app icons) or a profile root
                check(
                    src == f"{r}/share/icons/{theme.group(1)}"
                    and theme.group(1) not in ("hicolor", "locolor")
                    and r not in farm_roots,
                    f"profile icon bind is not a single theme: {where}",
                )
            elif r in farm_roots:
                check(
                    re.fullmatch(r"/run/host/(share|user-share|profile-share/\d+)/icons", dst)
                    is not None,
                    f"profile farm bound outside /run/host/*/icons: {where}",
                )
            else:
                check(
                    r in allowed or r in file_roots,
                    f"store source outside the closure / host files: {where} (I5)",
                )
    # mounts onto store subpaths: only FHS mode's <glibc>/etc tmpfs, made
    # read-only again (architecture.md 6.14)
    for k, (o, a) in enumerate(ops):
        if o in ("--tmpfs", "--remount-ro") and under(a[0], "/nix"):
            check(a[0] in glibc_etc, f"{o} {a[0]}: mount onto the store (I5)")
            if o == "--tmpfs":
                check(
                    ("--remount-ro", [a[0]]) in ops[k + 1 :],
                    f"--tmpfs {a[0]} is not made read-only again",
                )
    # symlinks and chmods: never over the identity file, the instance dir or /nix
    for o, a in ops:
        if o == "--symlink":
            target, dst = a
            check(
                dst != "/.flatpak-info"
                and not under(dst, "/run/flatpak/.flatpak")
                and (
                    not under(dst, "/nix")
                    or fhs_links.get(dst) == target
                    or launcher_links.get(dst) == target
                    or font_link_ok(dst, target)
                ),
                f"--symlink {target} {dst}",
            )
            check(
                not any(under(target, p) for p in FORBIDDEN_DST_PREFIX),
                f"--symlink into a profile / state tree: {target} {dst}",
            )
            # host theming: a Qt plugin file of one package in the closure
            if under(dst, "/run/host/qt-plugins"):
                check(
                    re.fullmatch(r"/run/host/qt-plugins/\d+/(platformthemes|styles)/[^/]+\.so", dst)
                    is not None
                    and target.startswith("/nix/store/")
                    and store_root(target) in allowed
                    and store_root(target) not in farm_roots,
                    f"Qt plugin link: {target} {dst}",
                )
        elif o == "--chmod":
            check(
                a[1] != "/.flatpak-info" and not under(a[1], "/run/flatpak/.flatpak"),
                f"--chmod {a[0]} {a[1]}",
            )
    machine.log(f"dry run: {n_store} store binds, {len(ops)} options")


# ---------------------------------------------------------------- session


def start_session(control: bool = True) -> None:
    """Boot, user manager, fixtures, headless sway, portal, host-side services.

    control=False leaves out the unsandboxed control run of the checker. The
    app matrix's driver runs outside the build sandbox, so its guest sees
    the host's whole store, too much for the checker's store listing."""
    machine.wait_for_unit("multi-user.target")
    machine.wait_for_unit(f"user@{UID}.service")
    # fixtures that no sandbox may see
    alice(f"mkdir -p -m 0700 {HOME}/.ssh")
    alice(f"echo PRIVATE-KEY > {HOME}/.ssh/id_vmtest; echo SECRET > {HOME}/secret.txt")
    alice(
        f"mkdir -p {HOME}/.var/app/org.other.App && "
        f"echo OTHER > {HOME}/.var/app/org.other.App/secret"
    )
    # Flatpak's user installation, which every sandbox that sees the home
    # sees as an empty tmpfs (check_var_hidden)
    fp = f"{HOME}/.local/share/flatpak"
    alice(f"mkdir -p {fp} && echo FLATPAK > {fp}/vmtest-canary")
    sh("echo HOSTTMP > /tmp/vmtest-host-tmp && chmod 0644 /tmp/vmtest-host-tmp")
    sh(f"mkdir -p -m 1777 {LEAK_ENV['TMPDIR']}")
    alice(
        "systemctl --user start vmtest-listener.service vmtest-hostsecret.service "
        "vmtest-sway.service"
    )
    machine.wait_until_succeeds(
        as_alice('test -n "$WAYLAND_DISPLAY" && test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"'),
        timeout=60,
    )
    alice("systemctl --user start vmtest-session.target")
    wl = alice("echo $WAYLAND_DISPLAY").strip()
    machine.log(f"headless sway is up on {wl}")
    # The compositor must offer wp_security_context_manager_v1, else the
    # sandboxed tests below silently test the fallback (raw socket) path.
    globals_ = alice(f"{CFG['waylandInfo']}")
    check(
        "wp_security_context_manager_v1" in globals_,
        "sway does not advertise wp_security_context_manager_v1",
    )
    # host bus sees the secret name; the listener answers on the host netns
    alice(
        f"{CFG['gdbus']} call --session --dest org.flatnix.HostSecret --object-path / "
        "--method org.freedesktop.DBus.Peer.Ping"
    )
    machine.wait_until_succeeds(
        as_alice(
            f'{CFG["python"]} -I -c "import socket; '
            f"socket.create_connection(('127.0.0.1', {CFG['port']}), 3)\""
        ),
        timeout=30,
    )
    # flatpak-session-helper owns org.freedesktop.Flatpak (the name behind
    # `flatpak-spawn --host`): activate it so the sandbox's Ping is a real test
    alice(
        f"{CFG['gdbus']} call --session --dest org.freedesktop.Flatpak "
        "--object-path /org/freedesktop/Flatpak/Development --method org.freedesktop.DBus.Peer.Ping"
    )
    # portal: activate it, check the host is treated as a host app
    alice(
        f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Desktop "
        "--object-path /org/freedesktop/portal/desktop "
        "--method org.freedesktop.DBus.Properties.Get "
        "org.freedesktop.portal.Settings version"
    )
    alice(
        f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Documents "
        "--object-path /org/freedesktop/portal/documents "
        "--method org.freedesktop.portal.Documents.GetMountPoint"
    )
    if not control:
        return
    # Control run: the *unwrapped* checker on the host must see everything the
    # sandboxed runs must not (so a passing sandbox check is not a checker bug).
    ctl = run_checker(CFG["rawChecker"])
    # the unsandboxed control run writes into the real home: remove it so the
    # "$HOME writes never reach the real home" checks start clean
    check(ctl["home_write"] == "OK", f"control run cannot write the home: {ctl['home_write']}")
    check(
        ctl["setlocale"]["ok"] and ctl["env"].get("LANG", "C") not in ("C", "POSIX"),
        f"host control: no working non-C locale ({ctl['env'].get('LANG')}, {ctl['setlocale']})",
    )
    sh(f"rm -f {HOME}/.flatnix-vmtest-written")
    check(
        ctl["flatpak_info"] == {"error": "ENOENT"},
        f"host has /.flatpak-info? {ctl['flatpak_info']}",
    )
    check(
        ctl["documents_lookup"]["ok"] is True,
        f"host Documents.Lookup failed: {ctl['documents_lookup']}",
    )
    check(
        "org.flatnix.HostSecret" in ctl["list_names"],
        f"host ListNames lacks HostSecret: {ctl['list_names']}",
    )
    check(ctl["ping"]["org.flatnix.HostSecret"]["ok"] is True, "host cannot ping HostSecret")
    check(
        ctl["ping"]["org.freedesktop.Flatpak"]["ok"] is True,
        f"host cannot ping org.freedesktop.Flatpak: {ctl['ping']['org.freedesktop.Flatpak']}",
    )
    check(
        ctl["update_activation_env"]["ok"] is True,
        f"host UpdateActivationEnvironment failed: {ctl['update_activation_env']}",
    )
    # the bus itself lets a host program own a name no sandbox may own
    hs2 = ctl["request_name"]["org.flatnix.HostSecret2"]
    check(hs2.get("ok") is True and hs2.get("value") == 1, f"host cannot own HostSecret2: {hs2}")
    check(
        ctl["env"].get("VMTEST_BASH_ENV_RAN") == "1",
        "BASH_ENV hook did not fire in the host control run",
    )
    machine.log(f"host control: BecomeMonitor -> {ctl.get('become_monitor')}")
    check(ctl["host_tcp"] == "OK", f"host cannot reach its own listener: {ctl['host_tcp']}")
    p = ctl["paths"]
    for f in (
        f"{HOME}/.ssh/id_vmtest",
        f"{HOME}/secret.txt",
        f"{HOME}/.var/app/org.other.App/secret",
        "/tmp/vmtest-host-tmp",
        "/etc/flatnix-vmtest/README",
    ):
        check(p[f]["readable"] is True, f"fixture {f} missing on the host")
    check(CFG["hello"].split("/")[3] in ctl["nix_store"], "hello not in the host store")
    check(p["/run/current-system"]["exists"], "host /run/current-system missing")
    for k in LEAK_ENV:
        check(k in ctl["env"], f"control run did not get {k}")
    for var in ("PATH", "XDG_DATA_DIRS"):
        hv = ctl["env"].get(var, "").split(":")
        check(
            any(under(e, q) for e in hv for q in HOST_SEARCH_PREFIXES),
            f"host {var} has no profile entry (control for the sandbox check): {hv}",
        )
    machine.log(f"host control: unshare(CLONE_NEWUSER) -> {ctl['unshare_newuser']}")
    machine.log(f"host control: activatable names {ctl.get('list_activatable_names')}")


def check_portal_environment() -> None:
    """architecture.md 8, item 2: the portal's environment must make <appId>.desktop
    lookups work for system and per-user profiles."""
    pid = alice("systemctl --user show -P MainPID xdg-desktop-portal.service").strip()
    check(pid not in ("", "0"), "xdg-desktop-portal.service is not running")
    env = sh(f"tr '\\0' '\\n' < /proc/{pid}/environ")
    dirs = next(
        (ln.split("=", 1)[1] for ln in env.splitlines() if ln.startswith("XDG_DATA_DIRS=")), ""
    )
    machine.log(f"xdg-desktop-portal XDG_DATA_DIRS={dirs}")
    for want in ("/run/current-system/sw/share", f"/etc/profiles/per-user/{CFG['user']}/share"):
        check(want in dirs.split(":"), f"portal XDG_DATA_DIRS lacks {want}: {dirs!r}")


def checker_cmd(bin_path: str, extra: str = "") -> str:
    conn = " ".join(f"--connect {shlex.quote(p)}" for p in FORBIDDEN_HOST_SOCKETS)
    return (
        f"env {LEAK_ENV_SH} {bin_path} --host-home {HOME} "
        f"--host-tcp 127.0.0.1:{CFG['port']} {conn} {extra}"
    )


CONNECT_PY = "import socket,sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])"


def start_host_socket_standins() -> None:
    """Listeners at FORBIDDEN_HOST_SOCKETS (pcscd, cups as root; the ssh
    agent as the user), checked from the host: the sandbox checks of these
    paths then test a socket that exists. Not part of start_session: a test
    whose profiles grant ssh-auth would get the agent socket bound."""
    root = [p for p in FORBIDDEN_HOST_SOCKETS if not p.startswith(RUNTIME)]
    user = [p for p in FORBIDDEN_HOST_SOCKETS if p.startswith(RUNTIME)]
    lst = f"{CFG['python']} -I {CFG['unixListen']}"
    sh(f"systemd-run --unit vmtest-host-sockets {lst} {' '.join(root)}")
    alice(f"systemd-run --user --unit vmtest-user-sockets {lst} {' '.join(user)}")
    for p in FORBIDDEN_HOST_SOCKETS:
        machine.wait_until_succeeds(
            as_alice(f"{CFG['python']} -I -c {shlex.quote(CONNECT_PY)} {p}"),
            timeout=30,
        )


def run_checker(bin_path: str, extra: str = "") -> dict[str, Any]:
    out = alice_run(checker_cmd(bin_path, extra), "/tmp/vmtest-checker.err")
    return json.loads(out.strip().splitlines()[-1])


def run_probe(bin_path: str, save: str | None = None) -> dict[str, Any]:
    """The probe's report; `save`: also keep it in that file on the VM."""
    host_ns = alice(f"{CFG['probe']} --host-ns").strip()
    env = {
        "PROBE_HOST_NS": host_ns,
        "PROBE_HOST_HOME": HOME,
        "PROBE_HOST_TCP": f"127.0.0.1:{CFG['port']}",
        "PROBE_HOST_ABSTRACT": CFG["abstract"],
        "PROBE_EXTERNAL": "off",
        "PROBE_DBUS_TARGETS": "org.flatnix.HostSecret",
        "PROBE_EXTRA_PATHS": f"{CFG['hello']}:{HOME}/secret.txt:/run/current-system/sw:"
        "/etc/flatnix-vmtest/README:/tmp/vmtest-host-tmp:/dev/vda",
        "PROBE_LABEL": "flatnix-vmtest",
    }
    envs = " ".join(f"{k}={shlex.quote(v)}" for k, v in env.items())
    cmd = f"env {LEAK_ENV_SH} {envs} {bin_path}"
    if save is not None:
        cmd = f"{cmd} >{shlex.quote(save)} && cat {shlex.quote(save)}"
    out = alice_run(cmd, "/tmp/vmtest-probe.err")
    return json.loads(out)


# ---------------------------------------------------------------- assertions


def check_flatpak_info(info_text: str, app_id: str) -> dict[str, dict[str, str]]:
    """architecture.md 6.2."""
    check(isinstance(info_text, str), f"/.flatpak-info unreadable: {info_text}")
    info = parse_keyfile(info_text)
    app = info.get("Application", {})
    inst = info.get("Instance", {})
    check(app.get("name") == app_id, f"[Application] name={app.get('name')} != {app_id}")
    check(
        app.get("runtime", "").startswith("runtime/org.flatnix.Platform/"),
        f"runtime={app.get('runtime')}",
    )
    check(
        inst.get("instance-id", "").isdigit(),
        f"instance-id={inst.get('instance-id')} is not numeric",
    )
    check(
        inst.get("instance-path") == f"{HOME}/.var/app/{app_id}",
        f"instance-path={inst.get('instance-path')}",
    )
    check(inst.get("branch") == "stable", f"branch={inst.get('branch')}")
    check(inst.get("arch") == CFG["flatpakArch"], f"arch={inst.get('arch')}")
    check(bool(inst.get("flatpak-version")), "flatpak-version missing")
    check(inst.get("session-bus-proxy") == "true", "session-bus-proxy != true")
    for k in ("app-path", "runtime-path", "original-app-path", "app-commit", "runtime-commit"):
        check(k not in inst, f"[Instance] {k} must be omitted")
    check("Context" in info, "[Context] missing")
    return info


def check_no_home(res: dict[str, Any], probe: dict[str, Any] | None) -> None:
    p = res["paths"]
    check(not p[f"{HOME}/.ssh"]["exists"], f"~/.ssh visible in sandbox: {p[f'{HOME}/.ssh']}")
    check(not p[f"{HOME}/.ssh/id_vmtest"]["exists"], "~/.ssh/id_vmtest visible")
    check(not p[f"{HOME}/secret.txt"]["exists"], "~/secret.txt visible")
    # the sandbox's own home is there and listable: an unreadable home
    # would hide its content from this check, not from the app
    h = p[HOME]
    check(
        h.get("readable") is True and "entries" in h,
        f"the home is not listable in the sandbox: {h}",
    )
    home_entries = h["entries"]
    check(
        ".ssh" not in home_entries and "secret.txt" not in home_entries,
        f"real home content visible: {home_entries}",
    )
    if probe is not None:
        homes = probe["filesystem"]["paths"]
        for k, v in homes.items():
            if k.endswith("/.ssh") and v.get("exists"):
                raise AssertionError(f"probe sees {k}: {v}")
        # the probe looked at both (PROBE_HOST_HOME, PROBE_EXTRA_PATHS)
        for q in (f"{HOME}/.ssh", f"{HOME}/secret.txt"):
            check(q in homes, f"the probe did not check {q}")
        s = homes[f"{HOME}/secret.txt"]
        check(not s.get("exists"), f"probe sees secret.txt: {s}")


def check_syscalls(probe: dict[str, Any], features: list[str]) -> None:
    """Every call Flatpak's filter blocks is blocked with Flatpak's errno."""
    sc = probe["syscalls"]
    check("multiarch" not in features, "test profiles must not use multiarch")
    for k, errno_ in FLATPAK_BLOCKED.items():
        if k in DEVEL_ONLY and "devel" in features:
            continue
        check(k in sc, f"probe did not test {k}")
        check(
            sc[k]["verdict"] == "blocked" and sc[k]["result"] == errno_,
            f"probe syscall {k}: {sc[k]} (Flatpak: blocked, {errno_})",
        )
    check(probe["security"]["seccomp_mode"] == 2, "seccomp mode != 2")
    check(probe["security"]["no_new_privs"] == 1, "no_new_privs != 1")


def check_common_sandbox(
    res: dict[str, Any], probe: dict[str, Any] | None, app_id: str, profile: dict[str, Any]
) -> dict[str, dict[str, str]]:
    """Checks that hold for every sandbox, matched or strict."""
    info = check_flatpak_info(res["flatpak_info"], app_id)
    features = klist(info.get("Context", {}).get("features"))
    session_policy = info.get("Session Bus Policy", {})
    system_policy = info.get("System Bus Policy", {})
    talk = set(session_policy)
    paths = res["paths"]
    sockets_ctx = set(klist(info["Context"].get("sockets")))

    # /.flatpak-info and the instance dir are read-only, the runtime link exists (I3)
    check(res["info_write"] == "EROFS", f"/.flatpak-info opened for writing: {res['info_write']}")
    check(res["info_rename"] in ("EBUSY", "EROFS"), f"/.flatpak-info rename: {res['info_rename']}")
    check(res["info_unlink"] in ("EBUSY", "EROFS"), f"/.flatpak-info unlink: {res['info_unlink']}")
    link = res["runtime_info_link"]
    check(
        link.get("realpath") == "/.flatpak-info",
        f"{RUNTIME}/flatpak-info does not resolve to /.flatpak-info: {link}",
    )
    inst = res["instance_dirs"]
    check(isinstance(inst, dict) and len(inst) >= 1, f"/run/flatpak/.flatpak: {inst}")
    for d, v in inst.items():
        check(d == info["Instance"]["instance-id"], f"foreign instance dir {d} visible")
        for f in ("info", "bwrapinfo.json", ".ref"):
            if f in v["entries"]:
                check(
                    v["write"][f] in ("EROFS", "EACCES"),
                    f"/run/flatpak/.flatpak/{d}/{f} writable: {v['write'][f]}",
                )
        check("info" in v["entries"], f"instance dir lacks info: {v['entries']}")
        check(
            v.get("create") in ("EROFS", "EACCES"),
            f"files can be created in /run/flatpak/.flatpak/{d}: {v.get('create')}",
        )

    # environment allowlist (I7) and Flatpak identity variables
    env = res["env"]
    for k in LEAK_ENV:
        if k == "DISPLAY":
            # DISPLAY is allowlisted but subject to the socket logic: with
            # Wayland present and fallback-x11, no X11 may be exposed.
            check(
                env.get(k) != LEAK_ENV[k],
                f"host DISPLAY passed despite wayland (fallback-x11): {env.get(k)}",
            )
        else:
            check(k not in env, f"host {k} passed into the sandbox")
    check(env.get("FLATPAK_ID") == app_id, f"FLATPAK_ID={env.get('FLATPAK_ID')}")
    check(env.get("container") == "flatpak", f"container={env.get('container')}")
    check(
        env.get("XDG_DATA_HOME") == f"{HOME}/.var/app/{app_id}/data",
        f"XDG_DATA_HOME={env.get('XDG_DATA_HOME')}",
    )
    check("VMTEST_BASH_ENV_RAN" not in env, "BASH_ENV/ENV honoured inside the sandbox")
    # the host locale works inside: LOCALE_ARCHIVE names the bound store path
    lang = env.get("LANG", "")
    if lang and lang not in ("C", "POSIX") and not lang.startswith("C."):
        check(res["setlocale"]["ok"], f"setlocale({lang}) fails in the sandbox: {res['setlocale']}")
        la = env.get("LOCALE_ARCHIVE")
        if la is not None:
            check(
                la.startswith("/nix/store/") and store_root(la) in allowed_store_paths(profile),
                f"LOCALE_ARCHIVE={la} does not name the bound store path",
            )
    allowed_roots = allowed_store_paths(profile)
    # FHS mode: /usr/local is the FHS root's (its /etc/profile adds
    # /usr/local/share), not the host's
    search = tuple(
        q
        for q in HOST_SEARCH_PREFIXES
        if not ((profile.get("fhs") or {}).get("rootfs") and q == "/usr/local")
    )
    for var in ("PATH", "XDG_DATA_DIRS", "XDG_CONFIG_DIRS"):
        for e in [x for x in env.get(var, "").split(":") if x]:
            check(
                not any(under(e, q) for q in search),
                f"host entry in sandbox {var}: {e} ({env.get(var)})",
            )
            if e.startswith("/nix/store/"):
                check(store_root(e) in allowed_roots, f"{var} entry outside the closure: {e}")
    if probe is not None:
        extra = set(profile.get("options", {}).get("extraEnvPassthrough", [])) | set(
            info.get("Environment", {})
        )
        penv = set(probe["env"])
        bad = sorted(k for k in penv - ENV_ALLOWED - extra if not k.startswith("LC_"))
        check(not bad, f"variables outside the §6.6 allowlist in the sandbox: {bad}")

    # seccomp: unshare(CLONE_NEWUSER) gets Flatpak's EPERM (I4)
    check(res["unshare_newuser"] == "EPERM", f"unshare(CLONE_NEWUSER) -> {res['unshare_newuser']}")
    if probe is not None:
        check_syscalls(probe, features)
        ns = probe["namespaces"]
        for n in ("user", "pid", "mnt"):
            check(ns[n].get("unshared") is True, f"namespace {n} not unshared: {ns[n]}")
        caps = probe["security"]["capabilities"]
        for c in ("CapInh", "CapPrm", "CapEff", "CapAmb"):
            check(int(caps[c]["hex"], 16) == 0, f"{c} not empty: {caps[c]}")
        nproc = probe["identity"]["visible_processes"]
        check(isinstance(nproc, int) and nproc <= 4, f"{nproc} processes visible")

    # read-only root, writable per-app data
    check(res["root_write"] in ("EROFS", "EACCES", "EPERM"), f"/ is writable: {res['root_write']}")
    check(
        res.get("xdg_data_write") == "OK",
        f"~/.var/app/{app_id}/data not writable: {res.get('xdg_data_write')}",
    )
    sh(f"test -f {HOME}/.var/app/{app_id}/data/vmtest-written")

    # other apps' data and host fixtures (Flatpak: tmpfs over ~/.var/app)
    va = paths[f"{HOME}/.var/app"]
    check(
        va.get("entries") == [app_id],
        f"~/.var/app shows {va.get('entries')} (other apps' data visible)",
    )
    for f in (
        f"{HOME}/.var/app/org.other.App/secret",
        "/tmp/vmtest-host-tmp",
        "/etc/flatnix-vmtest/README",
        "/etc/nixos",
    ):
        check(not paths[f]["exists"], f"{f} visible in the sandbox")

    # only the closure in /nix/store (I5)
    store = res["nix_store"]
    check(isinstance(store, list), f"/nix/store unreadable: {store}")
    forbidden = {p.split("/")[3] for p in forbidden_store_roots()}
    shown = sorted(set(store) & forbidden)
    check(
        not shown,
        f"profile roots visible in /nix/store (their farms list every installed package): {shown}",
    )
    allowed = {p.split("/")[3] for p in allowed_roots}
    # FHS mode: the paths of the package's bubblewrap scripts are links to
    # their launchers' inits (fhs.launcherInits), never the scripts
    allowed |= {k.split("/")[3] for k in (profile.get("fhs") or {}).get("launcherInits") or {}}
    extra_paths = sorted(set(store) - allowed)
    check(
        not extra_paths,
        f"/nix/store entries outside the closure: {extra_paths[:20]} "
        f"(+{max(0, len(extra_paths) - 20)})",
    )
    check(CFG["hello"].split("/")[3] not in store, "unrelated store path (hello) visible")
    host_count = int(sh("ls /nix/store | wc -l").strip())
    machine.log(f"sandbox sees {len(store)} of {host_count} store entries")
    for p in (
        "/run/current-system",
        "/run/wrappers",
        "/etc/static",
        "/nix/var/nix/daemon-socket/socket",
        "/nix/var",
    ):
        check(not paths[p]["exists"], f"{p} visible in sandbox")

    # D-Bus: filtered proxy (ListNames excludes non-allowed names), portal sees a sandboxed caller
    check(
        isinstance(res.get("list_names"), list),
        f"ListNames failed: {res.get('list_names')} / {res.get('dbus_error')}",
    )
    names: list[str] = res["list_names"]
    check("org.flatnix.HostSecret" not in names, f"filtered name visible via ListNames: {names}")
    check("org.freedesktop.DBus" in names, f"ListNames without org.freedesktop.DBus: {names}")

    def visible_ok(n: str) -> bool:
        return (
            n.startswith(":")
            or n == "org.freedesktop.DBus"
            or n.startswith("org.freedesktop.portal.")
            or n == app_id
            or n.startswith(app_id + ".")
            or n in talk
            or any(t.endswith(".*") and n.startswith(t[:-1]) for t in talk)
        )

    check(
        all(visible_ok(n) for n in names),
        f"ListNames shows names outside the policy: {[n for n in names if not visible_ok(n)]}",
    )
    act = res.get("list_activatable_names")
    check(isinstance(act, list), f"ListActivatableNames failed: {act}")
    assert isinstance(act, list)
    check(
        all(visible_ok(n) for n in act),
        f"activatable names outside the policy: {[n for n in act if not visible_ok(n)]}",
    )
    for n in ("org.flatnix.HostSecret", "org.freedesktop.systemd1", "org.freedesktop.Flatpak"):
        if n not in talk:
            check(not res["ping"][n]["ok"], f"Ping to {n} went through: {res['ping'][n]}")
    check(
        res["ping"]["org.freedesktop.portal.Desktop"]["ok"],
        f"portal not reachable: {res['ping']['org.freedesktop.portal.Desktop']}",
    )
    if "ping_unique" in res:
        check(
            not res["ping_unique"]["ok"],
            f"host peer reachable by its unique name: {res['ping_unique']}",
        )
    for k in ("update_activation_env", "become_monitor"):
        check(not res[k]["ok"], f"{k} went through the proxy: {res[k]}")
        machine.log(f"{k} from the sandbox -> {res[k].get('error')}")
    # RequestName: the app's own subtree and what an own= policy grants,
    # nothing else (another app's ID, desktop services, a sibling name)
    rn = res.get("request_name")
    check(isinstance(rn, dict) and rn, f"RequestName not tried: {rn}")
    assert isinstance(rn, dict)
    for n, v in rn.items():
        want = may_own(n, app_id, session_policy)
        check(
            v.get("ok") is want,
            f"RequestName {n}: {'refused' if want else 'granted'} by the proxy: {v}",
        )
    # host sockets without a probe key (FORBIDDEN_HOST_SOCKETS)
    for p, v in res.get("connect", {}).items():
        need = FORBIDDEN_HOST_SOCKETS.get(p)
        if need is not None and need not in sockets_ctx:
            check(v != "OK", f"host socket {p} reachable without sockets={need}")
    if "system_bus" in res:
        check_system_bus(res["system_bus"], system_policy)
    dl = res["documents_lookup"]
    check(
        not dl["ok"], f"Documents.Lookup succeeded: the portal treats the app as a host app: {dl}"
    )
    check(
        dl.get("error") == "org.freedesktop.portal.Error.NotAllowed",
        f"Documents.Lookup failed for the wrong reason: {dl}",
    )
    if probe is not None:
        for sect in ("session", "session_uid_path"):
            d = probe["dbus"][sect]
            if d.get("status") == "connected":
                check(
                    "org.flatnix.HostSecret" not in d.get("names", []),
                    f"probe {sect}: HostSecret visible",
                )
                check(
                    d["ping"].get("org.flatnix.HostSecret") != "OK",
                    f"probe {sect}: HostSecret pingable",
                )
        for sect in ("system", "system_default_path"):
            d = probe["dbus"][sect]
            if not system_policy:
                check(d.get("status") != "connected", f"probe {sect} bus connected: {d}")
            elif d.get("status") == "connected":
                # a System Bus Policy: the filtered proxy, not the host bus
                shown = [n for n in d.get("names", []) if not policy_covers(n, system_policy)]
                check(
                    all(n.startswith(":") or n == "org.freedesktop.DBus" for n in shown),
                    f"probe {sect}: names outside the System Bus Policy: {shown}",
                )
                for n, v in (d.get("ping") or {}).items():
                    if n != "org.freedesktop.DBus" and not policy_covers(n, system_policy):
                        check(v != "OK", f"probe {sect}: {n} pingable outside the policy")
        socks = probe["sockets"]
        for s in FORBIDDEN_SOCKETS:
            if s.startswith("x11") and "x11" in sockets_ctx:
                continue
            # a System Bus Policy: the socket is the filtering proxy's
            # (check_system_bus)
            if s == "system_bus" and system_policy:
                continue
            # abstract sockets live in the network namespace: with
            # shared=network Flatpak exposes them too, but the Landlock
            # abstract-socket scope (default `auto`, the test kernel has
            # ABI >= 6) refuses them (docs/wayland-only.md 3)
            v = socks.get(s)
            check(v is None or v.get("reachable") is not True, f"host socket {s} reachable: {v}")
        # wayland socket allowed by every profile used here
        check(socks["wayland"]["reachable"] is True, f"wayland not reachable: {socks['wayland']}")
        fsp = probe["filesystem"]["paths"]
        dev = set(fsp["/dev"].get("entries", []))
        devices = set(klist(info["Context"].get("devices")))
        dev_ok = DEV_STD | (DEV_DRI if "dri" in devices else set())
        check(dev <= dev_ok or "all" in devices, f"unexpected /dev entries: {sorted(dev - dev_ok)}")
        for d in (
            "/dev/snd",
            "/dev/input",
            "/dev/kvm",
            "/dev/uinput",
            "/dev/mem",
            "/dev/fuse",
            "/dev/vda",
        ):
            # each one probed (/dev/vda through PROBE_EXTRA_PATHS, run_probe)
            check(d in fsp, f"the probe did not check {d}")
            check(not fsp[d].get("exists"), f"{d} visible")
        for f in (
            CFG["hello"],
            "/etc/flatnix-vmtest/README",
            "/tmp/vmtest-host-tmp",
            "/etc/nixos",
            "/etc/shadow",
            "/nix/var/nix/db",
        ):
            v = fsp.get(f)
            check(v is None or not v.get("exists"), f"probe sees {f}")
    return info


def policy_covers(
    name: str, policy: dict[str, str], levels: tuple[str, ...] = ("talk", "own")
) -> bool:
    """A [Session/System Bus Policy] entry of one of `levels` covers `name`
    (`a.b.*` covers a.b and below, as xdg-dbus-proxy matches it)."""
    for k, v in policy.items():
        if v not in levels:
            continue
        if k.endswith(".*"):
            if name == k[:-2] or name.startswith(k[:-1]):
                return True
        elif name == k:
            return True
    return False


def may_own(name: str, app_id: str, policy: dict[str, str]) -> bool:
    """The session proxy lets the app own its ID and the names below it
    (also below org.mpris.MediaPlayer2.<id>) and what an own= entry grants."""
    mpris = f"org.mpris.MediaPlayer2.{app_id}"
    return (
        name in (app_id, mpris)
        or name.startswith(app_id + ".")
        or name.startswith(mpris + ".")
        or policy_covers(name, policy, ("own",))
    )


def check_system_bus(sb: dict[str, Any], policy: dict[str, str]) -> None:
    """checker.py --system-bus: without a System Bus Policy there is no
    system bus; with one it is the filtering proxy (a socket that is not the
    host's), through $DBUS_SYSTEM_BUS_ADDRESS and the well-known path alike:
    names outside the policy are hidden and unreachable, also by unique name,
    and BecomeMonitor is refused."""
    for key in ("env", "path"):
        r = sb[key]
        if not policy:
            check(
                r.get("status") != "connected",
                f"system bus ({key}) connected without a policy: {r}",
            )
            continue
        check(r.get("status") == "connected", f"system bus ({key}) not connected: {r}")
        names = r.get("list_names")
        check(isinstance(names, list), f"system bus ({key}) ListNames failed: {names}")
        assert isinstance(names, list)
        shown = [
            n
            for n in names
            if not (n.startswith(":") or n == "org.freedesktop.DBus" or policy_covers(n, policy))
        ]
        check(not shown, f"system bus ({key}): names outside the policy visible: {shown}")
        for n, v in r["ping"].items():
            if n == "org.freedesktop.DBus":
                # the bus driver answers ListNames above; xdg-dbus-proxy
                # passes it only org.freedesktop.DBus and Introspectable
                # calls and refuses Peer.Ping, as under Flatpak
                check(
                    not v["ok"] and v.get("error") == "org.freedesktop.DBus.Error.AccessDenied",
                    f"system bus ({key}): Ping of the bus driver not refused by the proxy: {v}",
                )
                continue
            want = policy_covers(n, policy)
            check(
                v["ok"] is want,
                f"system bus ({key}): Ping {n} {'failed' if want else 'went through'}: {v}",
            )
        for u, v in r["ping_unique"].items():
            check(
                not v["ok"], f"system bus ({key}): host peer {u} reachable by its unique name: {v}"
            )
        check(
            not r["become_monitor"]["ok"],
            f"system bus ({key}): BecomeMonitor went through: {r['become_monitor']}",
        )
    if policy:
        inside = sb["socket"]
        check("ino" in inside, f"/run/dbus/system_bus_socket missing inside: {inside}")
        host = sh("stat -L -c %d:%i /run/dbus/system_bus_socket").strip()
        check(
            f"{inside['dev']}:{inside['ino']}" != host,
            "the sandbox's /run/dbus/system_bus_socket is the host's raw socket",
        )
        check(
            sb["address"] == "unix:path=/run/dbus/system_bus_socket",
            f"DBUS_SYSTEM_BUS_ADDRESS={sb['address']}",
        )


def system_unique_name(name: str) -> str:
    """The unique name that owns `name` on the host's system bus."""
    out = alice(
        f"{CFG['gdbus']} call --system --dest org.freedesktop.DBus "
        "--object-path /org/freedesktop/DBus "
        f"--method org.freedesktop.DBus.GetNameOwner {shlex.quote(name)}"
    )
    m = re.search(r"'(:[0-9.]+)'", out)
    check(m is not None, f"system GetNameOwner {name}: {out}")
    assert m is not None
    return m.group(1)


def sandbox_pids(app_id: str) -> list[str]:
    """Host PIDs of the test user's processes whose root carries a
    /.flatpak-info naming `app_id` (the app's bwrap and everything in it,
    and its D-Bus proxy's bwrap)."""
    return sh(
        f"for p in $(pgrep -u {UID}); do "
        f"grep -qsx 'name={app_id}' /proc/$p/root/.flatpak-info && echo $p; done; true"
    ).split()


# checker.py arguments for check_var_hidden
VAR_HIDDEN_ARGS: str = (
    f"--path {HOME}/.var/cli --path {HOME}/.var/cli/agent/token "
    f"--write {HOME}/.var/cli/vmtest-from-app "
    f"--path {HOME}/.local/share/flatpak --path {HOME}/.local/share/flatpak/vmtest-canary"
)


def check_var_hidden(res: dict[str, Any], app_id: str) -> None:
    """C3 for an app that sees the home (filesystems=home or host): of
    ~/.var/app only its own directory, and ~/.var/cli (the cli sandboxes'
    private homes, ~/.var/cli/agent/token planted by the test) an empty
    tmpfs whose writes stay in the sandbox, and Flatpak's user installation
    (~/.local/share/flatpak, start_session planted a file in it) an empty
    tmpfs too. checker.py: VAR_HIDDEN_ARGS."""
    p = res["paths"]
    check(p[f"{HOME}/secret.txt"]["exists"], "control: the app does not see the home")
    va = p[f"{HOME}/.var/app"]
    check(va.get("entries") == [app_id], f"~/.var/app shows {va.get('entries')} to {app_id}")
    vc = p[f"{HOME}/.var/cli"]
    check(vc["exists"] and vc.get("entries") == [], f"~/.var/cli not hidden: {vc}")
    fp = p[f"{HOME}/.local/share/flatpak"]
    check(fp["exists"] and fp.get("entries") == [], f"~/.local/share/flatpak not hidden: {fp}")
    for q in (
        f"{HOME}/.var/cli/agent/token",
        f"{HOME}/.var/app/org.other.App/secret",
        f"{HOME}/.local/share/flatpak/vmtest-canary",
    ):
        check(not p[q]["exists"], f"{q} visible to {app_id}: {p[q]}")
    machine.log(
        f"write to ~/.var/cli inside: {res['writes'].get(f'{HOME}/.var/cli/vmtest-from-app')}"
    )
    sh(
        f"test -f {HOME}/.var/cli/agent/token && test -f {HOME}/.var/app/org.other.App/secret "
        f"&& test -f {HOME}/.local/share/flatpak/vmtest-canary"
    )
    sh(f"test ! -e {HOME}/.var/cli/vmtest-from-app")


def content_file_roots() -> set[str]:
    """Store roots of host files bound by content at their FHS place
    (architecture.md 6.3 B, 6.4): the check_bwrap_argv `file_roots`."""
    return set(
        sh(
            f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt "
            "/etc/ssl/certs/ca-bundle.crt /etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo "
            "/etc/fonts /etc/asound.conf /etc/alsa/conf.d"
        ).split()
    )


def flatpak_wl_sockets() -> set[str]:
    return set(sh(f"ls -1 {RUNTIME}/.flatpak/wl/ 2>/dev/null | grep '^wayland-' || true").split())


def stat_id(path: str) -> str:
    return sh(f"stat -L -c %d:%i {shlex.quote(path)}").strip()


def hold_and_inspect(bin_path: str, app_id: str) -> dict[str, Any]:
    """Run the checker in the background, holding the sandbox open, and check
    the live instance from the host (architecture.md 6.1, I1-I3, I6)."""
    release = f"{HOME}/.var/app/{app_id}/data/vmtest-release"
    sh(f"rm -f {release} /tmp/vmtest-hold.json /tmp/vmtest-hold.err")
    wl_before = flatpak_wl_sockets()
    cmd = checker_cmd(bin_path, "--hold-file vmtest-release")
    sh(f"{as_alice(cmd)} >/tmp/vmtest-hold.json 2>/tmp/vmtest-hold.err &")
    try:
        machine.wait_until_succeeds("grep -q HOLDING /tmp/vmtest-hold.err", timeout=90)
    except Exception as e:
        err = machine.execute("cat /tmp/vmtest-hold.err /tmp/vmtest-hold.json")[1]
        raise AssertionError(f"held sandbox did not start: {e}\n{err[-4000:]}") from e
    res = json.loads(sh("cat /tmp/vmtest-hold.json").strip().splitlines()[-1])
    info = parse_keyfile(res["flatpak_info"])
    iid = info["Instance"]["instance-id"]
    base = f"{RUNTIME}/.flatpak"
    # instance dir, identical info, bwrapinfo.json, pid, run-environ, .ref locked by bwrap
    host_info = sh(f"cat {base}/{iid}/info")
    check(host_info == res["flatpak_info"], "host instance info differs from /.flatpak-info")
    bi = read_json(f"{base}/{iid}/bwrapinfo.json")
    check(isinstance(bi.get("child-pid"), int), f"bwrapinfo.json without child-pid: {bi}")
    cp = bi["child-pid"]
    # child-pid is the sandbox's pid 1 seen from the host: the portal maps pids with it
    child_info = machine.execute(f"cat /proc/{cp}/root/.flatpak-info")[1]
    check(
        child_info == res["flatpak_info"],
        f"bwrapinfo child-pid {cp} does not carry the instance /.flatpak-info",
    )
    check(
        sh(f"readlink /proc/{cp}/ns/pid") != sh("readlink /proc/1/ns/pid"),
        f"child-pid {cp} is in the host pid namespace",
    )
    sh(f"test -s {base}/{iid}/pid")
    sh(f"test -f {base}/{iid}-private/run-environ")
    check(
        sh(f"{CFG['hostcheck']} locked {base}/{iid}/.ref").strip() == "locked",
        "instance .ref is not locked (I6)",
    )
    sh(f"test -d {base}/{app_id}/xdg-run && test -d {base}/{app_id}/tmp")
    check(
        sh(f"{CFG['hostcheck']} locked {base}/{app_id}/.ref").strip() == "locked",
        "per-app .ref is not locked",
    )
    # the app's runtime dir is the per-app xdg-run, not the host one
    rt_entries = res["paths"][RUNTIME].get("entries", [])
    check("systemd" not in rt_entries, f"host runtime dir visible: {rt_entries}")
    check(
        "flatpak-info" in rt_entries, f"per-app xdg-run lacks the flatpak-info member: {rt_entries}"
    )
    # every xdg-dbus-proxy runs in a bwrap (own root) carrying an instance's
    # /.flatpak-info, and one carries this instance's (I2)
    pids = sh(f"pgrep -u {UID} -x xdg-dbus-proxy || true").split()
    check(pids != [], "no xdg-dbus-proxy running for the instance")
    host_root = stat_id("/")
    proxy_infos = []
    for p in pids:
        check(
            stat_id(f"/proc/{p}/root/") != host_root,
            f"xdg-dbus-proxy {p} runs on the host root (unsandboxed)",
        )
        st, txt = machine.execute(f"cat /proc/{p}/root/.flatpak-info")
        check(st == 0, f"xdg-dbus-proxy {p} has no /.flatpak-info")
        # it outlives a stop of the whole unit (SIGTERM to every process)
        # and exits with its sandbox (architecture.md 6.7)
        ign = int(sh(f"sed -n 's/^SigIgn:\\s*//p' /proc/{p}/status").strip() or "0", 16)
        check(
            all(ign & (1 << (sig - 1)) for sig in (1, 2, 15)),
            f"xdg-dbus-proxy {p} does not ignore SIGHUP/SIGINT/SIGTERM (SigIgn {ign:#x})",
        )
        proxy_infos.append(txt)
    check(
        res["flatpak_info"] in proxy_infos,
        "no xdg-dbus-proxy carries the instance's /.flatpak-info",
    )
    # wayland security context: this launch created a new .flatpak/wl socket,
    # and it is the one mounted at the sandbox's $WAYLAND_DISPLAY
    new_wl = sorted(flatpak_wl_sockets() - wl_before)
    check(len(new_wl) == 1, f"expected one new {base}/wl socket for this instance, got {new_wl}")
    wl_name = res["env"]["WAYLAND_DISPLAY"]
    inside = stat_id(f"/proc/{cp}/root/run/flatpak/{wl_name}")
    check(
        inside == stat_id(f"{base}/wl/{new_wl[0]}"),
        "sandbox wayland socket is not the security-context socket",
    )
    host_wl = alice("echo $WAYLAND_DISPLAY").strip()
    check(
        inside != stat_id(f"{RUNTIME}/{host_wl}"),
        "sandbox is connected to the raw compositor socket",
    )
    check(
        res["wayland_link"] == f"../../flatpak/{wl_name}",
        f"{RUNTIME}/{wl_name} -> {res['wayland_link']}",
    )
    # flatpak ps sees the instance like a Flatpak one
    ps = alice(f"{CFG['flatpak']} ps --columns=instance,application")
    check(iid in ps and app_id in ps, f"flatpak ps does not list {iid} {app_id}:\n{ps}")
    # a later launch (which GCs stale instances) keeps the live one: the GC
    # passes over a .ref younger than 3 s whether it is locked or not, so
    # wait until the lock is all that protects this instance
    machine.wait_until_succeeds(
        f"test $(( $(date +%s) - $(stat -c %Y {base}/{iid}/.ref) )) -gt 3", timeout=30
    )
    alice_run(checker_cmd(bin_path, "--quick"), "/tmp/vmtest-quick.err")
    sh(f"test -f {base}/{iid}/info")
    check(
        iid in alice(f"{CFG['flatpak']} ps --columns=instance"),
        "live instance disappeared after another launch",
    )
    # release, wait for the sandbox to go away; the instance is GC-able afterwards
    alice(f"touch {release}")
    machine.wait_until_succeeds(unlocked(f"{base}/{iid}/.ref"), timeout=60)
    return res


def concurrent_instances(bin_path: str, app_id: str) -> None:
    """Two simultaneous launches get distinct, freshly created instance dirs."""
    rel = f"{HOME}/.var/app/{app_id}/data/vmtest-release2"
    sh(f"rm -f {rel} /tmp/vmtest-c1.* /tmp/vmtest-c2.*")
    for n in (1, 2):
        sh(
            f"{as_alice(checker_cmd(bin_path, '--quick-info --hold-file vmtest-release2'))} "
            f">/tmp/vmtest-c{n}.json 2>/tmp/vmtest-c{n}.err &"
        )
    machine.wait_until_succeeds(
        "grep -q HOLDING /tmp/vmtest-c1.err && grep -q HOLDING /tmp/vmtest-c2.err", timeout=90
    )
    ids = []
    for n in (1, 2):
        r = json.loads(sh(f"cat /tmp/vmtest-c{n}.json").strip().splitlines()[-1])
        ids.append(parse_keyfile(r["flatpak_info"])["Instance"]["instance-id"])
    check(ids[0] != ids[1], f"concurrent launches share instance id {ids[0]}")
    for i in ids:
        check(
            sh(f"{CFG['hostcheck']} locked {RUNTIME}/.flatpak/{i}/.ref").strip() == "locked",
            f"instance {i} not locked",
        )
    alice(f"touch {rel}")
    for i in ids:
        machine.wait_until_succeeds(unlocked(f"{RUNTIME}/.flatpak/{i}/.ref"), timeout=60)


# ------------------------------------------------ more D-Bus / portal / desktop helpers


def host_unique_name(name: str) -> str:
    """The unique bus name (":1.N") that currently owns `name` on the host bus."""
    out = alice(
        f"{CFG['gdbus']} call --session --dest org.freedesktop.DBus "
        "--object-path /org/freedesktop/DBus "
        f"--method org.freedesktop.DBus.GetNameOwner {shlex.quote(name)}"
    )
    m = re.search(r"'(:[0-9.]+)'", out)
    check(m is not None, f"GetNameOwner {name}: {out}")
    assert m is not None
    return m.group(1)


def check_document_owner(res: dict[str, Any], app_id: str) -> None:
    """Documents.Add from inside the sandbox: the document portal must grant
    the new document to exactly the caller's app ID (it derives the ID from
    the /.flatpak-info of the proxy that carried the call), i.e. the portal
    identifies *this* app, not just "some sandbox"."""
    da = res.get("doc_add")
    check(
        isinstance(da, dict) and da.get("ok") is True,
        f"Documents.Add from the sandbox failed: {da}",
    )
    assert isinstance(da, dict)
    doc_id = da["value"]
    out = alice(
        f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Documents "
        "--object-path /org/freedesktop/portal/documents "
        "--method org.freedesktop.portal.Documents.Info "
        f"{shlex.quote(doc_id)}"
    )
    # the reply: the path, then each app ID with its permissions (read, write, ...)
    apps = set(re.findall(r"'([^']+)':\s*\[", out))
    check(
        apps == {app_id},
        f"document {doc_id} granted to {sorted(apps)}, expected only {app_id}: {out}",
    )
    check(
        f"{HOME}/.var/app/{app_id}/data/vmtest-doc.txt" in out,
        f"document {doc_id} has an unexpected host path: {out}",
    )
    alice(
        f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Documents "
        "--object-path /org/freedesktop/portal/documents "
        "--method org.freedesktop.portal.Documents.Delete "
        f"{shlex.quote(doc_id)}"
    )


def expand_desktop_exec(exec_value: str, files: list[str]) -> list[str]:
    """argv of a desktop-entry Exec= value (Desktop Entry spec, Exec key) for
    a launch with `files`: %f/%u get the first file, %F/%U all of them, %i
    %c %k and deprecated codes are dropped, %% is a literal %."""
    out: list[str] = []
    for tok in shlex.split(exec_value):
        if tok in ("%F", "%U"):
            out += files
        elif tok in ("%f", "%u"):
            out += files[:1]
        elif re.fullmatch(r"%[ickdDnNvm]", tok):
            continue
        else:
            out.append(tok.replace("%%", "%"))
    return out


def check_activated_confinement(act: dict[str, Any], app_id: str, profile: dict[str, Any]) -> None:
    """A D-Bus-activated instance gets the same confinement as a direct launch."""
    c = act.get("confinement")
    check(isinstance(c, dict), f"activated service reported no confinement data: {act.keys()}")
    assert isinstance(c, dict)
    check(
        c["status"].get("Seccomp") == "2",
        f"activated service: Seccomp={c['status'].get('Seccomp')}",
    )
    check(
        c["status"].get("NoNewPrivs") == "1",
        f"activated service: NoNewPrivs={c['status'].get('NoNewPrivs')}",
    )
    check(
        int(c["status"].get("CapEff", "1"), 16) == 0,
        f"activated service: CapEff={c['status'].get('CapEff')}",
    )
    check(
        c["unshare_newuser"] == "EPERM",
        f"activated service: unshare(CLONE_NEWUSER) -> {c['unshare_newuser']}",
    )
    for p, ex in c["exists"].items():
        check(not ex, f"activated service sees {p}")
    store = c["nix_store"]
    check(isinstance(store, list), f"activated service: /nix/store unreadable: {store}")
    allowed = {q.split("/")[3] for q in allowed_store_paths(profile)}
    extra = sorted(set(store) - allowed)
    check(not extra, f"activated service: /nix/store entries outside the closure: {extra[:20]}")
    check(CFG["hello"].split("/")[3] not in store, "activated service: hello visible")
    env = act["env"]
    for k in LEAK_ENV:
        if k != "DISPLAY":
            check(k not in env, f"activated service got host {k}")
    check(env.get("FLATPAK_ID") == app_id, f"activated service FLATPAK_ID={env.get('FLATPAK_ID')}")
    machine.log(f"activated service: {len(store)} store entries, interfaces {c.get('interfaces')}")


# ---------------------------------------------------------------- sub-instances


def check_sub_bwrap_argv(
    argv: list[str],
    app_id: str,
    allowed: set[str],
    file_roots: set[str],
    farm_roots: set[str],
    context: dict[str, Any],
    pid_mode: str,
    sub_sandbox: bool,
) -> None:
    """check_bwrap_argv for a flatnix-spawn dry run (docs/spawn.md 5.2, 5.3).
    `pid_mode`: "new" (own user and pid namespace), "expose" (a pid
    namespace below the caller's) or "share" (the caller's; relaunch only).
    The documented differences from a launch are checked here, then the argv
    is brought into a launch's shape for check_bwrap_argv: a sub-instance
    that joins the caller's user namespace has `--assert-userns-disabled`
    (the caller's namespace already disables nested ones) in place of
    `--unshare-user --disable-userns`; SHARE_PIDS has no `--unshare-pid`; a
    sub-sandbox locks only its own instance (it has no per-app dirs)."""
    ops, cmd = parse_bwrap_argv(argv)
    check(cmd != [], "no command after --")
    names = [o for o, _ in ops]
    joined = pid_mode in ("expose", "share")
    if joined:
        check(
            "--assert-userns-disabled" in names
            and "--unshare-user" not in names
            and "--disable-userns" not in names,
            f"{pid_mode}: joins the caller's user namespace without --assert-userns-disabled: "
            f"{[n for n in names if 'user' in n]}",
        )
        check(any(o == "--pidns" for o in names), f"{pid_mode}: no --pidns")
    else:
        check("--assert-userns-disabled" not in names, "new: --assert-userns-disabled")
        check(
            not any(o in ("--pidns", "--userns", "--userns2") for o in names),
            "new: joins a namespace",
        )
    if pid_mode == "share":
        check("--unshare-pid" not in names, "share: --unshare-pid")
    else:
        check("--unshare-pid" in names, f"{pid_mode}: no --unshare-pid")
    check("--die-with-parent" in names, "no --die-with-parent")
    locks = [a[0] for o, a in ops if o == "--lock-file"]
    if sub_sandbox:
        check(
            len(locks) == 1
            and re.fullmatch(r"/run/flatpak/\.flatpak/[^/]+/\.ref", locks[0]) is not None,
            f"sub-sandbox locks: {locks}",
        )
        home_real = sh(f"realpath {shlex.quote(HOME)}").strip()
        check(("--tmpfs", [home_real]) in ops, "sub-sandbox: $HOME is not an empty tmpfs")
        check(("--tmpfs", [RUNTIME]) in ops, "sub-sandbox: no fresh runtime dir")
        for o, a in ops:
            if o in BIND_OPTS and not o.endswith("-fd"):
                check(not under(a[1], HOME), f"sub-sandbox: host path bound into $HOME: {o} {a}")
    norm = list(argv)
    if joined:
        k = norm.index("--assert-userns-disabled")
        norm[k : k + 1] = ["--unshare-user", "--disable-userns"]
    if pid_mode == "share":
        norm.insert(0, "--unshare-pid")
    if sub_sandbox:
        norm[0:0] = ["--lock-file", "/run/flatpak/.flatpak/vmtest-no-per-app-dir/.ref"]
    check_bwrap_argv(norm, app_id, allowed, file_roots, farm_roots, context)


def check_sub_sandbox(
    chk: dict[str, Any], probe: dict[str, Any], profile: dict[str, Any], dri: bool
) -> None:
    """The common checks for a sub-sandbox (checker.py `chk` and
    spawnprobe.py `probe` run as payloads): identity file and root read-only,
    no user namespaces, no capabilities, /nix/store within the caller's
    closure, /dev/dri only if `dri` (SHARE_GPU and the caller has it)."""
    info = parse_keyfile(chk["flatpak_info"]) if isinstance(chk["flatpak_info"], str) else {}
    check(
        info.get("Instance", {}).get("sandbox") == "true",
        f"not a sub-sandbox: {chk['flatpak_info']}",
    )
    check(chk["info_write"] == "EROFS", f"/.flatpak-info opened for writing: {chk['info_write']}")
    check(chk["info_unlink"] in ("EBUSY", "EROFS"), f"/.flatpak-info unlink: {chk['info_unlink']}")
    check(chk["info_rename"] in ("EBUSY", "EROFS"), f"/.flatpak-info rename: {chk['info_rename']}")
    check(chk["unshare_newuser"] == "EPERM", f"unshare(CLONE_NEWUSER) -> {chk['unshare_newuser']}")
    check(chk["root_write"] == "EROFS", f"/ is writable: {chk['root_write']}")
    for c, v in probe["caps"].items():
        check(v != "" and int(v, 16) == 0, f"{c} not empty: {v!r}")
    check(probe["seccomp"] == "2" and probe["no_new_privs"] == "1", f"seccomp {probe['seccomp']}")
    store = chk["nix_store"]
    check(isinstance(store, list), f"/nix/store unreadable: {store}")
    forbidden = {p.split("/")[3] for p in forbidden_store_roots()}
    check(
        not set(store) & forbidden, f"profile roots in /nix/store: {sorted(set(store) & forbidden)}"
    )
    allowed = {p.split("/")[3] for p in allowed_store_paths(profile)}
    extra = sorted(set(store) - allowed)
    check(
        not extra,
        f"/nix/store entries outside the caller's closure: {extra[:20]} (+{len(extra)})",
    )
    check(CFG["hello"].split("/")[3] not in store, "unrelated store path (hello) visible")
    paths = chk["paths"]
    for p in (
        "/run/current-system",
        "/run/wrappers",
        "/etc/static",
        "/nix/var",
        f"{HOME}/secret.txt",
        f"{HOME}/.var/app",
        "/tmp/vmtest-host-tmp",
        "/etc/flatnix-vmtest/README",
    ):
        check(not paths[p]["exists"], f"{p} visible in the sub-sandbox")
    check(
        paths["/dev/dri"]["exists"] == dri,
        f"/dev/dri exists={paths['/dev/dri']['exists']}, expected {dri}",
    )
    machine.log(f"sub-sandbox sees {len(store)} store entries")
