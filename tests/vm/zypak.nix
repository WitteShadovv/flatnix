# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-zypak: Chromium and Electron keep their own sandbox inside flatnix
# through zypak and Spawn sub-sandboxes (docs/spawn.md 6, 10.3). chromium,
# element-desktop, signal-desktop, flatnix-vmtest-fhs-element
# (element-desktop behind a buildFHSEnv launcher whose runScript is its FHS
# path, kind detected in the program that runScript runs) and (zypak mode
# only) mqttx, an Electron AppImage in FHS mode (its sandboxed renderers
# forked from a zygote that runs with the FHS root and the caller's ld.so
# cache), from the binary cache, in the headless
# sway session with software rendering, Spawn in its default mode A
# (flatnix's own flatnix-flatpak-portal.service, no services.flatpak;
# docs/spawn.md 2.2), `chromiumSandbox = { browsers = "zypak";
# electron = "zypak"; }`:
#
#   * profiles: layer nix-zypak:<why>, command.wrapper =
#     flatnix-zypak-launch, no --no-sandbox, no ELECTRON_DISABLE_SANDBOX,
#     options.spawn = sandbox, zypak in the store closure,
#     ZYPAK_SANDBOX_FILENAME = the setuid helper's file name where it is not
#     zypak's default; the manifest's engine evidence (docs/spawn.md 6.5:
#     signatures in the programs, never names) agrees with the Flathub base;
#   * each app runs as a user service, owns a window in sway that came
#     through its Wayland security context (sandbox_app_id = app ID);
#   * the browser process: flatnix's seccomp filter only
#     (Seccomp_filters 1), /.flatpak-info of the app, no --no-sandbox;
#   * every renderer: Seccomp_filters 2 (Chromium's seccomp-bpf on top of
#     flatnix's), NoNewPrivs, its own pid namespace (a child of the
#     browser's: one more NSpid level), its own network namespace with only
#     `lo`, its own mount namespace without ~/.var/app, /.flatpak-info with
#     sandbox=true;
#   * chrome://sandbox (read through the DevTools protocol): layer 1 SUID
#     (zypak), PID and network namespaces, Seccomp-BPF with TSYNC,
#     "adequately sandboxed";
#   * `systemctl --user stop` (SIGTERM to every process of the unit, the
#     D-Bus proxy included) does not close an app's bus before the app
#     has exited;
#   * after the apps stop, no sub-instance record is left.
#
# mode = "disabled" (vm-zypak-off, the negative control): the same apps with
# `chromiumSandbox = "disabled"`; chromium (--no-sandbox) runs with
# Seccomp_filters 1 renderers in the browser's namespaces and
# chrome://sandbox says "NOT adequately sandboxed"; the Electron apps, with
# ELECTRON_DISABLE_SANDBOX removed again by the user layer, die at start in
# Chromium's sandbox setup: without zypak they need the variable.
{
  pkgs,
  flatnixModule,
  common,
  mode ? "zypak",
  preconditionsOnly ? false,
  ...
}:

