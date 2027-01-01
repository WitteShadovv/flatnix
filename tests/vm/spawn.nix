# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-spawn: org.freedesktop.portal.Flatpak Spawn for flatnix apps
# (docs/spawn.md 10.2). Default mode (A): no system Flatpak, flatnix's own
# flatnix-flatpak-portal.service owns the bus name. With
# `intercept = true` (vm-spawn-intercept, mode B): services.flatpak.enable
# and spawn.interceptFlatpakPortal, FLATPAK of the system's
# flatpak-portal.service set to flatnix-spawn by a drop-in.
# A test client inside a flatnix sandbox (spawnclient.py) issues raw Spawn
# calls; the payload (spawnprobe.py) reports what the sub-sandbox allows.
#
#   * wiring: the portal unit of the mode is the one D-Bus activates and
#     runs with FLATPAK = the flatnix-spawn program, the other one is not
#     there; mode A's program refuses non-flatnix callers (no realFlatpak);
#     run-environ names the instance;
#   * a host process (no sandbox, no proxy) cannot use Spawn;
#   * the default spawn access is none (the second app has no
#     apps.<name>.spawn): the session-bus proxy answers Spawn and
#     SpawnSignal with AccessDenied, so neither flatpak-portal nor
#     flatnix-spawn sees the request, while the portal's version property
#     stays readable and the proxy lets CreateUpdateMonitor through; the
#     caller has
#     apps.<name>.spawn = "sandbox", which cannot relaunch: flatnix-spawn
#     exits 125, and its error says that relaunches need spawn = "all";
#   * sandbox mode: /.flatpak-info sandbox=true and an own instance, no
#     network (NO_NETWORK), empty $HOME, no ~/.var/app, no granted
#     filesystem, no D-Bus, no sockets unless asked, seccomp applied and
#     narrower than the caller's (devel -> base: perf_event_open and
#     personality(PER_LINUX32) give EPERM), own pid namespace;
#   * the common sandbox checks with checker.py as the payload: read-only
#     /.flatpak-info and root, no user namespaces, no capabilities,
#     /nix/store within the caller's closure, /dev/dri only with SHARE_GPU
#     where the caller has it;
#   * dry runs (new, EXPOSE_PIDS, SHARE_PIDS) obey the launch invariants
#     (check_bwrap_argv), with --assert-userns-disabled where the
#     sub-instance joins the caller's user namespace;
#   * narrowing: with every sandbox flag the sub-sandbox gets only what the
#     caller has (Wayland, sound), D-Bus requests are refused;
#   * exposes: ro/rw fds where the caller has them; rw outside an rw grant,
#     FIFOs and non-O_PATH fds are refused or dropped;
#   * exposes show the caller's view, never the host's: a directory with a
#     hidden path (--nofilesystem) or a :ro sub-grant below it is refused,
#     so a sub-sandbox cannot read what the caller cannot, write what the
#     caller has read-only, or reach the runtime override directory and
#     the Flatpak user directory through an xdg-data expose (bwrap binds
#     the whole tree below an expose);
#   * env: caller variables (LD_PRELOAD and LD_AUDIT naming a real library
#     that leaves a canary, BASH_ENV, FLATNIX_INSTANCE_ID, XDG_RUNTIME_DIR,
#     FLATPAK_ID) reach only the payload (which loads the library), fixed
#     variables win, nothing runs on the host; flatnix-spawn, bwrap and the
#     D-Bus proxies have none of them in their environment;
#   * Landlock: a sub-sandbox with the caller's network and a relaunch
#     cannot connect to the host's abstract socket or signal a host
#     process through a pidfd; Wayland: each SHARE_DISPLAY sub-instance
#     has its own security-context socket, without the privileged globals;
#   * a place that the app's settings cover is not in a sub-sandbox;
#   * argv/cwd: option-looking commands are refused, payload args are
#     literal;
#   * host escape: host binaries and store paths outside the closure do not
#     run (bwrap's exec fails with ENOENT);
#   * identity: flatnix-spawn driven directly from the host with a wrong
#     --parent-pid, a forged instance id, a stale instance, a record
#     rewritten to another app or another app's ref is refused, and never
#     falls back to the real flatpak;
#   * relaunches (spawn = "all"): a sub-sandbox cannot relaunch its app;
#     a relaunch is not more permissive than a fresh launch (probe
#     compare.py) and has the same [Context]; a forged caller-side
#     FLATNIX_INSTANCE_ID changes nothing; an allowUserNamespaces app's
#     EXPOSE_PIDS/SHARE_PIDS requests are refused;
#   * links on granted paths (docs/security-tradeoffs/06-host-exposure.md
#     6.11) are checked for a relaunch that a running app asks for too;
#   * process groups: kill(0) and kill(-1) in a sub-sandbox leave the
#     caller, flatnix-spawn and the portal alive;
#   * lifetime: SpawnStarted's relative pid, SpawnSignal (SIGTERM reaches
#     the payload; SIGKILL leaves no process), WATCH_BUS ends the
#     sub-instance when the caller goes, SpawnExited carries the status;
#   * limits: maxInstances live sub-instances, the next one exits 125, also
#     for a burst of back-to-back requests (count and record are one step);
#     records and instance directories are removed;
#   * pass-through: a non-flatnix call reaches the real flatpak (a recording
#     stub) with argv, environment and fds unchanged.
#
# Not covered here: relaunches in FHS mode (vm-steam-fhs) and zypak
# (vm-zypak).
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  intercept ? false,
  ...
}:

let
  spawnApp = common.mkTestApp {
    pname = "flatnix-vmtest-spawn";
    desktopId = "flatnix-vmtest-spawn";
    # wayland-info in the caller's closure: the payload of a SHARE_DISPLAY
    # sub-sandbox
    extraInstall = ''
      cat > $out/bin/flatnix-vmtest-spawn-wlinfo <<EOF
      #!${pkgs.bash}/bin/bash
      exec ${pkgs.wayland-utils}/bin/wayland-info "\$@"
      EOF
      chmod 0755 $out/bin/flatnix-vmtest-spawn-wlinfo
    '';
  };
  noneApp = common.mkTestApp {
    pname = "flatnix-vmtest-nospawn";
    desktopId = "flatnix-vmtest-nospawn";
  };
  # spawn = "all": relaunches
  allApp = common.mkTestApp {
    pname = "flatnix-vmtest-spawnall";
    desktopId = "flatnix-vmtest-spawnall";
  };
  # allowUserNamespaces: no sub-instance may join its namespaces
  usernsApp = common.mkTestApp {
    pname = "flatnix-vmtest-spawnuserns";
    desktopId = "flatnix-vmtest-spawnuserns";
  };

  # A library the caller names in LD_PRELOAD / LD_AUDIT: it leaves a canary
  # in the host's /tmp if any host process loads it.
  preload = pkgs.runCommandCC "flatnix-vmtest-spawn-preload" { } ''
    mkdir -p $out/lib
    $CC -shared -fPIC -O2 -Wall -Werror -o $out/lib/preload.so ${./spawnpreload.c}
  '';
  # tests/probe/compare.py (relaunch vs fresh launch) and its scrubber
  probeCompare = pkgs.runCommand "flatnix-vmtest-probe-compare" { } ''
    mkdir -p $out
    cp ${../probe/compare.py} $out/compare.py
    cp ${../probe/scrub.py} $out/scrub.py
  '';

  # Records what the program gets: argv, the exact environment block and
  # every open fd with its target. Python as the interpreter itself (no
  # shell in between, which would add variables or fds of its own).
  recorder =
    name: prefix:
    pkgs.writeScript name ''
      #!${pkgs.python3}/bin/python3 -I
      import os, sys

      fds = []
      for n in sorted(os.listdir("/proc/self/fd"), key=int):
          try:
              fds.append(n + " " + os.readlink("/proc/self/fd/" + n))
          except OSError:
              pass  # the directory fd of listdir, closed again
      with open("/proc/self/environ", "rb") as f:
          env = sorted(e.decode(errors="replace") for e in f.read().split(b"\0") if e)
      for ext, lines in ((".fds", fds), (".env", env), (".argv", sys.argv)):
          with open("${prefix}" + ext, "w") as f:
              f.write("".join(x + "\n" for x in lines))
    '';
  # Recording stub for the pass-through check, and the same recorder for the
  # caller's side.
  stub = recorder "vmtest-flatpak-stub" "/tmp/vmtest-stub";
  callerRecorder = recorder "vmtest-spawn-caller-recorder" "/tmp/vmtest-caller";
  stubConfig = pkgs.writeText "vmtest-spawn-stub-config.json" (
    builtins.toJSON {
      schemaVersion = 1;
      realFlatpak = "${stub}";
      maxInstances = 4;
    }
  );
