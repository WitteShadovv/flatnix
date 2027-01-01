# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-steam-fhs: Steam in FHS mode with its pressure-vessel path through
# Spawn (docs/spawn.md 7, 10.4). Offline, x86_64 only. `programs.steam` as a
# user enables it (unfree Steam from a second nixpkgs instance with
# allowUnfreePredicate; the VM's own pkgs stay free); the module wraps
# `steam` as com.valvesoftware.Steam (Flathub permissions) in FHS mode;
# `apps.steam.spawn = "all"` is the documented user setting for Steam
# (relaunches for pressure-vessel; the default is none), and so is
# `apps.steam.x11 = "flatpak"` (the client needs X11; Flathub also grants
# wayland, so the default X11 policy would withhold it); flatpak-portal
# is the real one, run by flatnix's own flatnix-flatpak-portal.service
# (the default mode A). A test-tools package (checker, probes, Spawn
# client) and a 32-bit test program go into the Steam root through
# programs.steam.extraPackages, as users add tools there.
#
#   * profile: app ID, FHS root, multiarch/devel/bluetooth/per-app-dev-shm,
#     devices=all, persistent=., spawn=all (from apps.steam.spawn),
#     Steam's two bwrap options dropped and reported (CHECK: no option
#     is "known"), multiarch CHECK;
#   * dry run: the invariants with FHS mode's exceptions, no host /etc, no
#     host directories, /dev bound (devices=all);
#   * inside Steam's sandbox: /.flatpak-info of com.valvesoftware.Steam, the
#     common sandbox checks, the devel-multiarch-bluetooth filter in effect
#     (personality(PER_LINUX32) and perf_event_open pass, user namespaces
#     do not), /dev/input and /dev/uinput (controllers), the 32-bit GPU
#     closure and the root's ld.so.cache with 32-bit entries, the home
#     directory is Steam's data directory and nothing else of the user's;
#   * a 32-bit program runs through the root's ld.so.cache;
#   * Steam starts offline: its bootstrap is unpacked into Steam's data
#     directory (nothing in the user's own ~/.local/share/Steam or ~/.steam)
#     and its processes (the bootstrap script, steam.sh, the runtime's
#     setup.sh, srt-logger, zenity and the 32-bit client) run in the sandbox
#     (app ID, seccomp, NoNewPrivs); what it shows without the network is
#     logged;
#   * pressure-vessel-shaped relaunches from inside Steam's sandbox (Spawn
#     without SANDBOX, usr-fd of a runtime tree in Steam's data, EMPTY_APP,
#     SHARE_PIDS): /usr is that tree, /run/parent/usr the FHS root's, the
#     tree's etc entries (ld.so.cache) at /etc but never flatnix's own,
#     same app ID with its own instance, same pid namespace; a plain
#     relaunch equals a fresh launch, NO_NETWORK removes network; caller
#     variables reach only the payload; bad usr-fds (non-O_PATH, a file,
#     reserved /usr) exit 125, and so do a usr-fd and an app-fd of a tree
#     with a path below it that Steam's sandbox hides (bwrap would mount
#     the host's tree there);
#   * a nested display server in Steam's sandbox (as gamescope in a launch
#     option: a fake Xwayland on :43, abstract socket, and a fake Wayland
#     socket in $XDG_RUNTIME_DIR): a relaunch whose caller passes that
#     DISPLAY and WAYLAND_DISPLAY reaches it, not the session's (a fake X
#     server on :42); XAUTHORITY and WAYLAND_SOCKET stay flatnix's; without
#     them the relaunch gets the session's display (X11 and Wayland).
#
# Not covered (needs the network or real hardware; tests/vm/README.md):
# the Steam client after its first update, steamwebhelper, login, games,
# Proton and a real Steam Linux Runtime, real GPUs and controllers.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;

  # Steam is unfree; only it gets the exception, in its own instance.
  pkgsSteam = import pkgs.path {
    inherit (pkgs.stdenv.hostPlatform) system;
    config.allowUnfreePredicate =
      p:
      builtins.elem (lib.getName p) [
        "steam"
        "steam-unwrapped"
        "steam-run"
      ];
  };

  tools = common.mkTestApp {
    pname = "flatnix-vmtest-steamtools";
    desktopId = "flatnix-vmtest-steamtools";
  };

  # 32-bit, no RPATH, interpreter /lib/ld-linux.so.2 (as tests/vm/fhs.nix)
  # one line per process of the test user that looks like Steam:
  # pid|app ID of its /.flatpak-info|Seccomp/NoNewPrivs|ELF class byte|cmdline
  procScan = pkgs.writeShellScript "vmtest-steam-procs" ''
    for p in $(${pkgs.procps}/bin/pgrep -u alice -f 'Steam|steam'); do
      c=$(tr '\0' ' ' < /proc/$p/cmdline 2>/dev/null | head -c 300) || continue
      n=$(sed -n 's/^name=//p' /proc/$p/root/.flatpak-info 2>/dev/null | head -n1)
      st=$(grep -E '^(Seccomp|NoNewPrivs):' /proc/$p/status 2>/dev/null | tr '\n\t' '  ')
      f=$(od -An -tx1 -j4 -N1 /proc/$p/exe 2>/dev/null | tr -d ' ')
      # a process that exits between pgrep and these reads leaves empty
      # fields: no record rather than an incomplete one (whose empty
      # status would fail the Seccomp check)
      [ -n "$st" ] && [ -n "$f" ] || continue
      # and one that exited after its last read is not reported either
      [ -e /proc/$p ] || continue
      echo "$p|$n|$st|$f|$c"
    done
    exit 0
  '';

  hello32 = pkgs.pkgsi686Linux.stdenv.mkDerivation {
    name = "flatnix-vmtest-steam-hello32";
    src = ./hello32.c;
    dontUnpack = true;
    buildInputs = [ pkgs.pkgsi686Linux.zlib ];
    nativeBuildInputs = [
      pkgs.buildPackages.patchelf
      pkgs.buildPackages.removeReferencesTo
    ];
    buildPhase = "$CC -O2 -o hello32 $src -lz";
    installPhase = "install -Dm755 hello32 $out/bin/flatnix-vmtest-hello32";
    dontPatchELF = true;
    postFixup = ''
      patchelf --set-interpreter /lib/ld-linux.so.2 --remove-rpath $out/bin/flatnix-vmtest-hello32
      remove-references-to -t ${pkgs.pkgsi686Linux.stdenv.cc.libc} -t ${pkgs.pkgsi686Linux.zlib} \
        -t ${pkgs.pkgsi686Linux.stdenv.cc.cc.lib} -t $out $out/bin/flatnix-vmtest-hello32
    '';
    allowedReferences = [ ];
  };