let
  zypak = mode == "zypak";
  # An Electron app behind a buildFHSEnv launcher whose runScript is the
  # app's FHS path (`runScript = "/bin/<name>"`, as nixpkgs writes it for
  # vendor builds), with a desktop entry of its own whose ID is not on
  # Flathub (so no Flathub base app): the engine, and so the
  # chromiumSandbox handling, comes only from the program the runScript
  # runs inside the FHS root (docs/spawn.md 6.5).
  fhsElement = pkgs.buildFHSEnv {
    name = "flatnix-vmtest-fhs-element";
    targetPkgs = p: [ p.element-desktop ];
    runScript = "/bin/element-desktop";
    extraInstallCommands = ''
      mkdir -p $out/share/applications
      printf '[Desktop Entry]\nType=Application\nName=fhs-element\nExec=flatnix-vmtest-fhs-element %%U\n' \
        > $out/share/applications/org.flatnix.VmtestFhsElement.desktop
    '';
  };
  apps = {
    chromium = {
      appId = "org.chromium.Chromium";
      bin = "chromium";
      exe = "chromium-unwrapped";
      kind = "browsers";
      # the setuid helper nixpkgs' wrapper names in CHROME_DEVEL_SANDBOX
      helper = "__chromium-suid-sandbox";
      args = "--ozone-platform=wayland --disable-gpu --no-first-run --remote-debugging-port=9333 about:blank";
    };
    element-desktop = {
      appId = "im.riot.Riot";
      bin = "element-desktop";
      exe = "electron-unwrapped";
      kind = "electron";
      args = "--disable-gpu";
    };
    signal-desktop = {
      appId = "org.signal.Signal";
      bin = "signal-desktop";
      exe = "electron-unwrapped";
      kind = "electron";
      args = "--disable-gpu";
      # Signal's main window has webPreferences.sandbox = false (no
      # app.enableSandbox()): Electron starts that renderer outside
      # Chromium's sandbox, on the host as well.
      sandboxedRenderer = false;
    };
    # FHS mode, kind from the program the runScript runs (no Flathub base);
    # in both modes, like the other Electron apps
    flatnix-vmtest-fhs-element = {
      appId = "org.flatnix.VmtestFhsElement";
      package = fhsElement;
      bin = "flatnix-vmtest-fhs-element";
      exe = "electron-unwrapped";
      kind = "electron";
      args = "--disable-gpu";
      fhs = true;
      programEngine = true;
    };
  }
  // pkgs.lib.optionalAttrs zypak {
    # An Electron app packaged from its AppImage (appimageTools.wrapType2):
    # FHS mode, the binary runs unpatched from the `-extracted` store path
    # with the FHS root's loader and libraries, also as the zygote in the
    # Spawn sub-sandbox. The package's desktop file does not name its
    # Flathub ID, so the test sets it (`appId`); the Electron kind then
    # comes from the Flathub base. Only in zypak mode (the negative control
    # is about Chromium's own sandbox code, the same in every Electron app).
    mqttx = {
      appId = "com.emqx.MQTTX";
      setAppId = true;
      bin = "mqttx";
      exe = "-extracted/";
      kind = "electron";
      # Electron < 38 starts on X11 unless told otherwise; the session has
      # no DISPLAY for it (x11 policy wayland-preferred). Its main window
      # has webPreferences.sandbox = false, as Signal's; Electron's
      # --enable-sandbox (app.enableSandbox()) sandboxes every renderer, so
      # the FHS root is used by sandboxed children of the zygote too, not
      # only by its exec.
      args = "--ozone-platform=wayland --disable-gpu --enable-sandbox";
      fhs = true;
    };
  };
