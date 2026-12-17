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
#     apps.<name>.spawn): every request exits 125; the caller has
#     apps.<name>.spawn = "sandbox", which cannot relaunch, and its error
#     says that relaunches need spawn = "all";
#   * sandbox mode: /.flatpak-info sandbox=true and an own instance, no
#     network (NO_NETWORK), empty $HOME, no ~/.var/app, no granted
#     filesystem, no D-Bus, no sockets unless asked, seccomp applied and
#     narrower than the caller's (devel -> base: perf_event_open and
#     personality(PER_LINUX32) give EPERM), own pid namespace;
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
#   * env: caller variables (LD_PRELOAD, BASH_ENV, FLATNIX_INSTANCE_ID,
#     XDG_RUNTIME_DIR, FLATPAK_ID) reach only the payload, fixed variables
#     win, nothing runs on the host;
#   * argv/cwd: option-looking commands are refused, payload args are
#     literal;
#   * host escape: host binaries and store paths outside the closure do not
#     run;
#   * identity: flatnix-spawn driven directly from the host with a wrong
#     --parent-pid, a forged instance id or another app's ref is refused;
#   * lifetime: SpawnStarted's relative pid, SpawnSignal (SIGTERM reaches
#     the payload; SIGKILL leaves no process), WATCH_BUS ends the
#     sub-instance when the caller goes, SpawnExited carries the status;
#   * limits: maxInstances live sub-instances, the next one exits 125, also
#     for a burst of back-to-back requests (count and record are one step);
#     records and instance directories are removed;
#   * pass-through: a non-flatnix call reaches the real flatpak (a recording
#     stub) with argv and environment unchanged.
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
  };
  noneApp = common.mkTestApp {
    pname = "flatnix-vmtest-nospawn";
    desktopId = "flatnix-vmtest-nospawn";
  };

  # Recording stub for the pass-through check (docs/spawn.md 10.2 item 11).
  stub = pkgs.writeShellScript "vmtest-flatpak-stub" ''
    out=/tmp/vmtest-stub
    for a in "$0" "$@"; do printf '%s\n' "$a"; done > $out.argv
    ${pkgs.coreutils}/bin/env > $out.env
    ls /proc/self/fd > $out.fds
  '';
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
      security.flatnix = {
        enable = true;
        spawn.interceptFlatpakPortal = intercept;
        # the override directory must stay out of reach of sub-sandboxes too
        runtimeOverrides = true;
        spawn.maxInstances = 3;
        # flatnix-vmtest-nospawn has no apps.<name>.spawn:
        # spawn.defaultAccess (none) applies
        apps.flatnix-vmtest-spawn = {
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
      users.users.${common.user}.packages = [
        spawnApp
        noneApp
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        spawnApp = "${spawnApp}";
        noneApp = "${noneApp}";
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

      SANDBOX, NO_NETWORK, WATCH_BUS, EXPOSE_PIDS, NOTIFY_START = 4, 8, 16, 32, 64
      SHARE_DISPLAY, SHARE_SOUND, SHARE_GPU, ALLOW_DBUS = 1, 2, 4, 8
      ALL_BUT_BUS = 1 | 2 | 4 | 32 | 64 | 128 | 256 | 512
      U = CFG["user"]
      CLIENT = f"/etc/profiles/per-user/{U}/bin/flatnix-vmtest-spawn-spawnclient"
      NCLIENT = f"/etc/profiles/per-user/{U}/bin/flatnix-vmtest-nospawn-spawnclient"
      CPROBE = f"/etc/profiles/per-user/{U}/bin/flatnix-vmtest-spawn-spawnprobe"
      PROBE = CFG["spawnApp"] + "/bin/flatnix-vmtest-spawn-spawnprobe"
      NPROBE = CFG["noneApp"] + "/bin/flatnix-vmtest-nospawn-spawnprobe"
      failures: list[str] = []

      def soft(cond: bool, msg: str) -> None:
          if not cond:
              machine.log(f"FAIL: {msg}")
              failures.append(msg)

      def spawn(spec: dict, client: str = CLIENT) -> dict:
          out = alice(f"{client} {_shlex.quote(json.dumps(spec))} 2>/tmp/spawnclient.err")
          rep = json.loads(out.strip().splitlines()[-1])
          machine.log(f"spawn {spec.get('argv')} -> " + json.dumps(
              [{k: v for k, v in c.items() if k != "probe"} for c in rep["calls"]])[:3000])
          return rep

      def one(spec: dict, client: str = CLIENT) -> dict:
          return spawn(spec, client)["calls"][0]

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

      with subtest("spawn = none: refused with 125; spawn = sandbox cannot relaunch"):
          c = one({"argv": [NPROBE, "none", "exit", "0"], "flags": SANDBOX | NO_NETWORK}, NCLIENT)
          check(c["status"] == 125 << 8, f"spawn=none -> {c}")
          check(c["probe"] is None, "payload ran for spawn=none")
          # relaunch (no SANDBOX) needs spawn = all; this caller has sandbox
          c = one({"argv": [PROBE, "relaunch", "exit", "0"], "flags": NO_NETWORK})
          check(c["status"] == 125 << 8 and c["probe"] is None, f"spawn=sandbox relaunch -> {c}")
          check('spawn = "all"' in (c.get("output") or ""), f"relaunch refusal does not name spawn = all: {c}")

      with subtest("sandbox mode: narrower than the caller"):
          c = one({"argv": [PROBE, "m-basic", "exit", "7", f"{APPDIR}", f"{HOME}/spawnrw",
                            f"{HOME}/spawnshared", f"{HOME}/secret.txt", CFG["hello"],
                            "/run/flatpak/doc", f"/run/user/{UID}/bus"],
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
          soft(p["nix_store_count"] < 2000, f"/nix/store has {p['nix_store_count']} entries")

      with subtest("sandbox flags only grant what the caller has; D-Bus refused"):
          c = one({"argv": [PROBE, "m-flags", "exit", "0", "/dev/snd"], "flags": SANDBOX,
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
          sh("rm -f /tmp/flatnix-spawn-host-canary")
          alice(f"printf 'echo pwned > /tmp/flatnix-spawn-host-canary\\n' > {HOME}/spawnrw/canary.sh")
          evil = {"LD_PRELOAD": "/nonexistent/evil.so", "BASH_ENV": f"{HOME}/spawnrw/canary.sh",
                  "ENV": f"{HOME}/spawnrw/canary.sh", "GCONV_PATH": "/nonexistent",
                  "FLATNIX_INSTANCE_ID": "1", "XDG_RUNTIME_DIR": "/tmp/evil", "FLATPAK_ID": "org.evil.App",
                  "FLATNIX_DEBUG": "1"}
          c = one({"argv": [PROBE, "m-env", "exit", "0"], "flags": SANDBOX | NO_NETWORK, "env": evil})
          p = c["probe"]
          check(c["status"] == 0 and p is not None, f"env: {c}\n{portal_log()}")
          soft(p["env"].get("LD_PRELOAD") == "/nonexistent/evil.so", "LD_PRELOAD not passed to the payload")
          soft(p["env"].get("XDG_RUNTIME_DIR") == f"/run/user/{UID}", f"XDG_RUNTIME_DIR {p['env'].get('XDG_RUNTIME_DIR')}")
          soft(p["env"].get("FLATPAK_ID") == APP, f"FLATPAK_ID overridden: {p['env'].get('FLATPAK_ID')}")
          machine.succeed("test ! -e /tmp/flatnix-spawn-host-canary")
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
          for cmd in ["/run/current-system/sw/bin/touch", CFG["hello"] + "/bin/hello",
                      "/run/wrappers/bin/su", "/proc/1/root/run/current-system/sw/bin/touch"]:
              sh("rm -f /tmp/flatnix-spawn-escape")
              c = one({"argv": [cmd, "/tmp/flatnix-spawn-escape"], "flags": SANDBOX | NO_NETWORK})
              soft(c["status"] not in (None, 0), f"{cmd} ran: {c}")
              soft("Hello, world" not in (c.get("output") or ""), f"{cmd} ran: {c}")
              machine.succeed("test ! -e /tmp/flatnix-spawn-escape")

      with subtest("identity checks when flatnix-spawn is driven directly"):
          alice("rm -f /tmp/hold.out; setsid -f sh -c "
                f"'{CPROBE} m-hold hold >/tmp/hold.out 2>&1' </dev/null >/dev/null 2>&1")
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
          st, out = direct(iid, f"--parent-pid={child} --parent-expose-pids")
          check(st == 0 and "--die-with-parent" in out and "--unshare-net" in out, f"dry run: {st} {out[-2000:]}")
          soft("--assert-userns-disabled" in out and "{fd:pidns}" in out, f"expose-pids namespaces: {out[-2000:]}")
          for what, args in [
              ("wrong --parent-pid", (iid, f"--parent-pid={child + 1} --parent-expose-pids")),
              ("forged instance id", ("4242424242", "")),
              ("non-numeric instance id", ("../" + iid, "")),
          ]:
              st, out = direct(*args)
              soft(st == 125, f"{what}: {st} {out[-500:]}")
          st, out = direct(iid, "", "org.other.App/" + CFG["flatpakArch"] + "/stable")
          soft(st == 125, f"another app's ref: {st} {out[-500:]}")
          st, out = machine.execute(as_alice(f"{base} {ref} /bin/true 2>&1"))
          soft(st == 125, f"runtime marker without FLATNIX_INSTANCE_ID: {st} {out[-500:]}")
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
          machine.wait_until_succeeds("! pgrep -f 'm-kil[l]'", timeout=20)
          c = one({"argv": [PROBE, "m-watch", "hold"], "flags": SANDBOX | NO_NETWORK | WATCH_BUS, "timeout": 4})
          machine.wait_until_succeeds("! pgrep -f 'm-watc[h]'", timeout=30)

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
          machine.wait_until_succeeds("! pgrep -f 'm-re[c]'", timeout=60)

      with subtest("limits: maxInstances = 3"):
          # held until the 3 that run are READY and the 4th has exited, not
          # for a fixed time (a slow start would otherwise be killed early)
          rep = spawn({"argv": [PROBE, "m-limit", "hold"], "flags": SANDBOX | NO_NETWORK, "count": 4,
                       "gap": 2, "kill_when_ready": 3, "timeout": 40})
          sts = [c["status"] for c in rep["calls"]]
          soft(sts.count(125 << 8) == 1 and sts[-1] == 125 << 8, f"statuses {sts}")
          machine.wait_until_succeeds("! pgrep -f 'm-limi[t]'", timeout=20)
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
          machine.wait_until_succeeds("! pgrep -f 'm-burs[t]'", timeout=20)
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
          sh("rm -f /tmp/vmtest-stub.*")
          args = ["run", "--sandbox", "--runtime=org.freedesktop.Platform", "--command=--x",
                  "org.example.Real/x86_64/stable", "--runtime=org.flatnix.Platform", "a b", "@@"]
          alice(f"env -u FLATNIX_INSTANCE_ID VMTEST_MARK=1 {CFG['spawnBin']} --flatnix-config={CFG['stubConfig']} -- "
                + " ".join(_shlex.quote(a) for a in args))
          got = sh("cat /tmp/vmtest-stub.argv").splitlines()
          check(got == [CFG["stub"]] + args, f"pass-through argv {got}")
          check("VMTEST_MARK=1" in sh("cat /tmp/vmtest-stub.env"), "pass-through env")

      machine.log(portal_log())
      check(not failures, "failures:\n  " + "\n  ".join(failures))
    '';
}