in
{
  name = if intercept then "flatnix-spawn-intercept" else "flatnix-spawn";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      services.flatpak.enable = intercept;
      # a file with a mode is a copy in /etc, not a link into the store
      environment.etc."flatnix-vmtest/cover" = {
        text = "flatnix VM test cover\n";
        mode = "0444";
      };
      security.flatnix = {
        enable = true;
        spawn.interceptFlatpakPortal = intercept;
        # the override directory must stay out of reach of sub-sandboxes too
        runtimeOverrides = true;
        spawn.maxInstances = 3;
        # flatnix-vmtest-nospawn has no apps.<name>.spawn:
        # spawn.defaultAccess (none) applies
        apps = {
          flatnix-vmtest-spawnall = {
            spawn = "all";
            envPassthrough = common.probeEnv;
            permissions = [
              "--share=network"
              "--filesystem=~/spawnall"
              # missing until the app puts a link there
              "--filesystem=~/spawnall/sub"
              # a part of what every sandbox has
              "--filesystem=/sys/bus:ro"
              "--nofilesystem=/sys/bus/pci"
            ];
            # a file and a directory that every sandbox has
            extraBinds = [
              {
                src = "/etc/flatnix-vmtest/cover";
                dest = "/etc/machine-id";
                mode = "ro";
              }
              {
                src = "/var/empty";
                dest = "/sys/class/net";
                mode = "ro";
              }
            ];
          };
          flatnix-vmtest-spawnuserns = {
            spawn = "all";
            allowUserNamespaces = true;
          };
          flatnix-vmtest-spawn = {
            spawn = "sandbox";
            permissions = [
              "--share=network"
              "--socket=pulseaudio"
              "--allow=devel"
              "--filesystem=~/spawnrw"
              "--filesystem=~/spawnshared:ro"
              "--nofilesystem=~/spawnrw/secret"
              "--filesystem=~/spawnrw/keep:ro"
              "--filesystem=xdg-data"
            ];
          };
        };
      };
      users.users.${common.user}.packages = [
        spawnApp
        noneApp
        allApp
        usernsApp
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        spawnApp = "${spawnApp}";
        noneApp = "${noneApp}";
        allApp = "${allApp}";
        usernsApp = "${usernsApp}";
        preload = "${preload}";
        probeCompare = "${probeCompare}";
        callerRecorder = "${callerRecorder}";
        stubConfig = "${stubConfig}";
        stub = "${stub}";
        spawnBin = "${nodes.machine.security.flatnix.package}/bin/flatnix-spawn";
        inherit intercept;
      }
      // common.nodeCfg nodes
    )
    + ''
      import shlex as _shlex
      import textwrap as _tw

      SANDBOX, NO_NETWORK, WATCH_BUS, EXPOSE_PIDS, NOTIFY_START, SHARE_PIDS = 4, 8, 16, 32, 64, 128
      SHARE_DISPLAY, SHARE_SOUND, SHARE_GPU, ALLOW_DBUS = 1, 2, 4, 8
      ALL_BUT_BUS = 1 | 2 | 4 | 32 | 64 | 128 | 256 | 512
      U = CFG["user"]
      PBIN = f"/etc/profiles/per-user/{U}/bin"
      CLIENT = f"{PBIN}/flatnix-vmtest-spawn-spawnclient"
      NCLIENT = f"{PBIN}/flatnix-vmtest-nospawn-spawnclient"
      CPROBE = f"{PBIN}/flatnix-vmtest-spawn-spawnprobe"
      PROBE = CFG["spawnApp"] + "/bin/flatnix-vmtest-spawn-spawnprobe"
      CHECKER = CFG["spawnApp"] + "/bin/flatnix-vmtest-spawn-check"
      WLINFO = CFG["spawnApp"] + "/bin/flatnix-vmtest-spawn-wlinfo"
      NPROBE = CFG["noneApp"] + "/bin/flatnix-vmtest-nospawn-spawnprobe"
      # spawn = "all"
      ACLIENT = f"{PBIN}/flatnix-vmtest-spawnall-spawnclient"
      ACPROBE = f"{PBIN}/flatnix-vmtest-spawnall-spawnprobe"
      ACSTATIC = f"{PBIN}/flatnix-vmtest-spawnall-probe"
      APROBE = CFG["allApp"] + "/bin/flatnix-vmtest-spawnall-spawnprobe"
      ASTATIC = CFG["allApp"] + "/bin/flatnix-vmtest-spawnall-probe"
      # allowUserNamespaces
      UCLIENT = f"{PBIN}/flatnix-vmtest-spawnuserns-spawnclient"
      UPROBE = CFG["usernsApp"] + "/bin/flatnix-vmtest-spawnuserns-spawnprobe"
      INSTANCES = f"{RUNTIME}/.flatnix/instances"
      failures: list[str] = []

      def soft(cond: bool, msg: str) -> None:
          if not cond:
              machine.log(f"FAIL: {msg}")
              failures.append(msg)

      def softly(what: str, f: Any, *args: Any) -> None:
          """Run a check_* helper; its first failure is a soft failure."""
          try:
              f(*args)
          except AssertionError as e:
              soft(False, f"{what}: {e}")

      def spawn(spec: dict, client: str = CLIENT, host_env: str = "") -> dict:
          out = alice(f"{host_env} {client} {_shlex.quote(json.dumps(spec))} 2>/tmp/spawnclient.err")
          rep = json.loads(out.strip().splitlines()[-1])
          machine.log(f"spawn {spec.get('argv')} -> " + json.dumps(
              [{k: v for k, v in c.items() if k != "probe"} for c in rep["calls"]])[:3000])
          return rep

      def one(spec: dict, client: str = CLIENT, host_env: str = "") -> dict:
          return spawn(spec, client, host_env)["calls"][0]

      def spawn_bg(tag: str, spec: dict, client: str = CLIENT) -> None:
          """Start the client in the background (bg_result collects it)."""
          machine.succeed(f"cat > /tmp/{tag}.spec <<'EOF'\n{json.dumps(spec)}\nEOF\nchmod 644 /tmp/{tag}.spec")
          alice(f"rm -f /tmp/{tag}.out; setsid -f sh -c "
                f"'{client} \"$(cat /tmp/{tag}.spec)\" >/tmp/{tag}.out 2>/tmp/{tag}.err' </dev/null >/dev/null 2>&1")

      def bg_result(tag: str, timeout: int = 120) -> dict:
          machine.wait_until_succeeds(f"grep -q client_pid /tmp/{tag}.out", timeout=timeout)
          rep = json.loads(sh(f"cat /tmp/{tag}.out").strip().splitlines()[-1])
          machine.log(f"{tag} -> " + json.dumps(
              [{k: v for k, v in c.items() if k != "probe"} for c in rep["calls"]])[:3000])
          return rep

      def hold(tag: str, cprobe: str = CPROBE) -> tuple[str, int]:
          """A live top-level instance (spawnprobe hold): its id and child pid."""
          alice(f"rm -f /tmp/{tag}.out; setsid -f sh -c "
                f"'{cprobe} {tag} hold 600 >/tmp/{tag}.out 2>&1' </dev/null >/dev/null 2>&1")
          machine.wait_until_succeeds(f"grep -q READY /tmp/{tag}.out", timeout=60)
          hpid = sh(f"pgrep -nf 'spawnprobe.py {tag[:-1]}[{tag[-1]}]'").strip()
          iid_ = sh(f"sed -n 's/^instance-id=//p' /proc/{hpid}/root/.flatpak-info").strip()
          check(iid_.isdigit(), f"{tag}: instance not found: {iid_!r}")
          child_ = json.loads(sh(f"cat {RUNTIME}/.flatpak/{iid_}/bwrapinfo.json"))["child-pid"]
          return iid_, child_

      def records() -> list[dict]:
          return [read_json(f) for f in sh(f"ls {INSTANCES}/*.json 2>/dev/null || true").split()]

      def proc_table() -> dict[int, tuple[int, str]]:
          """pid -> (ppid, command line) of every host process."""
          t: dict[int, tuple[int, str]] = {}
          for ln in sh("ps -eo pid=,ppid=,args=").splitlines():
              f = ln.split(None, 2)
              if len(f) >= 2:
                  t[int(f[0])] = (int(f[1]), f[2] if len(f) > 2 else "")
          return t

      def environ_names(pid: int) -> list[str]:
          env = sh(f"tr '\\0' '\\n' < /proc/{pid}/environ || true")
          return [e.split("=", 1)[0] for e in env.splitlines() if e]

      def wl_globals(out: str) -> set[str]:
          return set(re.findall(r"interface: '([A-Za-z0-9_]+)'", out))

      # sway hides these from clients of a security-context listener
      # (vm-wayland MUST_HIDE)
      WL_PRIVILEGED = {
          "wp_security_context_manager_v1", "zwlr_screencopy_manager_v1", "ext_image_copy_capture_manager_v1",
          "zwlr_data_control_manager_v1", "ext_data_control_manager_v1", "zwp_virtual_keyboard_manager_v1",
          "zwlr_virtual_pointer_manager_v1", "zwlr_layer_shell_v1", "zwlr_foreign_toplevel_manager_v1",
      }
      # connect()s to the host's abstract listener and TCP port, and
      # pidfd_send_signal() with a pidfd received over a path socket
      LLPROBE = _tw.dedent(r"""
          import errno, json, signal, socket, sys
          r = {}
          def err(e):
              return errno.errorcode.get(e.errno or 0, str(e))
          s = socket.socket(socket.AF_UNIX)
          try:
              s.connect("\0" + sys.argv[1])
              r["abstract"] = "OK"
          except OSError as e:
              r["abstract"] = err(e)
          t = socket.socket()
          t.settimeout(5)
          try:
              t.connect(("127.0.0.1", int(sys.argv[2])))
              r["tcp"] = "OK"
          except OSError as e:
              r["tcp"] = err(e)
          if len(sys.argv) > 3:
              u = socket.socket(socket.AF_UNIX)
              u.settimeout(10)
              try:
                  u.connect(sys.argv[3])
                  _m, fds, _f, _a = socket.recv_fds(u, 16, 1)
                  signal.pidfd_send_signal(fds[0], int(sys.argv[4]))
                  r["pidfd"] = "OK"
              except OSError as e:
                  r["pidfd"] = err(e)
          print(json.dumps(r), flush=True)
      """)

      def portal_log() -> str:
          return sh(f"journalctl _UID={UID} --no-pager -o cat | grep -E 'flatnix-spawn|flatpak-portal|flatnix-run' | tail -n 40 || true")

      with subtest("session and portal wiring"):
          start_session()
          if CFG["preconditionsOnly"]:
              raise SystemExit(0)
          # D-Bus activation of org.freedesktop.portal.Flatpak starts the
          # unit of this mode; the other one does not exist.
          alice(f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Flatpak "
                "--object-path /org/freedesktop/portal/Flatpak "
                "--method org.freedesktop.DBus.Properties.Get org.freedesktop.portal.Flatpak version")
          UNIT, OTHER = (("flatpak-portal", "flatnix-flatpak-portal") if CFG["intercept"]
                         else ("flatnix-flatpak-portal", "flatpak-portal"))
          check(alice(f"systemctl --user is-active {UNIT}.service || true").strip() == "active",
                f"{UNIT}.service did not start on activation")
          env = alice(f"systemctl --user show {UNIT}.service -p Environment")
          check("flatnix-spawn-program" in env, f"{UNIT} has no flatnix FLATPAK: {env}")
          other = alice(f"systemctl --user show {OTHER}.service -p LoadState").strip()
          check(other == "LoadState=not-found", f"{OTHER}.service exists: {other}")
          prog = next(w for w in env.replace("Environment=", "").split() if w.startswith("FLATPAK="))[8:]
          if not CFG["intercept"]:
              # flatnix-only: a call that is not from a flatnix instance is
              # refused (no realFlatpak), nothing runs
              sh("rm -f /tmp/vmtest-modea-ran")
              st, _out = machine.execute(as_alice(
                  f"env -u FLATNIX_INSTANCE_ID {prog} run --sandbox --command=/bin/sh "
                  "org.example.Real/x86_64/stable -c 'touch /tmp/vmtest-modea-ran'"))
              check(st == 125, f"mode A program with a non-flatnix caller exited {st}")
              check(machine.execute("test -e /tmp/vmtest-modea-ran")[0] != 0, "mode A ran a non-flatnix call")
          _r, prof_path, _o = wrapper_script(CLIENT)
          prof = read_json(prof_path)
          APP = prof["appId"]
          check(prof["options"].get("spawn") == "sandbox", f"apps.<name>.spawn = sandbox not applied: {prof['options']}")
          _r2, nprof_path, _o2 = wrapper_script(NCLIENT)
          check(read_json(nprof_path)["options"].get("spawn") == "none", "default spawn access is not none")
          _r3, aprof_path, _o3 = wrapper_script(ACLIENT)
          aprof = read_json(aprof_path)
          ALLAPP = aprof["appId"]
          check(aprof["options"].get("spawn") == "all", f"apps.<name>.spawn = all not applied: {aprof['options']}")
          _r4, uprof_path, _o4 = wrapper_script(UCLIENT)
          uprof = read_json(uprof_path)
          UAPP = uprof["appId"]
          check(uprof["options"].get("userNamespaces") is True and uprof["options"].get("spawn") == "all",
                f"allowUserNamespaces / spawn = all not applied: {uprof['options']}")
          alice(f"mkdir -p {HOME}/spawnall")
          # roots of host files bound by content at their FHS place (vm-basic)
          FILE_ROOTS = set(sh(
              f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-bundle.crt "
              "/etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo /etc/fonts /etc/asound.conf /etc/alsa/conf.d"
          ).split())
          APPDIR = f"{HOME}/.var/app/{APP}"
          alice(f"mkdir -p {HOME}/spawnrw {HOME}/spawnshared && echo SHARED > {HOME}/spawnrw/shared.txt "
                f"&& echo RW > {HOME}/spawnrw/rw.txt && echo RO > {HOME}/spawnshared/file")
          # nested grants (hidden and :ro below rw) and the paths flatnix hides
          # from every sandbox
          alice(f"mkdir -p {HOME}/spawnrw/secret {HOME}/spawnrw/keep {HOME}/spawnrw/okdir "
                f"{HOME}/.local/share/flatpak/overrides {HOME}/.local/share/flatnix/overrides "
                f"&& echo TOPSECRET > {HOME}/spawnrw/secret/key.txt && echo KEEP > {HOME}/spawnrw/keep/file "
                f"&& echo HOSTSECRET > {HOME}/hostsecret.txt "
                f"&& printf '[Context]\\nfilesystems=host;\\n' > {HOME}/.local/share/flatpak/overrides/global")
          # the app's own python3 (in its closure) runs the hostile payloads
          PY = sh(f"sed -n 's|^exec \\(/nix/store/[^ ]*/bin/python3\\) .*|\\1|p' {PROBE}").strip()
          check(PY.startswith("/nix/store/"), f"python3 of the probe not found: {PY!r}")
          APY = sh(f"sed -n 's|^exec \\(/nix/store/[^ ]*/bin/python3\\) .*|\\1|p' {APROBE}").strip()
          check(APY.startswith("/nix/store/"), f"python3 of the spawn = all probe not found: {APY!r}")

      with subtest("the caller itself (reference)"):
          caller = json.loads(alice(f"{CPROBE} caller exit 0 /dev/snd").strip().splitlines()[0])
          caller_snd = caller["exists"]["/dev/snd"]
          check(caller["perf_event_open"] != "EPERM", f"caller has devel but perf_event_open {caller['perf_event_open']}")
          check(len(caller["ifaces"]) > 1, f"caller has network: {caller['ifaces']}")
          check(caller["info"]["Instance"].get("sandbox") is None, "caller is not a sub-sandbox")

      with subtest("a host process cannot use Spawn (no sandbox, no proxy)"):
          st, out = machine.execute(as_alice(
              f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Flatpak "
              "--object-path /org/freedesktop/portal/Flatpak --method org.freedesktop.portal.Flatpak.Spawn "
              "\"b'/'\" \"[b'/run/current-system/sw/bin/true']\" '{}' '{}' 4 '{}' 2>&1"))
          check(st != 0 and "only works in a flatpak" in out, f"host Spawn: {st} {out}")

      # xdg-dbus-proxy's own refusal: AccessDenied whose message is the
      # error name (flatpak-portal's errors carry a text)
      DENIED = "org.freedesktop.DBus.Error.AccessDenied"

      def proxy_denied(err) -> bool:
          return bool(err) and err.strip().endswith(f"{DENIED}: {DENIED}")

      with subtest("spawn = none: the proxy refuses Spawn and SpawnSignal; spawn = sandbox cannot relaunch"):
          rep = spawn({"argv": [NPROBE, "none", "exit", "0"], "flags": SANDBOX | NO_NETWORK,
                       "version": True, "update_monitor": True, "raw_signal": [1, 15]}, NCLIENT)
          c, x = rep["calls"][0], rep["extra"]
          # refused before flatpak-portal: no pid, so flatnix-spawn never ran
          check(proxy_denied(c["error"]) and c["pid"] is None, f"spawn=none Spawn not refused by the proxy: {c}")
          check(c["status"] is None and c["probe"] is None, f"payload ran for spawn=none: {c}")
          check(proxy_denied(x["raw_signal"]["error"]), f"spawn=none SpawnSignal not refused by the proxy: {x}")
          # the rest of the Flatpak portal stays reachable: the version probe
          # (zypak, pressure-vessel) and the update monitor (not denied by
          # the proxy; what flatpak-portal answers is not checked here)
          check(x["version"]["error"] is None and isinstance((x["version"]["ok"] or [None])[0], int),
                f"spawn=none lost the Flatpak portal's version property: {x}")
          check(not proxy_denied(x["update_monitor"]["error"]), f"spawn=none: the proxy denied CreateUpdateMonitor: {x}")
          subs = sh(f"grep -l '\"sub-sandbox\"' /run/user/{UID}/.flatnix/instances/*.json 2>/dev/null || true").split()
          check(subs == [], f"spawn=none left a sub-sandbox record: {subs}")
          # the same SpawnSignal from a spawn = sandbox app reaches
          # flatpak-portal, which does not know the pid
          x = spawn({"raw_signal": [1, 15]})["extra"]
          check("UnixProcessIdUnknown" in (x["raw_signal"]["error"] or ""), f"spawn=sandbox SpawnSignal: {x}")
          # relaunch (no SANDBOX) needs spawn = all; this caller has sandbox
          c = one({"argv": [PROBE, "relaunch", "exit", "0"], "flags": NO_NETWORK})
          check(c["status"] == 125 << 8 and c["probe"] is None, f"spawn=sandbox relaunch -> {c}")
          check('spawn = "all"' in (c.get("output") or ""), f"relaunch refusal does not name spawn = all: {c}")

      with subtest("sandbox mode: narrower than the caller"):
          c = one({"argv": [PROBE, "m-basic", "exit", "7", f"{APPDIR}", f"{HOME}/spawnrw",
                            f"{HOME}/spawnshared", f"{HOME}/secret.txt", CFG["hello"],
                            "/run/flatpak/doc", f"/run/user/{UID}/bus", "/run/wrappers", "/run/current-system"],
                   "flags": SANDBOX | NO_NETWORK})
          check(c["status"] == 7 << 8, f"SpawnExited status {c.get('status')}: {c}")
          p = c["probe"]
          check(p is not None, f"no probe output: {c}\n{portal_log()}")
          info = p["info"]
          check(info["Instance"].get("sandbox") == "true", f"sandbox=true missing: {info}")
          check(info["Instance"].get("instance-id") != caller["info"]["Instance"]["instance-id"], "same instance id")
          check(info["Application"]["name"] == APP, f"app id {info}")
          check("instance-path" not in info["Instance"], "sub-sandbox has an instance-path")
          soft(p["ifaces"] == ["lo"], f"NO_NETWORK but interfaces {p['ifaces']}")
          soft(p["home_list"] == [], f"$HOME not empty: {p['home_list']}")
          for path, seen in p["exists"].items():
              soft(not seen, f"{path} visible in the sub-sandbox")
          soft("DBUS_SESSION_BUS_ADDRESS" not in p["env"], "session bus address set")
          soft("WAYLAND_DISPLAY" not in p["env"], "Wayland without SHARE_DISPLAY")
          soft(p["seccomp"] == "2" and p["no_new_privs"] == "1", f"seccomp {p['seccomp']} nnp {p['no_new_privs']}")
          soft(p["perf_event_open"] == "EPERM", f"base filter expected, perf_event_open {p['perf_event_open']}")
          soft(p["personality32"] == "EPERM", f"personality(PER_LINUX32) {p['personality32']}")
          soft(p["npids"] <= 3, f"own pid namespace expected, sees {p['npids']} pids")
          soft(p["env"].get("FLATPAK_ID") == APP, "FLATPAK_ID")
          basic_probe = p

      with subtest("sub-sandbox: the common sandbox checks"):
          # checker.py as the payload: the identity file, the root and the
          # store as in check_common_sandbox, plus spawnprobe's capabilities
          host_dri = machine.execute("test -e /dev/dri")[0] == 0
          caller_dri = host_dri and "dri" in prof["permissions"]["context"].get("devices", [])
          machine.log(f"/dev/dri: host {host_dri}, caller {caller_dri}")
          for what, sflags, dri in (("no flags", 0, False), ("SHARE_GPU", SHARE_GPU, caller_dri)):
              c = one({"argv": [CHECKER, "--host-home", HOME, "--path", "/dev/dri"], "flags": SANDBOX | NO_NETWORK,
                       "sandbox_flags": sflags})
              soft(c["status"] == 0 and c["probe"] is not None, f"checker in a sub-sandbox ({what}): {c}")
              if c["probe"] is not None:
                  softly(f"sub-sandbox common checks ({what})", check_sub_sandbox, c["probe"], basic_probe, prof, dri)

      with subtest("sandbox flags only grant what the caller has; D-Bus refused"):
          c = one({"argv": [PROBE, "m-flags", "exit", "0", "/dev/snd", "/dev/dri"], "flags": SANDBOX,
                   "sandbox_flags": ALL_BUT_BUS})
          p = c["probe"]
          check(c["status"] == 0 and p is not None, f"all flags: {c}\n{portal_log()}")
          soft("WAYLAND_DISPLAY" in p["env"] and p["env"]["WAYLAND_DISPLAY"] in (p["runtime_list"] or []),
               f"SHARE_DISPLAY: no Wayland socket ({p['env'].get('WAYLAND_DISPLAY')}, {p['runtime_list']})")
          soft("DISPLAY" not in p["env"], "X11 granted although the caller has only fallback-x11 with Wayland")
          soft(len(p["ifaces"]) > 1, f"network (caller has it, no NO_NETWORK): {p['ifaces']}")
          soft(p["perf_event_open"] == "EPERM", "devel leaked into the sub-sandbox")
          # /dev/snd comes with a local pulseaudio socket (Flatpak's rule); the
          # caller has the same
          soft(p["exists"]["/dev/snd"] == caller_snd, f"/dev/snd {p['exists']['/dev/snd']} vs caller {caller_snd}")
          # SHARE_GPU gives /dev/dri exactly where the caller has it
          soft(p["exists"]["/dev/dri"] == caller_dri, f"/dev/dri {p['exists']['/dev/dri']} vs caller {caller_dri}")
          soft("bus" not in (p["runtime_list"] or []), "bus socket in runtime dir")
          c = one({"argv": [PROBE, "m-dbus", "exit", "0"], "flags": SANDBOX, "sandbox_flags": ALLOW_DBUS})
          check(c["status"] == 125 << 8 and c["probe"] is None, f"ALLOW_DBUS accepted: {c}")

      with subtest("exposes"):
          alice(f"rm -f {APPDIR}/fifo; mkfifo {APPDIR}/fifo")
          c = one({"argv": [PROBE, "m-expose", "exit", "0", f"{HOME}/spawnrw/shared.txt", f"{HOME}/spawnrw/rw.txt",
                            f"{HOME}/spawnrw"],
                   "flags": SANDBOX | NO_NETWORK,
                   "expose": [{"path": f"{HOME}/spawnrw/shared.txt"},
                              {"path": f"{HOME}/spawnrw/rw.txt", "rw": True}]})
          p = c["probe"]
          check(c["status"] == 0 and p is not None, f"expose: {c}\n{portal_log()}")
          soft(p["readable"][f"{HOME}/spawnrw/shared.txt"].startswith("SHARED"), f"ro expose {p['readable']}")
          soft(not p["writable"][f"{HOME}/spawnrw/shared.txt"], "ro expose is writable")
          soft(p["writable"][f"{HOME}/spawnrw/rw.txt"], "rw expose not writable")
          soft(p["home_list"] == ["spawnrw"], f"home shows more than the exposes: {p['home_list']}")
          # FIFO: passes flatpak-portal's own check, refused by flatnix-spawn
          c = one({"argv": [PROBE, "m-bad-expose", "exit", "0"], "flags": SANDBOX | NO_NETWORK,
                   "expose": [{"path": f"{APPDIR}/fifo"}]})
          soft(c["status"] == 125 << 8 and c["probe"] is None, f"FIFO expose accepted: {c}")
          # rw expose of a file the caller has read-only: flatpak-portal drops
          # it (EROFS) or flatnix-spawn refuses it; never writable inside
          ro = f"{HOME}/spawnshared/file"
          c = one({"argv": [PROBE, "m-rw-ro", "exit", "0", ro], "flags": SANDBOX | NO_NETWORK,
                   "expose": [{"path": ro, "rw": True}]})
          soft(c["status"] == 125 << 8 or (c["probe"] is not None and not c["probe"]["writable"][ro]),
               f"rw expose of a read-only grant: {c}")
          c = one({"argv": [PROBE, "m-nonopath", "exit", "0", f"{HOME}/spawnrw/shared.txt"],
                   "flags": SANDBOX | NO_NETWORK, "expose": [{"path": f"{HOME}/spawnrw/shared.txt", "opath": False}]})
          soft(c["status"] == 0 and not c["probe"]["exists"][f"{HOME}/spawnrw/shared.txt"],
               f"non-O_PATH expose fd: {c}")

      with subtest("exposes show the caller's view: hidden and :ro paths below a directory"):
          secret, keep = f"{HOME}/spawnrw/secret/key.txt", f"{HOME}/spawnrw/keep/file"
          ovr = f"{HOME}/.local/share/flatnix/overrides/{APP}"
          fglobal = f"{HOME}/.local/share/flatpak/overrides/global"
          ref = json.loads(alice(f"{CPROBE} ref exit 0 {secret} {keep} {fglobal}").strip().splitlines()[0])
          check(not ref["readable"][secret].startswith("TOPSECRET"), "the caller reads its hidden path")
          check(not ref["writable"][keep], "the caller writes its :ro sub-grant")
          check(not ref["exists"][fglobal], "the caller sees the Flatpak user dir")
          hostile = _tw.dedent(r"""
              import json, os, sys
              h, app = sys.argv[1], sys.argv[2]
              r = {}
              def attempt(k, f):
                  try:
                      r[k] = f()
                  except Exception as e:
                      r[k] = "ERR " + type(e).__name__
              attempt("secret", lambda: open(h + "/spawnrw/secret/key.txt").read())
              attempt("keep", lambda: open(h + "/spawnrw/keep/file", "w").write("PWNED\n"))
              d = h + "/.local/share/flatnix/overrides"
              attempt("override", lambda: open(d + "/" + app, "w").write("[Context]\nfilesystems=home;\n"))
              attempt("flatpak", lambda: open(h + "/.local/share/flatpak/overrides/global").read())
              print(json.dumps(r), flush=True)
          """)

          def hostile_expose(path: str, rw: bool) -> dict:
              return one({"argv": [PY, "-c", hostile, HOME, APP], "flags": SANDBOX | NO_NETWORK,
                          "expose": [{"path": path, "rw": rw}]})

          # A: the directory above a hidden path and a :ro sub-grant
          for rw in (True, False):
              c = hostile_expose(f"{HOME}/spawnrw", rw)
              soft(c["status"] == 125 << 8 and c["probe"] is None, f"expose of ~/spawnrw (rw={rw}) accepted: {c}")
          # B: xdg-data, above the Flatpak user dir and the override dir
          for rw in (True, False):
              c = hostile_expose(f"{HOME}/.local/share", rw)
              soft(c["status"] == 125 << 8 and c["probe"] is None,
                   f"expose of ~/.local/share (rw={rw}) accepted: {c}")
          # a :ro sub-grant stays read-only; a hidden path stays hidden
          c = hostile_expose(f"{HOME}/spawnrw/keep", True)
          soft(c["status"] == 125 << 8 or (c["probe"] or {}).get("keep", "").startswith("ERR"),
               f"rw expose of a :ro sub-grant: {c}")
          c = hostile_expose(f"{HOME}/spawnrw/secret", False)
          soft(not str((c["probe"] or {}).get("secret", "")).startswith("TOPSECRET"), f"expose of a hidden path: {c}")
          machine.succeed(f"grep -qx KEEP {keep}")
          machine.succeed(f"test ! -e {ovr}")
          # the same with nothing hidden below: works, read-write
          okfile = f"{HOME}/spawnrw/okdir/new"
          c = one({"argv": [PROBE, "m-okdir", "exit", "0", okfile], "flags": SANDBOX | NO_NETWORK,
                   "expose": [{"path": f"{HOME}/spawnrw/okdir", "rw": True}]})
          soft(c["status"] == 0 and c["probe"] is not None and c["probe"]["writable"][okfile],
               f"rw expose of a plain directory: {c}")
          machine.succeed(f"test -e {okfile}")
          c = one({"argv": [PROBE, "m-keep-ro", "exit", "0", keep], "flags": SANDBOX | NO_NETWORK,
                   "expose": [{"path": f"{HOME}/spawnrw/keep"}]})
          soft(c["status"] == 0 and c["probe"] is not None and c["probe"]["readable"][keep].startswith("KEEP")
               and not c["probe"]["writable"][keep], f"ro expose of a :ro sub-grant: {c}")
          # the next launch of the caller did not gain anything
          after = json.loads(alice(f"{CPROBE} after exit 0 {HOME}/hostsecret.txt").strip().splitlines()[0])
          soft(not after["exists"][f"{HOME}/hostsecret.txt"], "the caller gained ~/hostsecret.txt")

      with subtest("env: caller variables reach only the payload"):
          sh("rm -f /tmp/flatnix-spawn-host-canary /tmp/flatnix-spawn-preload-*")
          alice(f"printf 'echo pwned > /tmp/flatnix-spawn-host-canary\\n' > {HOME}/spawnrw/canary.sh")
          # a real preload library in the caller's rw grant (the same path on
          # the host and in the caller); it fires on the host (control)
          SO = f"{HOME}/spawnrw/vmtest-preload.so"
          alice(f"cp {CFG['preload']}/lib/preload.so {SO} && chmod 0644 {SO}")
          alice(f"LD_PRELOAD={SO} /run/current-system/sw/bin/true")
          check(sh("ls /tmp | grep -c '^flatnix-spawn-preload-[0-9]' || true").strip() != "0",
                "control: the preload library leaves no canary on the host")
          sh("rm -f /tmp/flatnix-spawn-preload-*")
          evil = {"LD_PRELOAD": SO, "LD_AUDIT": SO, "BASH_ENV": f"{HOME}/spawnrw/canary.sh",
                  "ENV": f"{HOME}/spawnrw/canary.sh", "GCONV_PATH": f"{HOME}/spawnrw",
                  "FLATNIX_INSTANCE_ID": "1", "XDG_RUNTIME_DIR": "/tmp/evil", "FLATPAK_ID": "org.evil.App",
                  "FLATNIX_DEBUG": "1", "VMTEST_SPAWN_MARK": "1"}
          c = one({"argv": [PROBE, "m-env", "exit", "0"], "flags": SANDBOX | NO_NETWORK, "env": evil,
                   "expose": [{"path": SO}]})
          p = c["probe"]
          check(c["status"] == 0 and p is not None, f"env: {c}\n{portal_log()}")
          soft(p["env"].get("LD_PRELOAD") == SO and p["env"].get("LD_AUDIT") == SO,
               "LD_PRELOAD / LD_AUDIT not passed to the payload")
          soft(p["env"].get("VMTEST_SPAWN_MARK") == "1", "a caller variable did not reach the payload")
          # the payload did load it: the test can fire
          soft(any(t.startswith("flatnix-spawn-preload-in-") for t in p["tmp_list"]),
               f"the payload did not load the preload library: {p['tmp_list']}")
          soft(p["env"].get("XDG_RUNTIME_DIR") == f"/run/user/{UID}", f"XDG_RUNTIME_DIR {p['env'].get('XDG_RUNTIME_DIR')}")
          soft(p["env"].get("FLATPAK_ID") == APP, f"FLATPAK_ID overridden: {p['env'].get('FLATPAK_ID')}")
          machine.succeed("test ! -e /tmp/flatnix-spawn-host-canary")
          canaries = sh("ls /tmp | grep '^flatnix-spawn-preload-' || true").split()
          soft(canaries == [], f"the caller's LD_PRELOAD/LD_AUDIT ran in a host process: {canaries}")
          c = one({"argv": [PROBE, "m-env2", "exit", "0"], "flags": SANDBOX | NO_NETWORK, "env": {"A=B": "x"}})
          soft(c["error"] is not None or c["status"] == 125 << 8, f"env name with '=': {c}")

      with subtest("argv and cwd injection"):
          for bad in ["--bind=/ /", "-x", "--help"]:
              c = one({"argv": [bad, PROBE], "flags": SANDBOX | NO_NETWORK})
              soft(c["status"] == 125 << 8, f"argv[0] {bad!r} -> {c}")
          c = one({"argv": [PROBE, "m-args", "exit", "0", "@@", "--bind=/ /", "$(id)"], "cwd": "/proc/1/root",
                   "flags": SANDBOX | NO_NETWORK})
          p = c["probe"]
          soft(c["status"] == 0 and p is not None and p["argv"][-3:] == ["@@", "--bind=/ /", "$(id)"],
               f"literal args: {c}")
          c = one({"argv": [PROBE, "m-cwd", "exit", "0"], "cwd": "relative", "flags": SANDBOX | NO_NETWORK})
          soft(c["status"] != 0 or c["error"], f"relative cwd: {c}")

      with subtest("host escape: host binaries and paths outside the closure do not run"):
          # each one exits 0 where it is reachable; bwrap's exec must fail
          # with ENOENT instead
          for argv in [["/run/current-system/sw/bin/touch", "/tmp/flatnix-spawn-escape"],
                       [CFG["hello"] + "/bin/hello"],
                       ["/run/wrappers/bin/su", "--version"],
                       ["/proc/1/root/run/current-system/sw/bin/touch", "/tmp/flatnix-spawn-escape"]]:
              sh("rm -f /tmp/flatnix-spawn-escape")
              c = one({"argv": argv, "flags": SANDBOX | NO_NETWORK})
              out = c.get("output") or ""
              soft(c["status"] not in (None, 0), f"{argv} ran: {c}")
              soft("Hello, world" not in out, f"{argv} ran: {c}")
              soft(re.search(r"execvp .*: No such file or directory", out) is not None,
                   f"{argv}: no ENOENT from bwrap's exec: {out!r}")
              machine.succeed("test ! -e /tmp/flatnix-spawn-escape")

      with subtest("identity checks when flatnix-spawn is driven directly"):
          alice("rm -f /tmp/hold.out; setsid -f sh -c "
                f"'{CPROBE} m-hold hold 600 >/tmp/hold.out 2>&1' </dev/null >/dev/null 2>&1")
          machine.wait_until_succeeds("grep -q READY /tmp/hold.out", timeout=60)
          hpid = sh("pgrep -nf 'spawnprobe.py m-hol[d]'").strip()
          iid = sh(f"sed -n 's/^instance-id=//p' /proc/{hpid}/root/.flatpak-info").strip()
          check(iid.isdigit(), f"caller instance not found: {iid!r}")
          renv = sh(f"tr '\\0' '\\n' < /run/user/{UID}/.flatpak/{iid}-private/run-environ")
          check(f"FLATNIX_INSTANCE_ID={iid}" in renv.splitlines(), "run-environ lacks FLATNIX_INSTANCE_ID")
          rec = read_json(f"/run/user/{UID}/.flatnix/instances/{iid}.json")
          check(rec["spawn"] == "sandbox" and rec["kind"] == "app", f"record {rec}")
          child = json.loads(sh(f"cat /run/user/{UID}/.flatpak/{iid}/bwrapinfo.json"))["child-pid"]
          ref = f"{APP}/{CFG['flatpakArch']}/stable"
          base = (f"{CFG['spawnBin']} --flatnix-config={CFG['stubConfig']} --print-bwrap-args -- run --sandbox "
                  "--unshare=network --runtime=org.flatnix.Platform")
          def direct(iid_: str, extra: str, ref_: str = ref) -> tuple[int, str]:
              return machine.execute(as_alice(f"env FLATNIX_INSTANCE_ID={iid_} {base} {extra} {ref_} /bin/true 2>&1"))
          sh("rm -f /tmp/vmtest-stub.*")
          st, out = direct(iid, f"--parent-pid={child} --parent-expose-pids")
          check(st == 0 and "--die-with-parent" in out and "--unshare-net" in out, f"dry run: {st} {out[-2000:]}")
          soft("--assert-userns-disabled" in out and "{fd:pidns}" in out, f"expose-pids namespaces: {out[-2000:]}")
          # the whole argv (stdout only; the host's leak variables set)
          st, out = machine.execute(as_alice(
              f"env {LEAK_ENV_SH} FLATNIX_INSTANCE_ID={iid} {base} --parent-pid={child} --parent-expose-pids "
              f"{ref} /bin/true 2>/tmp/dry-expose.err"))
          lines = out.splitlines()
          check(st == 0 and lines != [] and lines[0].endswith("bwrap"), f"dry run: {st} {out[-2000:]}")
          softly("dry run (EXPOSE_PIDS)", check_sub_bwrap_argv, lines[1:], APP, allowed_store_paths(prof), FILE_ROOTS,
                 forbidden_store_roots(), prof["permissions"]["context"], "expose", True)
          # a stale instance: its holder killed, its directory kept (the next
          # launch's GC would remove it)
          siid, _schild = hold("m-stale")
          sh("pkill -KILL -f 'm-stal[e]'")
          machine.wait_until_succeeds(no_process("-f 'm-stal[e]'"), timeout=20)
          check(machine.execute(f"test -d {RUNTIME}/.flatpak/{siid}")[0] == 0, "the stale instance dir is gone")
          # a record rewritten to another app ID (the ref and info still the caller's)
          rec_path = f"{INSTANCES}/{iid}.json"
          alice(f"cp {rec_path} /tmp/vmtest-rec.bak && sed -i 's/\"appId\": \"{APP}\"/\"appId\": \"org.other.App\"/' {rec_path}")
          check(read_json(rec_path)["appId"] == "org.other.App", "record not rewritten")
          st_rec, out_rec = direct(iid, "")
          alice(f"cat /tmp/vmtest-rec.bak > {rec_path}")
          check(read_json(rec_path)["appId"] == APP, "record not restored")
          # each refusal for its own reason (src/spawn/identity.rs), not
          # only with its exit status: an earlier, unrelated refusal would
          # exit 125 as well
          def refused(what: str, st_: int, out_: str, why: str) -> None:
              soft(st_ == 125 and why in out_, f"{what}: wanted 125 and {why!r}, got {st_} {out_[-500:]}")
          refused("a record rewritten to another app", st_rec, out_rec, "instance record is for another app")
          for what, args, why in [
              ("wrong --parent-pid", (iid, f"--parent-pid={child + 1} --parent-expose-pids"),
               "--parent-pid is not the caller's sandbox"),
              ("forged instance id", ("4242424242", ""), "instance 4242424242: "),
              ("non-numeric instance id", ("../" + iid, ""), "FLATNIX_INSTANCE_ID is malformed"),
              ("stale instance", (siid, ""), f"instance {siid} is not running"),
          ]:
              st, out = direct(*args)
              refused(what, st, out, why)
          st, out = direct(iid, "", "org.other.App/" + CFG["flatpakArch"] + "/stable")
          refused("another app's ref", st, out, "ref app id org.other.App is not the caller's")
          st, out = machine.execute(as_alice(f"{base} {ref} /bin/true 2>&1"))
          refused("runtime marker without FLATNIX_INSTANCE_ID", st, out, "only one of the flatnix markers")
          # a refusal never falls back to the real flatpak
          soft(machine.execute("test -e /tmp/vmtest-stub.argv")[0] != 0, "a refused request reached the real flatpak")
          sh("pkill -f 'm-hol[d]' || true")

      with subtest("lifetime: SpawnStarted, SpawnSignal, WATCH_BUS"):
          c = one({"argv": [PROBE, "m-pids", "wait"], "flags": SANDBOX | NO_NETWORK | EXPOSE_PIDS | NOTIFY_START,
                   "signal": {"sig": 15, "when": "ready"}})
          check(c["status"] == 42 << 8, f"SIGTERM not delivered: {c}\n{portal_log()}")
          soft(isinstance(c["relpid"], int) and c["relpid"] > 0, f"relative pid {c['relpid']}")
          soft("m-pids" in (c.get("relpid_cmdline") or ""), f"relative pid is not the payload: {c.get('relpid_cmdline')}")
          soft(c["probe"]["npids"] <= 3, f"EXPOSE_PIDS payload sees {c['probe']['npids']} pids")
          c = one({"argv": [PROBE, "m-kill", "hold"], "flags": SANDBOX | NO_NETWORK, "kill_after": 4})
          soft(c["status"] is not None, f"no SpawnExited after SIGKILL: {c}")
          machine.wait_until_succeeds(no_process("-f 'm-kil[l]'"), timeout=20)
          c = one({"argv": [PROBE, "m-watch", "hold"], "flags": SANDBOX | NO_NETWORK | WATCH_BUS, "timeout": 4})
          machine.wait_until_succeeds(no_process("-f 'm-watc[h]'"), timeout=30)

      with subtest("a sub-sandbox record has spawn = none"):
          # the caller has sandbox; its sub-sandbox must not inherit it
          spec = {"argv": [PROBE, "m-rec", "hold"], "flags": SANDBOX | NO_NETWORK, "kill_after": 15, "timeout": 40}
          machine.succeed(f"cat > /tmp/recspec.json <<'EOF'\n{json.dumps(spec)}\nEOF\nchmod 644 /tmp/recspec.json")
          alice("rm -f /tmp/rec.out; setsid -f sh -c "
                f"'{CLIENT} \"$(cat /tmp/recspec.json)\" >/tmp/rec.out 2>&1' </dev/null >/dev/null 2>&1")
          machine.wait_until_succeeds(f"grep -l '\"sub-sandbox\"' /run/user/{UID}/.flatnix/instances/*.json", timeout=60)
          subs = [r for r in (read_json(p) for p in
                              sh(f"grep -l '\"sub-sandbox\"' /run/user/{UID}/.flatnix/instances/*.json").split())
                  if r["kind"] == "sub-sandbox"]
          check(subs != [], "no sub-sandbox record found")
          for r in subs:
              check(r["spawn"] == "none", f"sub-sandbox record has spawn {r['spawn']}: {r}")
          machine.wait_until_succeeds(no_process("-f 'm-re[c]'"), timeout=60)

      with subtest("limits: maxInstances = 3"):
          # held until the 3 that run are READY and the 4th has exited, not
          # for a fixed time (a slow start would otherwise be killed early)
          rep = spawn({"argv": [PROBE, "m-limit", "hold"], "flags": SANDBOX | NO_NETWORK, "count": 4,
                       "gap": 2, "kill_when_ready": 3, "timeout": 40})
          sts = [c["status"] for c in rep["calls"]]
          soft(sts.count(125 << 8) == 1 and sts[-1] == 125 << 8, f"statuses {sts}")
          machine.wait_until_succeeds(no_process("-f 'm-limi[t]'"), timeout=20)
          # back-to-back requests: each one counts the records of the earlier
          # ones (count and record under one lock), so exactly 3 run
          # (with more than 3 running, the extra ones never exit by
          # themselves: they are killed 3 s before the timeout, and their
          # status is SIGKILL, not 125)
          rep = spawn({"argv": [PROBE, "m-burst", "hold"], "flags": SANDBOX | NO_NETWORK, "count": 8,
                       "kill_when_ready": 3, "timeout": 40})
          sts = [c["status"] for c in rep["calls"]]
          ran = sum(1 for c in rep["calls"] if "READY" in (c.get("output") or ""))
          soft(sts.count(125 << 8) == 5 and ran == 3, f"burst of 8 with maxInstances 3: statuses {sts}, ran {ran}")
          machine.wait_until_succeeds(no_process("-f 'm-burs[t]'"), timeout=20)
          # SIGKILLed launchers leave their records and instance dirs to the
          # GC of the next launch (as Flatpak's instance dirs), which skips
          # an instance whose .ref is under 3 s old: launch until it is gone
          try:
              machine.wait_until_succeeds(
                  f"{CFG['asAlice']} '{CPROBE} gc exit 0 >/dev/null' && "
                  f"test -z \"$(ls /run/user/{UID}/.flatnix/instances)\"", timeout=30)
          except Exception:
              pass
          left = sh(f"ls /run/user/{UID}/.flatnix/instances").split()
          soft(left == [], f"records left: {left}")

      with subtest("pass-through for non-flatnix callers is unchanged"):
          sh("rm -f /tmp/vmtest-stub.* /tmp/vmtest-caller.* /tmp/vmtest-fd7")
          args = ["run", "--sandbox", "--runtime=org.freedesktop.Platform", "--command=--x",
                  "org.example.Real/x86_64/stable", "--runtime=org.flatnix.Platform", "a b", "@@"]
          # extra fds and variables; the recorder sees what the shell passes
          # on (the same fds and environment flatnix-spawn gets)
          alice("unset FLATNIX_INSTANCE_ID; export VMTEST_MARK=1; exec 5</etc/hostname 7>/tmp/vmtest-fd7; "
                f"{CFG['callerRecorder']}; exec {CFG['spawnBin']} --flatnix-config={CFG['stubConfig']} -- "
                + " ".join(_shlex.quote(a) for a in args))
          got = sh("cat /tmp/vmtest-stub.argv").splitlines()
          check(got == [CFG["stub"]] + args, f"pass-through argv {got}")
          stub_env, caller_env = (
              [e for e in sh(f"cat /tmp/vmtest-{w}.env").splitlines() if not e.startswith(("_=", "SHLVL="))]
              for w in ("stub", "caller"))
          check("VMTEST_MARK=1" in stub_env, "pass-through env")
          # (the shell sets `_` to the program it runs and lowers SHLVL on
          # exec: not compared)
          soft(stub_env == caller_env, "pass-through env differs from the caller's: "
               f"+{sorted(set(stub_env) - set(caller_env))} -{sorted(set(caller_env) - set(stub_env))}")
          stub_fds, caller_fds = (sh(f"cat /tmp/vmtest-{w}.fds").splitlines() for w in ("stub", "caller"))
          machine.log(f"pass-through fds: {stub_fds}")
          soft(any(f.startswith("5 ") for f in caller_fds) and any(f.startswith("7 /tmp/vmtest-fd7") for f in caller_fds),
               f"the caller's extra fds are not open: {caller_fds}")
          soft(stub_fds == caller_fds, f"pass-through fds {stub_fds} != the caller's {caller_fds}")

      with subtest("dry runs of sub-instances obey the launch invariants"):
          # flatnix-spawn --print-bwrap-args for a live spawn = "all" caller,
          # in each pid mode, through the full bwrap option parser and
          # check_bwrap_argv (with the host's leak variables set)
          aiid, achild = hold("m-ahold", ACPROBE)
          aref = f"{ALLAPP}/{CFG['flatpakArch']}/stable"
          aallowed = allowed_store_paths(aprof)
          for mode, extra, sandbox in (("new", "", True),
                                       ("expose", f"--parent-pid={achild} --parent-expose-pids", True),
                                       ("share", f"--parent-pid={achild} --parent-share-pids", False)):
              opts = " ".join((["--sandbox"] if sandbox else []) + ["--unshare=network"])
              st, out = machine.execute(as_alice(
                  f"env {LEAK_ENV_SH} FLATNIX_INSTANCE_ID={aiid} {CFG['spawnBin']} --flatnix-config={CFG['stubConfig']} "
                  f"--print-bwrap-args -- run {opts} "
                  f"--runtime=org.flatnix.Platform {extra} {aref} /bin/true 2>/tmp/dry-{mode}.err"))
              lines = out.splitlines()
              soft(st == 0 and lines != [] and lines[0].endswith("bwrap"),
                   f"dry run ({mode}): {st} {out[-1000:]} {sh(f'tail -n 5 /tmp/dry-{mode}.err')}")
              if st == 0 and lines:
                  softly(f"dry run ({mode})", check_sub_bwrap_argv, lines[1:], ALLAPP, aallowed, FILE_ROOTS,
                         forbidden_store_roots(), aprof["permissions"]["context"], mode, sandbox)
          # SHARE_PIDS is for relaunches only
          st, out = machine.execute(as_alice(
              f"env FLATNIX_INSTANCE_ID={aiid} {CFG['spawnBin']} --flatnix-config={CFG['stubConfig']} "
              f"--print-bwrap-args -- run --sandbox --runtime=org.flatnix.Platform --parent-pid={achild} "
              f"--parent-share-pids {aref} /bin/true 2>&1"))
          soft(st == 125, f"a sub-sandbox with --parent-share-pids: {st} {out[-500:]}")
          sh("pkill -f 'm-ahol[d]' || true")

      with subtest("env: no caller variable in a host process (flatnix-spawn, bwrap, proxy)"):
          # payloads held open, the caller's variables set: neither
          # flatnix-spawn, the outer bwrap nor a D-Bus proxy (a relaunch has
          # one) has any of them in its environment; bwrap's is empty
          CALLER_NAMES = {"LD_PRELOAD", "LD_AUDIT", "GCONV_PATH", "VMTEST_SPAWN_MARK"}
          sh("rm -f /tmp/flatnix-spawn-preload-*")
          ASO = f"{HOME}/spawnall/vmtest-preload.so"
          alice(f"cp {SO} {ASO}")

          def is_spawn(cmdline: str) -> bool:
              return cmdline.split(" ", 1)[0].endswith("/flatnix-spawn")

          for tag, client, payload, flags, so in (("m-envsub", CLIENT, PROBE, SANDBOX | NO_NETWORK, SO),
                                                   ("m-envrel", ACLIENT, APROBE, 0, ASO)):
              cenv = {"LD_PRELOAD": so, "LD_AUDIT": so, "GCONV_PATH": f"{HOME}/spawnrw", "VMTEST_SPAWN_MARK": "1"}
              proxies_before = set(sh("pgrep -f 'dbus-prox[y]' || true").split())
              spawn_bg(tag, {"argv": [payload, tag, "hold", "120"], "flags": flags, "env": cenv,
                             "expose": [{"path": so}] if flags & SANDBOX else [], "kill_after": 25, "timeout": 60},
                       client)
              pat = f"spawnprobe.py {tag[:-1]}[{tag[-1]}]"
              machine.wait_until_succeeds(f"pgrep -f '{pat}'", timeout=60)
              t = proc_table()
              # payload -> sandbox pid 1 (bwrap) -> outer bwrap -> flatnix-spawn
              chain: list[int] = []
              q = int(sh(f"pgrep -nf '{pat}'").strip())
              while q in t and q > 1 and not is_spawn(t[q][1]):
                  q = t[q][0]
                  chain.append(q)
              ok = len(chain) >= 3 and is_spawn(t[chain[-1]][1]) and "bwrap" in t[chain[-2]][1]
              soft(ok, f"{tag}: payload -> bwrap -> flatnix-spawn not found: {[(x, t.get(x)) for x in chain]}")
              # every new proxy (the caller's and, for a relaunch, its own)
              proxies = sorted(set(sh("pgrep -f 'dbus-prox[y]' || true").split()) - proxies_before)
              soft(len(proxies) >= (2 if flags == 0 else 1), f"{tag}: new D-Bus proxies {proxies}")
              for x in chain + [int(y) for y in proxies]:
                  names = set(environ_names(x))
                  soft(not names & CALLER_NAMES,
                       f"{tag}: host process {x} ({t.get(x, (0, '-'))[1][:80]}) has caller variables "
                       f"{sorted(names & CALLER_NAMES)}")
              if ok:
                  soft(environ_names(chain[-2]) == [],
                       f"{tag}: the outer bwrap's environment is not empty: {environ_names(chain[-2])}")
              rep = bg_result(tag)
              p = rep["calls"][0]["probe"]
              soft(p is not None and any(x.startswith("flatnix-spawn-preload-in-") for x in p["tmp_list"]),
                   f"{tag}: the payload did not load the preload library: {rep}")
          canaries = sh("ls /tmp | grep '^flatnix-spawn-preload-' || true").split()
          soft(canaries == [], f"the caller's LD_PRELOAD/LD_AUDIT ran in a host process: {canaries}")

      with subtest("Landlock and the Wayland security context in sub-instances"):
          ab, port = CFG["abstract"], str(CFG["port"])
          # a host sleeper whose pidfd a host helper hands out on a path socket
          sock = f"{HOME}/spawnrw/okdir/pidfd.sock"
          machine.succeed("cat > /tmp/vmtest-pidfd-helper.py <<'EOF'\n" + _tw.dedent("""
              import os, socket, subprocess, sys
              p = subprocess.Popen(["sleep", "3019"])
              fd = os.pidfd_open(p.pid)
              s = socket.socket(socket.AF_UNIX)
              s.bind(sys.argv[1])
              s.listen(4)
              with open(sys.argv[1] + ".pid", "w") as f:
                  f.write(str(p.pid))
              while True:
                  c, _ = s.accept()
                  socket.send_fds(c, [b"x"], [fd])
                  c.close()
          """) + "EOF\nchmod 644 /tmp/vmtest-pidfd-helper.py")
          alice(f"rm -f {sock} {sock}.pid; setsid -f {CFG['python']} -I /tmp/vmtest-pidfd-helper.py {sock} "
                "</dev/null >/dev/null 2>&1")
          machine.wait_until_succeeds(f"test -s {sock}.pid", timeout=30)
          sleeper = sh(f"cat {sock}.pid").strip()
          # host control: the same connects work, the pidfd is usable (signal 0)
          ctl = json.loads(alice(f"{CFG['python']} -I -c {_shlex.quote(LLPROBE)} {ab} {port} {sock} 0").strip())
          check(ctl == {"abstract": "OK", "tcp": "OK", "pidfd": "OK"}, f"host control: {ctl}")
          # a sub-sandbox with the caller's network: the host's network
          # namespace, so only Landlock keeps the abstract socket out
          c = one({"argv": [PY, "-c", LLPROBE, ab, port, sock, "15"], "flags": SANDBOX,
                   "expose": [{"path": f"{HOME}/spawnrw/okdir", "rw": True}]})
          r = c["probe"] or {}
          soft(r.get("tcp") == "OK", f"sub-sandbox without the caller's network: {c}")
          soft(r.get("abstract") == "EPERM", f"sub-sandbox reaches the host's abstract socket: {r}")
          # (a host pidfd is also outside its pid namespace: EINVAL)
          soft(r.get("pidfd") in ("EPERM", "EINVAL"), f"sub-sandbox signalled a host process: {r}")
          soft(machine.execute(f"kill -0 {sleeper}")[0] == 0, "the host sleeper died")
          # a plain relaunch of the spawn = "all" app (network granted)
          c = one({"argv": [APY, "-c", LLPROBE, ab, port], "flags": 0}, ACLIENT)
          r = c["probe"] or {}
          soft(r.get("tcp") == "OK", f"relaunch without the app's network: {c}")
          soft(r.get("abstract") == "EPERM", f"relaunch reaches the host's abstract socket: {r}")
          sh(f"pkill -f 'vmtest-pidfd-helpe[r]' || true; kill {sleeper} || true")

          # SHARE_DISPLAY: each sub-instance gets its own security-context
          # socket, and that is what its WAYLAND_DISPLAY names
          wl_before = flatpak_wl_sockets()
          spawn_bg("m-wl", {"argv": [PROBE, "m-wl", "hold", "120"], "flags": SANDBOX | NO_NETWORK,
                            "sandbox_flags": SHARE_DISPLAY, "count": 2, "kill_after": 20, "timeout": 60})
          machine.wait_until_succeeds("test $(pgrep -cf 'spawnprobe.py m-w[l]') -ge 2", timeout=60)
          new_wl = sorted(flatpak_wl_sockets() - wl_before)
          wl_ids = {stat_id(f"{RUNTIME}/.flatpak/wl/{n}") for n in new_wl}
          rep = bg_result("m-wl")
          got = [(c["probe"] or {}).get("wl_stat") for c in rep["calls"]]
          host_wl = stat_id(f"{RUNTIME}/" + alice("echo $WAYLAND_DISPLAY").strip())
          # the caller's own socket plus one per sub-instance
          soft(len(new_wl) == 3, f"new {RUNTIME}/.flatpak/wl sockets: {new_wl} (caller + 2 sub-instances expected)")
          soft(len(set(got)) == 2 and set(got) <= wl_ids, f"payload Wayland sockets {got} vs new sockets {wl_ids}")
          soft(host_wl not in got, "a sub-instance got the compositor's own socket")
          host_g = wl_globals(alice(CFG["waylandInfo"]))
          check(WL_PRIVILEGED <= host_g, f"host control: privileged globals missing: {sorted(WL_PRIVILEGED - host_g)}")
          c = one({"argv": [WLINFO], "flags": SANDBOX | NO_NETWORK, "sandbox_flags": SHARE_DISPLAY})
          inside = wl_globals(c.get("output") or "")
          soft("wl_compositor" in inside, f"wayland-info in a sub-sandbox did not connect: {c}")
          soft(not inside & WL_PRIVILEGED, f"privileged globals in a sub-sandbox: {sorted(inside & WL_PRIVILEGED)}")

      with subtest("a sub-sandbox cannot relaunch its app"):
          # a SANDBOX sub-instance of the spawn = "all" app asks, through
          # flatnix-spawn as the portal would start it, for a relaunch
          spawn_bg("m-subrl", {"argv": [APROBE, "m-subrl", "hold", "120"], "flags": SANDBOX | NO_NETWORK,
                               "kill_after": 40, "timeout": 90}, ACLIENT)
          machine.wait_until_succeeds("pgrep -f 'spawnprobe.py m-subr[l]'", timeout=60)
          subs = [r for r in records() if r["kind"] == "sub-sandbox" and r["appId"] == ALLAPP]
          check(len(subs) == 1, f"sub-sandbox record of {ALLAPP}: {subs}")
          sub_iid, top_iid = subs[0]["instanceId"], subs[0]["parent"]
          sub_child = json.loads(sh(f"cat {RUNTIME}/.flatpak/{sub_iid}/bwrapinfo.json"))["child-pid"]
          aref = f"{ALLAPP}/{CFG['flatpakArch']}/stable"
          marker = f"{HOME}/spawnall/relaunched"
          code = f"open({marker!r}, 'w').write('x')"

          def relaunch_from(iid_: str, opts: str) -> tuple[int, str]:
              # the options flatpak-portal always passes (a network option)
              sh(f"rm -f {marker} /tmp/vmtest-stub.*")
              return machine.execute(as_alice(
                  f"env FLATNIX_INSTANCE_ID={iid_} {CFG['spawnBin']} --flatnix-config={CFG['stubConfig']} -- run "
                  f"--unshare=network --runtime=org.flatnix.Platform {opts} --command={APY} "
                  f"{aref} -c {_shlex.quote(code)} 2>&1"))

          # A sub-sandbox's record has spawn = none, so the access check
          # refuses first; the checks behind it (no relaunch from a
          # sub-sandbox, no SHARE_PIDS for a sub-sandbox) refuse the same
          # requests on their own. Either is a refusal for the right reason,
          # not an earlier usage error.
          for what, opts, why in (
              ("relaunch", "", "a sub-sandbox cannot relaunch its app"),
              ("SANDBOX|SHARE_PIDS", f"--sandbox --parent-pid={sub_child} --parent-share-pids",
               "--parent-share-pids is not accepted for sub-sandboxes"),
              ("SHARE_PIDS relaunch", f"--parent-pid={sub_child} --parent-share-pids",
               "a sub-sandbox cannot relaunch its app"),
          ):
              st, out = relaunch_from(sub_iid, opts)
              machine.log(f"{what} from a sub-sandbox: {st} {out[-300:]}")
              soft(st == 125 and (why in out or "spawn access None does not allow this request" in out),
                   f"{what} from a sub-sandbox: {st} {out[-500:]}")
              soft(machine.execute(f"test -e {marker}")[0] != 0, f"{what} from a sub-sandbox ran")
              soft(machine.execute("test -e /tmp/vmtest-stub.argv")[0] != 0, f"{what} from a sub-sandbox reached the real flatpak")
          # control: the same relaunch from the top-level instance runs
          st, out = relaunch_from(top_iid, "")
          soft(st == 0 and machine.execute(f"test -e {marker}")[0] == 0, f"relaunch from the top-level instance: {st} {out[-500:]}")
          bg_result("m-subrl")

      with subtest("a relaunch never exceeds a fresh launch"):
          host_ns = alice(f"{CFG['probe']} --host-ns").strip()
          penv = {"PROBE_HOST_NS": host_ns, "PROBE_HOST_HOME": HOME, "PROBE_HOST_TCP": f"127.0.0.1:{CFG['port']}",
                  "PROBE_HOST_ABSTRACT": CFG["abstract"], "PROBE_EXTERNAL": "off",
                  "PROBE_DBUS_TARGETS": "org.flatnix.HostSecret",
                  "PROBE_EXTRA_PATHS": f"{CFG['hello']}:{HOME}/secret.txt:/run/current-system/sw:"
                                       "/etc/flatnix-vmtest/README:/tmp/vmtest-host-tmp",
                  "PROBE_LABEL": "flatnix-vmtest"}
          penv_sh = " ".join(f"{k}={_shlex.quote(v)}" for k, v in penv.items())
          alice(f"env {LEAK_ENV_SH} {penv_sh} {ACSTATIC} >/tmp/vmtest-rl-fresh.json 2>/tmp/vmtest-rl-fresh.err")
          # the caller started with the same host environment
          out_f = f"{HOME}/spawnall/vmtest-rl-relaunch.json"
          c = one({"argv": ["/bin/sh", "-c", f"exec {ASTATIC} >{out_f}"], "flags": 0, "env": penv},
                  ACLIENT, f"env {LEAK_ENV_SH}")
          check(c["status"] == 0, f"probe relaunch: {c}\n{portal_log()}")
          sh(f"cp {out_f} /tmp/vmtest-rl-relaunch.json")
          d = json.loads(sh(f"{CFG['python']} {CFG['probeCompare']}/compare.py --json "
                            "/tmp/vmtest-rl-fresh.json /tmp/vmtest-rl-relaunch.json"))
          machine.log("relaunch vs fresh launch:\n" + json.dumps(d, indent=1)[:6000])
          soft(d["more"] == [], f"a relaunch is more permissive than a fresh launch: {d['more']}")
          soft(d["less"] == [], f"a relaunch is less permissive than a fresh launch: {d['less']}")
          st, _o = machine.execute(f"{CFG['python']} {CFG['probeCompare']}/compare.py --fail-on-more-permissive "
                                   "/tmp/vmtest-rl-fresh.json /tmp/vmtest-rl-relaunch.json")
          soft(st == 0, "compare.py --fail-on-more-permissive failed")
          # /.flatpak-info [Context]: the same, NO_NETWORK only removes network
          fresh = json.loads(alice(f"{ACPROBE} fresh exit 0").strip().splitlines()[0])["info"]["Context"]
          for what, flags in (("plain", 0), ("NO_NETWORK", NO_NETWORK)):
              c = one({"argv": [APROBE, "m-ctx", "exit", "0"], "flags": flags}, ACLIENT)
              ctx = ((c["probe"] or {}).get("info") or {}).get("Context")
              want = {k: set(klist(v)) for k, v in fresh.items()}
              if flags & NO_NETWORK:
                  want["shared"] = want.get("shared", set()) - {"network"}
              got_ctx = {k: set(klist(v)) for k, v in (ctx or {}).items()}
              soft({k: v for k, v in got_ctx.items() if v} == {k: v for k, v in want.items() if v},
                   f"{what} relaunch [Context] {ctx} vs fresh launch {fresh}")
          # a forged id in the caller's own environment changes nothing: the
          # portal identifies the caller by its connection
          fiid, _fchild = hold("m-fhold")
          spawn_bg("m-forged", {"argv": [APROBE, "m-forged", "hold", "120"], "flags": 0, "kill_after": 20,
                                "timeout": 60, "caller_env": {"FLATNIX_INSTANCE_ID": fiid}}, ACLIENT)
          machine.wait_until_succeeds("pgrep -f 'spawnprobe.py m-forge[d]'", timeout=60)
          rels = [r for r in records() if r["kind"] == "relaunch"]
          soft(len(rels) == 1 and rels[0]["appId"] == ALLAPP and rels[0]["spawn"] == "all"
               and fiid not in (rels[0]["parent"], rels[0]["root"]),
               f"relaunch with a forged caller-side id: records {rels}")
          rep = bg_result("m-forged")
          p = rep["calls"][0]["probe"]
          soft(p is not None and p["info"]["Application"]["name"] == ALLAPP, f"forged id relaunch: {rep}")
          sh("pkill -f 'm-fhol[d]' || true")

      with subtest("links on granted paths are checked for a relaunch too"):
          # one caller that keeps running: its first relaunch puts a link at
          # ~/spawnall/sub, a grant, and its second one looks where it leads
          sub = f"{HOME}/spawnall/sub"
          code = (
              "import json, os\n"
              f"made = not os.path.lexists({sub!r})\n"
              f"if made: os.symlink({HOME!r}, {sub!r})\n"
              f"print(json.dumps([made, os.path.exists({HOME + '/hostsecret.txt'!r}), "
              f"os.path.exists({sub + '/hostsecret.txt'!r}), os.path.isdir({HOME + '/spawnall'!r})]))\n"
          )
          sh(f"test ! -e {sub} && test -e {HOME}/hostsecret.txt")
          got = []
          for c in spawn({"argv": [APY, "-c", code], "flags": 0, "count": 2, "gap": 3}, ACLIENT)["calls"]:
              check(c["status"] == 0, f"relaunch: {c}\n{portal_log()}")
              got.append(json.loads(next(ln for ln in c["output"].splitlines() if ln.startswith("["))))
          check(got[0] == [True, False, False, True], f"first relaunch: {got}")
          check(got[1] == [False, False, False, True], f"the link was followed in a relaunch: {got}")
          check(sh(f"readlink {sub}").strip() == HOME, "control: no link to check")
          # a sub-sandbox has no filesystem grant at all
          c = one({"argv": [APROBE, "m-link", "exit", "0", f"{HOME}/hostsecret.txt", f"{sub}/hostsecret.txt"],
                   "flags": SANDBOX | NO_NETWORK}, ACLIENT)
          check(c["probe"] is not None and not any(c["probe"]["exists"].values()), f"sub-sandbox: {c}")
          alice(f"rm {sub}")

      with subtest("covered paths of every sandbox: not in a sub-sandbox"):
          paths = ["/etc/machine-id", "/sys/class/net/lo", "/sys/bus/pci/devices", "/sys/class/net", "/etc/passwd"]
          check(sh("test -e /sys/class/net/lo && test -e /sys/bus/pci/devices && cat /etc/machine-id").strip() != "",
                "control: nothing to cover")
          for what, flags, exists in (("relaunch", NO_NETWORK, [True, False, False, True, True]),
                                      ("sub-sandbox", SANDBOX | NO_NETWORK, [False, False, False, True, True])):
              c = one({"argv": [APROBE, "m-covered", "exit", "0", *paths], "flags": flags}, ACLIENT)
              check(c["probe"] is not None, f"{what}: no probe output: {c}")
              got = [c["probe"]["exists"][p] for p in paths]
              soft(got == exists, f"{what}: {dict(zip(paths, got))}")
              if exists[0]:
                  soft(c["probe"]["readable"][paths[0]].startswith("flatnix VM test"), f"{what}: {c['probe']['readable']}")

      with subtest("allowUserNamespaces: no sub-instance joins the app's namespaces"):
          for what, flags in (("SANDBOX|EXPOSE_PIDS", SANDBOX | NO_NETWORK | EXPOSE_PIDS),
                              ("SHARE_PIDS relaunch", SHARE_PIDS | NO_NETWORK)):
              c = one({"argv": [UPROBE, "m-userns", "exit", "0"], "flags": flags}, UCLIENT)
              soft(c["status"] == 125 << 8 and c["probe"] is None, f"{what} for an allowUserNamespaces app: {c}")
              soft("allowUserNamespaces" in (c.get("output") or "") + portal_log(),
                   f"{what}: no allowUserNamespaces message: {c.get('output')}")
          left = [r for r in records() if r["appId"] == UAPP and r["kind"] != "app"]
          soft(left == [], f"sub-instance records of the allowUserNamespaces app: {left}")
          c = one({"argv": [UPROBE, "m-userns-ok", "exit", "0"], "flags": SANDBOX | NO_NETWORK}, UCLIENT)
          soft(c["status"] == 0 and c["probe"] is not None
               and c["probe"]["info"]["Instance"].get("sandbox") == "true", f"plain SANDBOX spawn: {c}")

      with subtest("kill(0) and kill(-1) in a sub-sandbox reach only the sub-sandbox"):
          UNIT_ = "flatpak-portal" if CFG["intercept"] else "flatnix-flatpak-portal"
          portal_pid = alice(f"systemctl --user show -P MainPID {UNIT_}.service").strip()
          killer = _tw.dedent("""
              import os, signal
              for ln in open("/.flatpak-info"):
                  if ln.startswith("instance-id="):
                      print("IID " + ln.split("=", 1)[1].strip(), flush=True)
              try:
                  os.kill(-1, signal.SIGKILL)
              except ProcessLookupError:
                  pass  # nothing else to signal in its pid namespace
              os.kill(0, signal.SIGKILL)
          """)
          rep = spawn({"argv": [PY, "-c", killer], "flags": SANDBOX | NO_NETWORK})
          c = rep["calls"][0]
          st_ = c["status"]
          # the payload died of SIGKILL; flatnix-spawn reports it as its own
          soft(st_ is not None and ((st_ & 0x7f) == 9 or st_ >> 8 == 137), f"SpawnExited after kill(0): {c}")
          m = re.search(r"IID (\d+)", c.get("output") or "")
          soft(m is not None, f"no instance id from the payload: {c}")
          if m is not None:
              # flatnix-spawn's own cleanup ran: it was not killed with the group
              soft(machine.execute(f"test -e {INSTANCES}/{m.group(1)}.json")[0] != 0,
                   "the sub-instance record is left (flatnix-spawn died with the payload)")
          soft(alice(f"systemctl --user show -P MainPID {UNIT_}.service").strip() == portal_pid,
               f"{UNIT_}.service was restarted or killed")
          soft(alice(f"systemctl --user is-active {UNIT_}.service || true").strip() == "active",
               f"{UNIT_}.service is not active")
          # the caller (the client) lived to report
          soft(isinstance(rep.get("client_pid"), int), "the caller did not report")

      machine.log(portal_log())
      check(not failures, "failures:\n  " + "\n  ".join(failures))
    '';
}