in
{
  name = "flatnix-zypak${if zypak then "" else "-off"}";

  nodes.machine =
    { lib, ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      virtualisation.memorySize = lib.mkForce 4096;
      virtualisation.cores = lib.mkForce 4;
      security.flatnix = {
        enable = true;
        chromiumSandbox = {
          browsers = mode;
          electron = mode;
        };
        apps = lib.filterAttrs (_: v: v != { }) (
          lib.mapAttrs (
            _: a:
            lib.optionalAttrs (a.setAppId or false) { inherit (a) appId; }
            // lib.optionalAttrs (!zypak && a.kind == "electron") {
              environment.ELECTRON_DISABLE_SANDBOX = null;
            }
          ) apps
        );
      };
      environment.systemPackages = lib.mapAttrsToList (n: a: a.package or pkgs.${n}) apps;
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        zypak = "${nodes.machine.security.flatnix.zypakPackage}";
      }
      // common.nodeCfg nodes
    )
    + ''
      APPS = json.loads(r"""${
        builtins.toJSON (pkgs.lib.mapAttrs (_: a: removeAttrs a [ "package" ]) apps)
      }""")
      ZYPAK = ${if zypak then "True" else "False"}
      SWAYMSG = "${pkgs.sway}/bin/swaymsg"
      PY = CFG["python"]
      INSPECT = "${./zypakinspect.py}"
      CDP = "${./cdp.py}"
      LAUNCH = CFG["zypak"] + "/bin/flatnix-zypak-launch"
      U = CFG["user"]
      # seconds an app runs before the stop subtest stops it
      SETTLE = 50
      failures: list[str] = []


      def soft(cond: bool, msg: str) -> None:
          if not cond:
              machine.log(f"FAIL: {msg}")
              failures.append(msg)


      def views(node, acc):
          if node.get("pid") and node.get("type") in ("con", "floating_con"):
              acc.append(node)
          for k in ("nodes", "floating_nodes"):
              for n in node.get(k, []):
                  views(n, acc)
          return acc


      def procs(exe: str) -> list[dict]:
          return json.loads(sh(f"{PY} -I {INSPECT} {exe} {HOME}"))


      def table(ps: list[dict]) -> str:
          return "\n".join(
              "  {pid:>6} {type:<26} filters={filters} nnp={noNewPrivs} pidns={pidns} netns={netns} "
              "nspid={nspid} netdev={netdev} sandbox={sandboxInfo} varApp={varApp} "
              "nosandbox={noSandboxArg} eds={electronDisableSandbox}".format(
                  pidns=(p["ns"]["pid"] or "")[-11:-1], netns=(p["ns"]["net"] or "")[-11:-1], **p
              )
              for p in ps
          )


      def portal_journal() -> str:
          return machine.execute(
              "journalctl --no-pager -o cat _SYSTEMD_USER_UNIT=flatnix-flatpak-portal.service | tail -n 80"
          )[1]


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("flatnix's portal runs flatnix-spawn"):
              env = machine.succeed(as_alice("systemctl --user show -p Environment flatnix-flatpak-portal.service"))
              check("flatnix-spawn-program" in env, f"flatnix-flatpak-portal environment: {env}")

          for name, a in APPS.items():
              app_id = a["appId"]
              bin_path = f"/run/current-system/sw/bin/{a['bin']}"
              unit = f"vmtest-{name}"

              with subtest(f"{name}: profile"):
                  run, prof_path, orig = wrapper_script(bin_path)
                  prof = read_json(prof_path)
                  check(prof["appId"] == app_id, f"app id {prof['appId']}")
                  layers = prof["match"]["layers"]
                  env = prof["permissions"].get("environment", {})
                  cmd = prof["command"]
                  machine.log(f"{name}: layers {layers} environment {env} command.wrapper {cmd.get('wrapper')} extraArgs {cmd.get('extraArgs')} spawn {prof['options'].get('spawn')}")
                  closure = set(sh(f"cat {prof['storeClosure']}").split())
                  # docs/spawn.md 6.5: the engine by its signatures
                  manifest = read_json(store_root(prof_path) + "/nix-support/flatnix-manifest.json")
                  grp = next(g for g in manifest["groups"] if g["appId"] == app_id)
                  engine = grp.get("engine") or ""
                  machine.log(f"{name}: engine {engine}")
                  electron = a["kind"] == "electron"
                  check(grp.get("chromiumKind") == ("electron" if electron else "chromium"), f"chromiumKind {grp.get('chromiumKind')}")
                  if a.get("fhs"):
                      check(bool(prof.get("fhs", {}).get("rootfs")), f"no FHS root: {prof.get('fhs')}")
                  if a.get("fhs") and not a.get("programEngine"):
                      # an AppImage: the programs are found at run time (the
                      # launcher execs the extracted tree), the kind comes
                      # from the Flathub base
                      check(not ZYPAK or "nix-zypak:base" in layers, f"layers {layers}")
                  else:
                      # FHS mode: found in the program the launcher's
                      # runScript runs inside the FHS root
                      if a.get("fhs"):
                          check(any(x.endswith(":program") for x in layers), f"layers {layers}")
                      check(engine.startswith("Chromium setuid-sandbox host"), f"engine {engine}")
                      check(("ELECTRON_DISABLE_SANDBOX" in engine) == electron, f"engine {engine}")
                      helper = engine.split("; setuid helper ", 1)[1] if "; setuid helper " in engine else ""
                      check("/" + (a.get("helper") or "chrome-sandbox") + " " in helper + " ", f"engine {engine}")
                  if ZYPAK:
                      check(env.get("ZYPAK_SANDBOX_FILENAME") == a.get("helper"), f"environment {env}")
                      check(any(x.startswith("nix-zypak:") for x in layers), f"layers {layers}")
                      check(cmd.get("wrapper") == [LAUNCH], f"command.wrapper {cmd.get('wrapper')}")
                      check(cmd.get("extraArgs", []) == [], f"extraArgs {cmd.get('extraArgs')}")
                      check("ELECTRON_DISABLE_SANDBOX" not in env, f"environment {env}")
                      check(prof["options"].get("spawn") == "sandbox", f"options.spawn {prof['options'].get('spawn')}")
                      check(CFG["zypak"] in closure, "zypak not in the store closure")
                  else:
                      check("wrapper" not in cmd, f"command.wrapper {cmd.get('wrapper')}")
                      check(CFG["zypak"] not in closure, "zypak in the store closure")
                      if a["kind"] == "browsers":
                          check(cmd.get("extraArgs") == ["--no-sandbox"], f"extraArgs {cmd.get('extraArgs')}")
                      else:
                          check(env.get("ELECTRON_DISABLE_SANDBOX", "absent") is None, f"environment {env}")

              with subtest(f"{name}: start"):
                  since = machine.succeed("date +%s").strip()
                  alice(f"systemd-run --user --unit={unit} --property=Type=exec {bin_path} {a['args']}")
                  # Electron with software GL is slow; 20 s as in vm-electron
                  machine.sleep(20)  # sleep-ok: the app must still run after 20 s (a duration, not a wait)
                  active = machine.execute(as_alice(f"systemctl --user is-active {unit}"))[1].strip()
                  jlog = machine.execute(
                      f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={unit}.service | grep -v -e EGL -e ANGLE -e egl -e gl_display -e GLDisplay | tail -n 60"
                  )[1]
                  machine.log(f"{name}: unit {active}\n{jlog}")

              if not ZYPAK and a["kind"] == "electron":
                  with subtest(f"{name}: dies without ELECTRON_DISABLE_SANDBOX"):
                      trace = machine.execute(
                          f"journalctl --no-pager -o cat -t systemd-coredump --since=@{since} | grep -m1 -o 'SetuidSandboxHost[0-9A-Za-z_]*'"
                      )[1]
                      check(active != "active", f"{name} runs without zypak and without the variable")
                      check(
                          any(m in (jlog + trace).lower() for m in ("suid sandbox helper", "no usable sandbox", "setuidsandboxhost")),
                          f"{name} did not fail on the sandbox:\n{jlog}",
                      )
                  continue

              with subtest(f"{name}: alive with a sandboxed window"):
                  if active != "active":
                      machine.log("portal journal:\n" + portal_journal())
                  check(active == "active", f"{name} is not running after 20 s ({active}):\n{jlog}")
                  mine: list = wait_for(
                      lambda: [
                          v
                          for v in views(json.loads(alice(f"{SWAYMSG} -t get_tree")), [])
                          if v.get("sandbox_app_id") == app_id
                      ],
                      timeout=90,
                      interval=1,
                  )
                  check(bool(mine), f"no window of {app_id} in sway's tree")
                  v = mine[0]
                  check(v.get("sandbox_engine") == "org.flatpak", f"sandbox_engine {v.get('sandbox_engine')}")

              with subtest(f"{name}: processes"):
                  ps: list[dict] = []

                  def split(ps: list[dict]) -> tuple[list[dict], list[dict]]:
                      # zypak: processes in Spawn sub-sandboxes (/.flatpak-info
                      # sandbox=true); the first of each is the zygote zypak
                      # started, the others are what it forked (renderers and
                      # other sandboxed children; Chromium's process title in
                      # them may still read --type=zygote). Without zypak:
                      # the --type=renderer processes.
                      if not ZYPAK:
                          return [], [p for p in ps if p["type"] == "renderer"]
                      sub = [p for p in ps if p["sandboxInfo"]]
                      pids = {p["pid"] for p in sub}
                      roots = [p for p in sub if p["ppid"] not in pids]
                      return roots, [p for p in sub if p["ppid"] in pids]

                  for _ in range(30):
                      ps = [p for p in procs(a["exe"]) if p["app"] == app_id]
                      if split(ps)[1]:
                          break
                      machine.sleep(1)  # sleep-ok: the poll interval (the loop waits for a renderer)
                  zygotes, renderers = split(ps)
                  machine.log(
                      f"{name}: processes\n{table(ps)}\n"
                      f"  sub-sandbox zygotes {[p['pid'] for p in zygotes]}, children {[p['pid'] for p in renderers]}"
                  )
                  browsers = [p for p in ps if p["type"] == "browser" and not p["sandboxInfo"]]
                  check(len(browsers) >= 1, f"{name}: no browser process")
                  b = min(browsers, key=lambda p: p["pid"])
                  unsandboxed = [p for p in ps if p["type"] == "renderer" and not p["sandboxInfo"]]
                  if unsandboxed:
                      machine.log(f"{name}: renderers outside a sub-sandbox (the app's own choice): {[p['pid'] for p in unsandboxed]}")
                  if a.get("sandboxedRenderer", True) or not ZYPAK:
                      check(bool(renderers), f"{name}: no renderer process")
                  if ZYPAK:
                      check(bool(zygotes), f"{name}: no zygote in a Spawn sub-sandbox")
                  check(b["filters"] == "1", f"{name}: browser Seccomp_filters {b['filters']}")
                  check(b["seccomp"] == "2" and b["noNewPrivs"] == "1", f"{name}: browser seccomp {b['seccomp']} nnp {b['noNewPrivs']}")
                  check(b["flatnixInfo"], f"{name}: browser without flatnix /.flatpak-info")
                  if ZYPAK:
                      # flatnix adds nothing; Electron itself passes --no-sandbox to the
                      # renderers of windows with webPreferences.sandbox = false
                      check(not b["noSandboxArg"], f"{name}: --no-sandbox on the browser process")
                      if a["kind"] == "browsers":
                          check(not any(p["noSandboxArg"] for p in ps), f"{name}: --no-sandbox on a process")
                      machine.log(f"{name}: processes with --no-sandbox: {[(p['pid'], p['type']) for p in ps if p['noSandboxArg']]}")
                      check(not b["electronDisableSandbox"], f"{name}: ELECTRON_DISABLE_SANDBOX in the browser's environment")
                      for z in zygotes:
                          zid = f"{name}: sub-sandbox zygote {z['pid']}"
                          soft(z["ns"]["pid"] != b["ns"]["pid"] and z["ns"]["net"] != b["ns"]["net"], f"{zid}: in the browser's namespaces")
                          soft(z["netdev"] == ["lo"] and not z["varApp"], f"{zid}: netdev {z['netdev']} varApp {z['varApp']}")
                          if a.get("fhs"):
                              # the caller's ld.so cache (built by its init
                              # script) arrived unchanged (docs/spawn.md 5.2)
                              cache = "root/run/flatnix/fhs/ld.so.cache"
                              same = machine.execute(f"test -s /proc/{b['pid']}/{cache} && cmp /proc/{b['pid']}/{cache} /proc/{z['pid']}/{cache}")
                              soft(same[0] == 0, f"{zid}: not the browser's ld.so cache: {same[1]}")
                      for r in renderers:
                          rid = f"{name}: renderer {r['pid']}"
                          soft(r["filters"] == "2", f"{rid}: Seccomp_filters {r['filters']} (Chromium's seccomp-bpf missing)")
                          soft(r["seccomp"] == "2" and r["noNewPrivs"] == "1", f"{rid}: Seccomp {r['seccomp']} NoNewPrivs {r['noNewPrivs']}")
                          soft(r["capEff"] == "0000000000000000", f"{rid}: CapEff {r['capEff']}")
                          soft(r["ns"]["pid"] != b["ns"]["pid"], f"{rid}: in the browser's pid namespace")
                          soft(len(r["nspid"]) > len(b["nspid"]), f"{rid}: NSpid {r['nspid']} not below the browser's {b['nspid']}")
                          soft(r["ns"]["net"] != b["ns"]["net"], f"{rid}: in the browser's network namespace")
                          soft(r["netdev"] == ["lo"], f"{rid}: network interfaces {r['netdev']}")
                          soft(r["ns"]["mnt"] != b["ns"]["mnt"], f"{rid}: in the browser's mount namespace")
                          soft(not r["varApp"], f"{rid}: ~/.var/app visible")
                          soft(r["sandboxInfo"], f"{rid}: /.flatpak-info without sandbox=true")
                  else:
                      for r in renderers:
                          rid = f"{name}: renderer {r['pid']}"
                          soft(r["filters"] == "1", f"{rid}: Seccomp_filters {r['filters']} with --no-sandbox")
                          soft(r["ns"]["pid"] == b["ns"]["pid"], f"{rid}: own pid namespace with --no-sandbox")

              if a["kind"] == "browsers":
                  with subtest(f"{name}: chrome://sandbox"):
                      page = machine.execute(as_alice(f"{PY} -I {CDP} 9333 chrome://sandbox 30 'adequately sandboxed'"), timeout=120)[1]
                      machine.log(f"{name}: chrome://sandbox\n{page}")
                      lines = {ln.split("\t", 1)[0].strip(): ln.split("\t", 1)[1].strip() for ln in page.splitlines() if "\t" in ln}
                      if ZYPAK:
                          soft(lines.get("Layer 1 Sandbox") == "SUID", f"Layer 1 Sandbox {lines.get('Layer 1 Sandbox')}")
                          soft(lines.get("PID namespaces") == "Yes", f"PID namespaces {lines.get('PID namespaces')}")
                          soft(lines.get("Network namespaces") == "Yes", f"Network namespaces {lines.get('Network namespaces')}")
                          soft(lines.get("Seccomp-BPF sandbox") == "Yes", f"Seccomp-BPF sandbox {lines.get('Seccomp-BPF sandbox')}")
                          soft(lines.get("Seccomp-BPF sandbox supports TSYNC") == "Yes", "no TSYNC")
                          soft("You are adequately sandboxed." in page, "not 'adequately sandboxed'")
                      else:
                          soft(lines.get("Seccomp-BPF sandbox") == "No", f"Seccomp-BPF sandbox {lines.get('Seccomp-BPF sandbox')}")
                          soft("You are NOT adequately sandboxed." in page, "not 'NOT adequately sandboxed'")

              with subtest(f"{name}: stop"):
                  # systemd sends SIGTERM to every process of the unit at
                  # once, the D-Bus proxy included. The proxy must outlive
                  # the app (architecture.md 6.7): one that died first
                  # closed the bus under an app that was still shutting
                  # down, and Chromium aborts on that (seen with Electron
                  # 33). Stopped once fully started (bus clients and
                  # shutdown handling are set up after the first window).
                  ran = int(machine.succeed("date +%s").strip()) - int(since)
                  if ran < SETTLE:
                      machine.sleep(SETTLE - ran)  # sleep-ok: a minimum run time before the stop (see above)
                  stopped = machine.succeed("date +%s").strip()
                  alice(f"systemctl --user stop {unit}")
                  left = wait_gone(lambda: [p for p in procs(a["exe"]) if p["app"] == app_id])
                  soft(left == [], f"{name}: processes left after stop:\n{table(left)}")
                  status = machine.execute(as_alice(f"systemctl --user show -p ExecMainStatus -p Result {unit}"))[1].split()
                  lost = machine.execute(
                      f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={unit}.service --since=@{stopped} | grep 'D-Bus connection was disconnected'"
                  )[1].strip()
                  # Not a failure: other crashes on a unit-wide SIGTERM,
                  # which also ends the app's helper processes under it
                  # (Electron 33: "GPU process isn't usable. Goodbye.")
                  crashes = machine.execute(
                      f"journalctl --no-pager -o cat -t systemd-coredump --since=@{stopped} | grep 'terminated abnormally'"
                  )[1].strip()
                  machine.log(f"{name}: after stop {status}; crashes: {crashes or 'none'}")
                  soft(lost == "", f"{name}: lost its D-Bus connection on stop:\n{lost}")

          with subtest("no sub-instance records left"):
              recs = wait_gone(
                  lambda: machine.execute(f"ls /run/user/{CFG['uid']}/.flatnix/instances/ 2>/dev/null")[1].split()
              )
              machine.log(f"records left: {recs}")
              soft(recs == [], f"instance records left after every app stopped: {recs}")
              if ZYPAK:
                  machine.log("portal journal:\n" + portal_journal())

          if failures:
              raise Exception("vm-zypak failures:\n  " + "\n  ".join(failures))
    '';
}