in
{
  name = "flatnix-steam-fhs";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      virtualisation.memorySize = lib.mkForce 3072;
      programs.steam = {
        enable = true;
        package = pkgsSteam.steam;
        extraPackages = [
          tools
          hello32
        ];
      };
      security.flatnix = {
        enable = true;
        apps.steam = {
          # relaunches (pressure-vessel, steam-runtime-check-requirements):
          # not derived from the app, set by the user (docs/apps.md, "Steam")
          spawn = "all";
          # Flathub grants Steam wayland and x11; the default X11 policy
          # (wayland-preferred) would withhold X11, which the Steam client
          # needs (docs/apps.md, "Steam")
          x11 = "flatpak";
          envPassthrough = common.probeEnv;
          # a path Steam's sandbox hides, below a tree it can see
          permissions = [ "--nofilesystem=~/.var/app/com.valvesoftware.Steam/vmtest-pv/secret" ];
        };
      };
      # a fake controller-style device node source: uinput (steam-hardware)
      boot.kernelModules = [ "uinput" ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        tools = "${tools}";
        hello32 = "${hello32}";
        bash = "${pkgs.bash}";
        xwayland = "${pkgs.xwayland}";
        xauth = "${pkgs.xauth}";
        steamUnwrapped = "${pkgsSteam.steam-unwrapped}";
        procScan = "${procScan}";
      }
      // common.nodeCfg nodes
    )
    + ''
      import shlex as _shlex
      import time

      SANDBOX, NO_NETWORK, EXPOSE_PIDS, NOTIFY_START, SHARE_PIDS, EMPTY_APP = 4, 8, 32, 64, 128, 256
      SW = "/run/current-system/sw/bin"
      STEAM = f"{SW}/steam"
      T = CFG["tools"] + "/bin/flatnix-vmtest-steamtools"
      U = CFG["user"]
      UID = CFG["uid"]
      APP = "com.valvesoftware.Steam"
      DATA = f"{HOME}/.var/app/{APP}"
      failures: list[str] = []

      def soft(cond: bool, msg: str) -> None:
          if not cond:
              machine.log(f"FAIL: {msg}")
              failures.append(msg)

      def portal_log() -> str:
          return sh(f"journalctl _UID={UID} --no-pager -o cat | grep -E 'flatnix-spawn|flatpak-portal|flatnix-run' "
                    "| tail -n 40 || true")

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()
          if CFG["preconditionsOnly"]:
              raise SystemExit(0)

      with subtest("Steam profile: Flathub permissions, FHS root, spawn = all"):
          RUN, PROF_PATH, ORIG = wrapper_script(STEAM)
          prof = read_json(PROF_PATH)
          machine.log(json.dumps({k: prof[k] for k in ("appId", "match", "options", "fhs")}, indent=1)[:6000])
          check(prof["appId"] == APP, f"app id {prof['appId']}")
          check(prof["match"]["source"] == "flathub", f"match {prof['match']}")
          fhs = prof["fhs"]
          check(fhs.get("rootfs", "").endswith("-fhsenv-rootfs") and fhs.get("multiArch") is True, f"fhs {fhs}")
          # the launcher's script (architecture.md 6.14): source flatnix's
          # init, then the commands of Steam's own /init
          check(ORIG in prof["command"]["binaries"].values(), f"wrapper runs {ORIG}, not a launcher script")
          script = sh(f"cat {ORIG}").splitlines()
          check(f"source {fhs['init']}" in script and any(ln.startswith("# /init: ") for ln in script),
                f"{ORIG} does not source the FHS init and run Steam's /init: {script}")
          check(len(fhs.get("dropped", [])) == 2, f"Steam's bwrap options: {fhs.get('dropped')}")
          ctx = prof["permissions"]["context"]
          for f in ("devel", "multiarch", "bluetooth", "per-app-dev-shm"):
              check(f in ctx["features"], f"feature {f} missing: {ctx['features']}")
          check("all" in ctx["devices"], f"devices {ctx['devices']}")
          # apps.steam.x11 = "flatpak": raw x11 next to wayland
          check("x11" in ctx["sockets"] and "fallback-x11" not in ctx["sockets"], f"sockets {ctx['sockets']}")
          check("." in ctx.get("persistent", []), f"persistent {ctx.get('persistent')}")
          # from apps.steam.spawn (the builder has no per-app-ID value)
          check(prof["options"].get("spawn") == "all", f"options.spawn {prof['options']}")
          closure = sh(f"cat {prof['storeClosure']}").split()
          for name in closure:
              base = name.split("-", 1)[1]
              check(not base.startswith("bubblewrap-") and base != "container-init",
                    f"{name} in the closure: the package's own bubblewrap never runs")
          check(store_root(CFG["tools"]) in closure, "extraPackages not in the closure")
          check(store_root(ORIG) in closure and store_root(fhs["init"]) in closure,
                "the launcher script or the FHS init outside the closure")
          man = read_json(PROF_PATH.split("/share/flatnix/")[0] + "/nix-support/flatnix-manifest.json")
          check(man["decision"] == "wrapped" and man["groups"][0]["fhs"]["check"] is True and man["groups"][0]["fhs"].get("multiarchFilter") is True, f"manifest {man}")
          sh(f"{RUN} --check-profile {PROF_PATH}")

      def inside(cmd: str, err: str = "/tmp/steam-inside.err") -> str:
          return alice_run(f"{RUN} --profile {PROF_PATH} -- {cmd}", err)

      with subtest("dry run: invariants, no host /etc, /dev bound"):
          argv = alice(f"{RUN} --profile {PROF_PATH} --print-bwrap-args").splitlines()
          file_roots = set(sh(
              f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-bundle.crt "
              "/etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo /etc/fonts /etc/asound.conf /etc/alsa/conf.d"
          ).split())
          check_bwrap_argv(argv[1:], APP, allowed_store_paths(prof), file_roots, forbidden_store_roots(),
                           ctx, fhs)
          ops, _ = parse_bwrap_argv(argv[1:])
          for o, a in ops:
              joined = " ".join(a)
              check("/.host-etc" not in joined, f"{o} {joined}")
              if o in ("--bind", "--ro-bind"):
                  check(a[0] not in ("/home", "/srv", "/root", "/var", "/etc"), f"host directory bound: {o} {joined}")
          check(("--dev-bind", ["/dev", "/dev"]) in ops, "devices=all without the /dev bind")
          check(not any(o in ("--bind", "--bind-try") and a[-1] == "/tmp/dumps" for o, a in ops), "/tmp/dumps bound")

      with subtest("inside Steam's sandbox: identity, common checks, home"):
          alice(f"mkdir -p {DATA} && echo steam-data > {DATA}/vmtest-marker")
          res = run_checker(f"{RUN} --profile {PROF_PATH} -- {T}-check")
          # sockets=x11: the launcher sets its own filtered XAUTHORITY (as
          # Flatpak); the host's value must still not arrive
          xa = res["env"].get("XAUTHORITY")
          machine.log(f"XAUTHORITY inside: {xa}")
          check(xa != LEAK_ENV["XAUTHORITY"], f"host XAUTHORITY passed: {xa}")
          res["env"].pop("XAUTHORITY", None)
          # sockets=x11 (not fallback-x11): DISPLAY is passed as in Flatpak
          machine.log(f"DISPLAY inside: {res['env'].pop('DISPLAY', None)}")
          check_common_sandbox(res, None, APP, prof)
          p = json.loads(inside(f"{T}-spawnprobe steam exit 0 {HOME}/vmtest-marker {HOME}/secret.txt "
                                f"{HOME}/.ssh /dev/input /dev/uinput /dev/vda /run/udev "
                                "/run/opengl-driver-32/lib /run/opengl-driver/lib /etc/ld.so.cache").splitlines()[0])
          machine.log(json.dumps({k: p[k] for k in ("info", "exists", "seccomp", "no_new_privs", "perf_event_open",
                                                    "personality32", "home_list")}, indent=1))
          check(p["info"]["Application"]["name"] == APP, f"info {p['info']}")
          check(p["seccomp"] == "2" and p["no_new_privs"] == "1", f"seccomp {p['seccomp']} nnp {p['no_new_privs']}")
          # devel-multiarch-bluetooth: i386 personality and perf_event_open pass
          check(p["personality32"] == "OK", f"multiarch filter: personality(PER_LINUX32) {p['personality32']}")
          check(p["perf_event_open"] != "EPERM", f"devel filter: perf_event_open {p['perf_event_open']}")
          ex = p["exists"]
          check(ex[f"{HOME}/vmtest-marker"], "persistent=.: Steam's data is not its home")
          check(not ex[f"{HOME}/secret.txt"] and not ex[f"{HOME}/.ssh"], "the user's home is visible")
          check(ex["/dev/input"] and ex["/dev/vda"], "devices=all: /dev not bound")
          soft(ex["/dev/uinput"], "/dev/uinput (controllers) not visible")
          check(ex["/run/udev"], "/run/udev:ro missing (controller hotplug)")
          check(ex["/run/opengl-driver-32/lib"], "32-bit GPU closure (/run/opengl-driver-32) missing")

      with subtest("a 32-bit program through Steam's root"):
          # the init's own ldconfig step, then the program (Steam's runScript is Steam itself)
          out = inside(
              f"{CFG['bash']}/bin/bash -c '"
              "{ /bin/ldconfig -f /etc/ld.so.conf -C /run/flatnix/fhs/ld.so.cache || "
              "ldconfig -f /etc/ld.so.conf -C /run/flatnix/fhs/ld.so.cache; } >/dev/null 2>&1; "
              "ldconfig -p -C /run/flatnix/fhs/ld.so.cache | grep -E \"libz.so.1|opengl-driver-32\" >&2; "
              "exec /usr/bin/flatnix-vmtest-hello32'", "/tmp/steam-hello.err")
          machine.log(sh("cat /tmp/steam-hello.err"))
          h = json.loads([ln for ln in out.splitlines() if ln.startswith("{")][-1])
          check(h["ptr"] == 4 and h["zlib"].startswith("1."), f"hello32 {h}")
          soft("opengl-driver-32" in sh("cat /tmp/steam-hello.err"), "no 32-bit GPU driver libraries in the ld.so.cache")

      with subtest("pressure-vessel-shaped relaunch (usr-fd, EMPTY_APP, SHARE_PIDS)"):
          RT = f"{DATA}/vmtest-runtime"
          alice(
              f"rm -rf {RT} && mkdir -p {RT}/usr/bin {RT}/usr/lib {RT}/usr/lib32 {RT}/usr/etc {RT}/app "
              f"&& echo fake-ld-cache > {RT}/usr/etc/ld.so.cache && echo pv-marker > {RT}/usr/etc/pv-marker "
              f"&& echo evil > {RT}/usr/etc/passwd && echo app > {RT}/app/app-marker "
              f"&& printf '#!{CFG['bash']}/bin/bash\\nexec {T}-spawnprobe \"$@\"\\n' > {RT}/usr/bin/pv-entry "
              f"&& chmod 755 {RT}/usr/bin/pv-entry && echo plain > {RT}/file"
          )
          paths = ["/usr/bin/pv-entry", "/bin/pv-entry", "/lib32", "/etc/pv-marker", "/etc/ld.so.cache",
                   "/etc/passwd", "/app", "/app/app-marker", "/run/parent/usr/bin", "/run/parent/usr/lib32",
                   "/run/parent/lib32", "/run/parent/etc/profile", "/run/parent/app", "/run/parent/nix/store",
                   "/run/parent/run/opengl-driver-32/lib", "/usr/bin/flatnix-vmtest-hello32"]
          spec = {"argv": ["/usr/bin/pv-entry", "pv", "exit", "3"] + paths,
                  "cwd": HOME, "flags": EMPTY_APP | SHARE_PIDS | NOTIFY_START,
                  "env": {"LD_PRELOAD": "/nonexistent/pv.so", "XDG_RUNTIME_DIR": "/tmp/evil",
                          "FLATPAK_ID": "org.evil.App", "PV_MARK": "1"},
                  "unset_env": ["LANG"],
                  "usr_fd": {"path": f"{RT}/usr"}}
          out = inside(f"{T}-spawnclient {_shlex.quote(json.dumps(spec))}", "/tmp/steam-pv.err")
          rep = json.loads(out.strip().splitlines()[-1])
          c = rep["calls"][0]
          machine.log(json.dumps({k: v for k, v in c.items() if k != "probe"})[:3000])
          pv = c["probe"]
          check(c["status"] == 3 << 8 and pv is not None, f"pressure-vessel relaunch: {c}\n{portal_log()}")
          machine.log(json.dumps({k: pv[k] for k in ("info", "exists", "readable", "seccomp", "personality32",
                                                     "perf_event_open", "npids", "pids", "cwd")}, indent=1))
          e, r = pv["exists"], pv["readable"]
          check(e["/usr/bin/pv-entry"] and e["/bin/pv-entry"], "/usr is not the runtime tree")
          check(not e["/usr/bin/flatnix-vmtest-hello32"], "the FHS root's /usr is still at /usr")
          check(r["/etc/pv-marker"].startswith("pv-marker"), f"runtime etc entry: {r['/etc/pv-marker']}")
          check(r["/etc/ld.so.cache"].startswith("fake-ld-cache"), f"runtime ld.so.cache: {r['/etc/ld.so.cache']}")
          check(not r["/etc/passwd"].startswith("evil"), "the runtime's /etc/passwd replaced flatnix's")
          check(e["/app"] and not e["/app/app-marker"] and e["/run/parent/app"], "EMPTY_APP")
          for q in ("/run/parent/usr/bin", "/run/parent/usr/lib32", "/run/parent/lib32", "/run/parent/etc/profile",
                    "/run/parent/nix/store", "/run/parent/run/opengl-driver-32/lib"):
              check(e[q], f"{q} missing (the caller's root at /run/parent)")
          info = pv["info"]
          check(info["Application"]["name"] == APP, f"relaunch app id {info}")
          check(info["Instance"].get("sandbox") is None, "a relaunch is not a sandbox-mode sub-sandbox")
          check(info["Instance"].get("instance-path") == DATA, f"instance-path {info['Instance']}")
          check(pv["personality32"] == "OK" and pv["perf_event_open"] != "EPERM", "relaunch lost Steam's filter")
          check(rep["client_pid"] in pv["pids"], f"SHARE_PIDS: the caller ({rep['client_pid']}) is not visible: {pv['pids']}")
          check(pv["cwd"] == HOME, f"cwd {pv['cwd']}")
          check(pv["env"].get("LD_PRELOAD") == "/nonexistent/pv.so" and pv["env"].get("PV_MARK") == "1", "caller env")
          check(pv["env"].get("XDG_RUNTIME_DIR") == f"/run/user/{UID}", f"XDG_RUNTIME_DIR {pv['env'].get('XDG_RUNTIME_DIR')}")
          check(pv["env"].get("FLATPAK_ID") == APP, f"FLATPAK_ID {pv['env'].get('FLATPAK_ID')}")
          check("LANG" not in pv["env"], "unset-env ignored")
          check(isinstance(c["relpid"], int), f"SpawnStarted {c}")
          iid = info["Instance"]["instance-id"]

      with subtest("relaunch with app-fd, plain relaunch, NO_NETWORK"):
          c = json.loads(inside(f"{T}-spawnclient " + _shlex.quote(json.dumps({
              "argv": [f"{T}-spawnprobe", "app", "exit", "0", "/app/app-marker", "/usr/lib32/libz.so.1",
                       "/run/parent"],
              "flags": 0, "app_fd": {"path": f"{RT}/app"}}))).strip().splitlines()[-1])["calls"][0]
          p = c["probe"]
          check(c["status"] == 0 and p is not None, f"app-fd relaunch: {c}\n{portal_log()}")
          check(p["exists"]["/app/app-marker"], "app-fd not at /app")
          check(p["exists"]["/usr/lib32/libz.so.1"], "plain relaunch: FHS root missing")
          check(len(p["ifaces"]) > 1, f"relaunch lost Steam's network: {p['ifaces']}")
          check(p["npids"] <= 4, f"own pid namespace expected: {p['npids']}")
          check(p["home_list"] is not None and "vmtest-marker" in p["home_list"], f"home {p['home_list']}")
          c = json.loads(inside(f"{T}-spawnclient " + _shlex.quote(json.dumps({
              "argv": [f"{T}-spawnprobe", "nonet", "exit", "0"], "flags": NO_NETWORK}))).strip().splitlines()[-1])["calls"][0]
          check(c["status"] == 0 and c["probe"]["ifaces"] == ["lo"], f"NO_NETWORK relaunch: {c}")
          ctxs = c["probe"]["info"].get("Context", {})
          check("network" not in klist(ctxs.get("shared")), f"[Context] shared {ctxs}")

      with subtest("relaunch under a nested display server gets the caller's display"):
          # A launch option `gamescope -- %command%`: gamescope runs in
          # Steam's sandbox with its own Xwayland (DISPLAY=:N, abstract
          # socket in the shared network namespace) and Wayland socket (in
          # the shared $XDG_RUNTIME_DIR); %command% is pressure-vessel,
          # which relaunches through Spawn with the caller's whole
          # environment (steam-runtime-launch-client --pass-env-matching=*).
          # The relaunch must reach gamescope's display, not the session's.
          DP = T + "-displayprobe"
          # display numbers no X server of the VM uses (sway's Xwayland takes a
          # free low one): the session's is :42, the nested one :43
          alice(f"{DP} serve session 42 - >/tmp/vmtest-session-x.log 2>&1 &")
          machine.wait_until_succeeds("grep -q ready /tmp/vmtest-session-x.log", timeout=30)
          nested = {"argv": [DP, "connect"], "flags": 0,
                    "env": {"DISPLAY": ":43", "WAYLAND_DISPLAY": "vmtest-nested-0",
                            "XAUTHORITY": "/tmp/vmtest-caller-xauthority", "WAYLAND_SOCKET": "3"}}
          plain = {"argv": [DP, "connect"], "flags": 0}
          script = (
              f"{DP} serve nested 43 $XDG_RUNTIME_DIR/vmtest-nested-0 >/tmp/vmtest-nested.log 2>&1 & "
              "for i in $(seq 100); do [ -S $XDG_RUNTIME_DIR/vmtest-nested-0 ] && break; sleep 0.1; done; "
              "[ -S $XDG_RUNTIME_DIR/vmtest-nested-0 ] || echo WAIT-TIMEOUT:vmtest-nested-0; "
              f"DISPLAY=:43 WAYLAND_DISPLAY=vmtest-nested-0 {DP} connect; "
              f"{T}-spawnclient {_shlex.quote(json.dumps(nested))}; "
              f"{T}-spawnclient {_shlex.quote(json.dumps(plain))}; "
              "kill %1"
          )
          out = alice_run(f"env DISPLAY=:42 {RUN} --profile {PROF_PATH} -- {CFG['bash']}/bin/bash -c "
                          + _shlex.quote(script), "/tmp/steam-display.err")
          sh("pkill -f '[d]isplayprobe serve' || true; rm -f /tmp/.X11-unix/X42")
          lines = [json.loads(ln) for ln in out.splitlines() if ln.startswith("{")]
          machine.log(json.dumps(lines, indent=1)[:6000] + "\n" + sh("cat /tmp/steam-display.err | tail -n 20"))
          check("WAIT-TIMEOUT" not in out, f"the nested Wayland server did not start: {out}\n"
                + sh("cat /tmp/vmtest-nested.log || true"))
          check(len(lines) == 3, f"display check output: {out}")
          own, rn, rp = lines[0], lines[1]["calls"][0], lines[2]["calls"][0]
          # the caller itself reaches its nested servers
          check(own["x11"] == "nested-x" and own["wayland"] == "nested-wl", f"caller: {own}")
          check(rn["status"] == 0 and rp["status"] == 0, f"relaunches: {rn} {rp}\n{portal_log()}")
          pn = json.loads([ln for ln in rn["output"].splitlines() if ln.startswith("{")][0])
          pp = json.loads([ln for ln in rp["output"].splitlines() if ln.startswith("{")][0])
          machine.log(f"relaunch with the caller's display: {pn}\nrelaunch without: {pp}")
          check(pn["DISPLAY"] == ":43" and pn["x11"] == "nested-x",
                f"the relaunch did not get the caller's X display: {pn}")
          check(pn["WAYLAND_DISPLAY"] == "vmtest-nested-0" and pn["wayland"] == "nested-wl",
                f"the relaunch did not get the caller's Wayland display: {pn}")
          # flatnix's own filtered Xauthority stays (as Flatpak's)
          check(pn["XAUTHORITY"] == "/run/flatpak/Xauthority", f"XAUTHORITY {pn['XAUTHORITY']}")
          # without a display of its own the caller's session display stays
          check(pp["DISPLAY"] == ":42" and pp["x11"] == "session-x", f"plain relaunch: {pp}")
          check(pp["WAYLAND_DISPLAY"] is not None and pp["WAYLAND_DISPLAY"] != "vmtest-nested-0",
                f"plain relaunch: the session's Wayland display expected: {pp}")

      with subtest("hostile relaunch requests exit 125"):
          for what, extra in [
              ("non-O_PATH usr-fd", {"usr_fd": {"path": f"{RT}/usr", "opath": False}}),
              ("usr-fd of a file", {"usr_fd": {"path": f"{RT}/file"}}),
              ("usr-fd of the sandbox's /usr", {"usr_fd": {"path": "/usr"}}),
              ("usr-fd of /etc", {"usr_fd": {"path": "/etc"}}),
          ]:
              spec = {"argv": [f"{T}-spawnprobe", "bad", "exit", "0"], "flags": EMPTY_APP, **extra}
              c = json.loads(inside(f"{T}-spawnclient {_shlex.quote(json.dumps(spec))}").strip().splitlines()[-1])["calls"][0]
              soft((c["status"] == 125 << 8 or c["error"] is not None) and c["probe"] is None, f"{what}: {c}")
          for bad in ["--bind=/ /", "-x"]:
              spec = {"argv": [bad], "flags": 0}
              c = json.loads(inside(f"{T}-spawnclient {_shlex.quote(json.dumps(spec))}").strip().splitlines()[-1])["calls"][0]
              soft(c["status"] == 125 << 8, f"relaunch argv[0] {bad!r}: {c}")
          # a tree with a path below it that the caller has hidden: bwrap
          # would mount the host's tree, so the relaunch would see it
          PV = f"{DATA}/vmtest-pv"
          alice(f"mkdir -p {PV}/secret {PV}/bin && echo TOPSECRET > {PV}/secret/key.txt")
          seen = json.loads(inside(f"{T}-spawnprobe ref exit 0 {PV}/secret/key.txt").splitlines()[0])
          check(not seen["readable"][f"{PV}/secret/key.txt"].startswith("TOPSECRET"),
                "Steam's sandbox reads its hidden path itself")
          for what, extra, probe in [
              ("usr-fd above a hidden path", {"usr_fd": {"path": PV}}, "/usr/secret/key.txt"),
              ("app-fd above a hidden path", {"app_fd": {"path": PV}}, "/app/secret/key.txt"),
          ]:
              spec = {"argv": [f"{T}-spawnprobe", "hidden", "exit", "0", probe], "flags": 0, **extra}
              c = json.loads(inside(f"{T}-spawnclient {_shlex.quote(json.dumps(spec))}").strip().splitlines()[-1])["calls"][0]
              leaked = str(((c["probe"] or {}).get("readable") or {}).get(probe, "")).startswith("TOPSECRET")
              soft(not leaked and (c["status"] == 125 << 8 or c["error"] is not None), f"{what}: {c}")
          left = sh(f"ls /run/user/{UID}/.flatnix/instances || true").split()
          machine.log(f"records after the relaunches: {left}")

      with subtest("Steam starts offline inside the sandbox"):
          XA = f"{HOME}/.Xauthority"
          alice(f"{CFG['xauth']}/bin/xauth -f {XA} add :0 MIT-MAGIC-COOKIE-1 0123456789abcdef0123456789abcdef")
          alice(f"{CFG['xwayland']}/bin/Xwayland :0 -auth {XA} -nolisten tcp >/tmp/vmtest-xwayland.log 2>&1 &")
          machine.wait_until_succeeds("test -S /tmp/.X11-unix/X0", timeout=60)
          alice(f"systemd-run --user --unit=vmtest-steam --setenv=DISPLAY=:0 --setenv=XAUTHORITY={XA} --setenv=FLATNIX_DEBUG=1 "
                f"--property=Type=exec {STEAM}")
          seen: dict[str, dict] = {}
          t0 = time.time()
          while time.time() - t0 < 240:
              out = sh(CFG["procScan"])
              for line in out.splitlines():
                  pid, name, st, cls, cmd = (line.split("|", 4) + [""] * 5)[:5]
                  if "flatnix-run" in cmd or "systemd-run" in cmd or not cmd.strip():
                      continue
                  # a process that exited while it was read: procScan skips
                  # it, and an incomplete line is never recorded either
                  if not st.strip() or not cls.strip():
                      continue
                  # the first complete record of a command line is kept
                  seen.setdefault(cmd.strip(), {"pid": pid, "name": name, "status": st, "elfclass": cls})
              if any(re.search(r"ubuntu12_32/steam(\s|$)", k) for k in seen):
                  break
              if t0 + 30 < time.time() and alice("systemctl --user is-active vmtest-steam || true").strip() != "active":
                  break
              time.sleep(1)  # sleep-ok: the poll interval of the process scan
          machine.log("Steam processes seen:\n" + json.dumps(seen, indent=1)[:8000])
          machine.log(sh("ls -la " + DATA + "/data/Steam 2>&1 | head -40 || true"))
          machine.log(sh("grep -v -E 'os-release|Gdk-WARN|Gtk-WARN' " + DATA + "/data/Steam/logs/console-linux.txt 2>&1 | tail -n 200 || true"))
          machine.log(sh("journalctl --user-unit vmtest-steam _UID=1000 --no-pager -o cat 2>/dev/null | tail -n 60 || "
                         "journalctl _UID=1000 --no-pager -o cat | tail -n 60"))
          machine.log(alice("systemctl --user status vmtest-steam --no-pager 2>&1 | head -n 30 || true"))
          machine.log(alice("swaymsg -t get_tree 2>/dev/null | grep -E '\"(app_id|class|title|name)\"' | head -40 || true"))
          check(bool(seen), "no Steam process ran")
          for cmd, v in seen.items():
              check(v["name"] in ("", APP), f"{cmd}: runs as {v['name']}")
              if v["name"] == APP:
                  check("Seccomp: 2" in v["status"] and "NoNewPrivs: 1" in v["status"], f"{cmd}: {v['status']}")
          inside_steam = [k for k, v in seen.items() if v["name"] == APP]
          check(bool(inside_steam), f"no Steam process inside the sandbox: {seen}")
          # XDG_DATA_HOME is ~/.var/app/<id>/data (Flatpak's layout)
          check(sh(f"test -f {DATA}/data/Steam/steam.sh && echo y || echo n").strip() == "y",
                "the bootstrap was not unpacked into Steam's data directory")
          # Steam's own sub-sandbox check (steam-runtime-tools
          # check-requirements: steam-runtime-launch-client --app-path=
          # --share-pids, a relaunch through flatnix-spawn) passes, then the
          # 32-bit client runs and stops at its update without the network
          machine.wait_until_succeeds(
              f"grep -qE 'needs to be online|requirements are satisfied' {DATA}/data/Steam/logs/console-linux.txt",
              timeout=60)
          console = sh(f"cat {DATA}/data/Steam/logs/console-linux.txt")
          check("Steam client's requirements are satisfied" in console,
                "Steam's check-requirements failed (its Spawn sub-sandbox check)")
          # The 32-bit client (ubuntu12_32/steam) runs briefly: its process
          # is seen by the poll or its own messages ("Download failed",
          # "needs to be online") reach the console log. Every process of
          # Steam's unit is in the sandbox (checked above).
          machine.wait_until_succeeds(
              f"grep -qE 'needs to be online|Download failed' {DATA}/data/Steam/logs/console-linux.txt || "
              # the unit's state, not a failed systemctl call
              + as_alice(unit_stopped("vmtest-steam", transient=True)),
              timeout=90)
          console = sh(f"cat {DATA}/data/Steam/logs/console-linux.txt")
          client = [k for k in inside_steam if re.search(r"ubuntu12_32/steam(\s|$)", k)]
          i386 = [k for k, v in seen.items() if v["name"] == APP and v["elfclass"] == "01"]
          machine.log(f"OBSERVED: 32-bit client process seen by the poll: {client} (ELFCLASS32: {i386})")
          check(bool(client) or "needs to be online" in console or "Download failed" in console,
                f"the 32-bit Steam client did not run in the sandbox: {seen}")
          # how far the client gets offline is logged, not asserted
          last = [ln for ln in console.splitlines() if "Fatal" in ln or "online" in ln or "Download failed" in ln]
          machine.log(f"OBSERVED: offline end of the Steam client: {last[-3:]}")
          machine.succeed(f"test ! -e {HOME}/.local/share/Steam")
          machine.succeed(f"test ! -e {HOME}/.steam")
          sh("pkill -u alice -f 'ubuntu12_32|steam' || true")
          alice("systemctl --user stop vmtest-steam || true")
          sh("pkill -x Xwayland || true")

      machine.log(portal_log())
      check(not failures, "failures:\n  " + "\n  ".join(failures))
    '';
}
