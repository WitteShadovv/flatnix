# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-electron: Electron apps from nixpkgs (element-desktop, signal-desktop)
# and a Chromium-family browser (chromium) run wrapped in the headless sway
# session (architecture.md 8, item 3).
#
# flatnix has no user namespaces inside the sandbox (--disable-userns plus
# the seccomp clone rule) and no setuid helper (NoNewPrivs), so Chromium's
# own sandbox cannot start; Flathub's zypak needs the
# org.freedesktop.portal.Flatpak Spawn sub-sandboxes, which flatnix does not
# implement. The builder therefore adds ELECTRON_DISABLE_SANDBOX=1 to
# Electron apps (layer `nix-electron:*`) and `--no-sandbox` as
# command.extraArgs to Chromium-family browsers (layer `nix-chromium:*`),
# which have no environment switch. This test checks that:
#   * the profiles carry the layer and the variable or the argument;
#   * each app, started as a user service, is alive after 20 s, runs in the
#     flatnix sandbox (/.flatpak-info, seccomp, NoNewPrivs, no capabilities),
#     and owns a window in sway's tree that came through the app's Wayland
#     security context (sandbox_engine org.flatpak, sandbox_app_id = app ID);
#   * a grim screenshot of each window is copied to the test output.
#
#
# X11 policy (docs/wayland-only.md 2.3), with the default wayland-preferred
# and Xwayland available on the host (sway's :0, DISPLAY passed to the
# apps): no app gets X11, and each must still render natively through
# Wayland (an xdg_shell view, not Xwayland):
#   * element-desktop and chromium declare wayland + x11 on Flathub: x11
#     becomes fallback-x11 (layer policy:x11=wayland-preferred);
#   * signal-desktop declares wayland + fallback-x11; the test grants it
#     raw X11 in `apps.signal-desktop.permissions` (`--socket=x11`, which
#     resets fallback-x11 as in Flatpak's merge): a user grant is rewritten
#     the same way;
#   * the policy adds no Ozone variables or arguments (no per-tool
#     settings, docs/wayland-only.md 0): no app is started with an
#     --ozone-platform flag, so each picks Wayland on its own (Electron 38
#     and Chromium 140 and later default to --ozone-platform=auto);
#   * the window owner has no DISPLAY and an empty /tmp/.X11-unix.
#
# An x11-only Electron app on this Wayland session (the bug report of
# dev.ftb.ftb-app: Flathub grants --socket=x11 and no Wayland): a minimal
# Electron app (nixpkgs' electron, Chromium 156, which picks its Ozone
# platform from XDG_SESSION_TYPE alone) with replacePermissions
# [ipc, x11]:
#   * flatnix-vmtest-electron-x11 gets XDG_SESSION_TYPE=x11 (the only
#     display in its sandbox, architecture.md 6.6 step 6), picks
#     --ozone-platform=x11 and maps an Xwayland window;
#   * the negative control flatnix-vmtest-electron-x11-forced is the same
#     app with apps.<n>.environment.XDG_SESSION_TYPE = "wayland" (the app's
#     own value wins, so its sandbox environment is what every launch had
#     before the fix): it picks Wayland and exits with "Failed to connect to
#     Wayland display";
#   * Chromium's process singleton across sandboxes (the second part of the
#     report): a second launch while the first runs reaches it through the
#     per-app /tmp and exits (requestSingleInstanceLock() is false, the first
#     gets 'second-instance'); after SIGKILL of the whole instance the
#     SingletonLock (<hostname>-<pid>) stays behind, and the next launch
#     takes the lock, writes its own link and shows its window anyway.
#
# With innerSandbox = true (vm-electron-inner-sandbox, the negative control)
# the user layer unsets the variable again, and chromium's own wrapper
# script is started through flatnix-run with the same profile but as an
# argument of its interpreter (bash is not one of the group's programs, so
# the launcher adds no --no-sandbox; everything else is identical): all must
# then die at start in Chromium's sandbox setup, which shows the rules are
# what make them work.
{
  pkgs,
  flatnixModule,
  common,
  innerSandbox ? false,
  preconditionsOnly ? false,
  ...
}:

let
  apps = {
    element-desktop = {
      appId = "im.riot.Riot";
      bin = "element-desktop";
      layer = "nix-electron:base";
      kind = "electron";
      args = "--disable-gpu";
    };
    signal-desktop = {
      appId = "org.signal.Signal";
      bin = "signal-desktop";
      layer = "nix-electron:base";
      kind = "electron";
      args = "--disable-gpu";
    };
    chromium = {
      appId = "org.chromium.Chromium";
      bin = "chromium";
      layer = "nix-chromium:base";
      kind = "chromium";
      # no --ozone-platform: Chromium picks Wayland on its own
      args = "--disable-gpu --no-first-run about:blank";
    };
  };
  # A minimal Electron app: one window titled after the app, the Ozone
  # platform Chromium picked and the single-instance lock on stdout.
  electronX11App = pkgs.writeTextDir "share/flatnix-vmtest-electron/main.js" ''
    const { app, BrowserWindow } = require("electron");
    const title = "flatnix-vmtest-electron-x11";
    const say = (m) => console.log("FLATNIX-VMTEST: " + m);
    if (!app.requestSingleInstanceLock()) {
      say("no-lock");
      app.quit();
    } else {
      say("lock");
      app.on("second-instance", () => say("second-instance"));
      app.whenReady().then(() => {
        say("ozone=" + app.commandLine.getSwitchValue("ozone-platform"));
        const w = new BrowserWindow({ width: 640, height: 480, title, backgroundColor: "#ff00ff" });
        w.on("page-title-updated", (e) => e.preventDefault());
        w.loadURL("data:text/html,<body style='background:%23ff00ff'><h1>" + title + "</h1></body>");
        w.once("ready-to-show", () => say("shown"));
      });
    }
  '';
  electronX11Pkg = pkgs.writeTextDir "share/flatnix-vmtest-electron/package.json" (
    builtins.toJSON {
      name = "flatnix-vmtest-electron";
      main = "main.js";
    }
  );
  mkElectronX11 =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/share/applications $out/share/flatnix-vmtest-electron
      cp ${electronX11App}/share/flatnix-vmtest-electron/main.js ${electronX11Pkg}/share/flatnix-vmtest-electron/package.json \
        $out/share/flatnix-vmtest-electron/
      cat > $out/bin/${pname} <<EOF
      #!${pkgs.bash}/bin/bash
      exec ${pkgs.electron}/bin/electron $out/share/flatnix-vmtest-electron "\$@"
      EOF
      chmod 0755 $out/bin/${pname}
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Terminal=false
      Categories=Utility;
      EOF
    '';
  x11Electron = {
    flatnix-vmtest-electron-x11 = mkElectronX11 "flatnix-vmtest-electron-x11";
    flatnix-vmtest-electron-x11-forced = mkElectronX11 "flatnix-vmtest-electron-x11-forced";
  };
  x11Only = {
    replacePermissions = true;
    permissions = [
      "--share=ipc"
      "--socket=x11"
    ];
  };
  # Distinct colours and non-black pixel share of a binary PPM (grim -t ppm):
  # an empty sway output is one colour.
  ppmStat = pkgs.writeText "vmtest-ppmstat.py" ''
    import json, sys
    data = open(sys.argv[1], "rb").read()
    fields, pos = [], 0
    while len(fields) < 4:
        while data[pos:pos + 1].isspace():
            pos += 1
        end = pos
        while not data[end:end + 1].isspace():
            end += 1
        fields.append(data[pos:end])
        pos = end
    pos += 1
    w, h = int(fields[1]), int(fields[2])
    px = data[pos:pos + 3 * w * h]
    colours = {px[i:i + 3] for i in range(0, len(px), 3 * 7)}
    lit = sum(1 for i in range(0, len(px), 3 * 7) if px[i:i + 3] != b"\0\0\0")
    print(json.dumps({"w": w, "h": h, "colours": len(colours), "lit": lit / max(1, len(px) // (3 * 7))}))
  '';
in
{
  name = "flatnix-electron${if innerSandbox then "-inner-sandbox" else ""}";

  nodes.machine =
    { lib, ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      # Two Electron apps with software rendering.
      virtualisation.memorySize = lib.mkForce 4096;
      virtualisation.cores = lib.mkForce 4;
      security.flatnix = {
        enable = true;
        # v1 behaviour (docs/spawn.md 6.4 "disabled"): wrapped, Chromium's
        # own sandbox off. Browsers are not wrapped by default, and zypak
        # mode has its own test (vm-zypak).
        chromiumSandbox = {
          browsers = "disabled";
          electron = "disabled";
        };
        apps = lib.mkMerge [
          # raw X11 granted by the user next to Wayland (test fixture,
          # docs/wayland-only.md 2.1): still rewritten to fallback-x11
          { signal-desktop.permissions = [ "--socket=x11" ]; }
          # Flathub's dev.ftb.ftb-app shape: X11, no Wayland
          {
            flatnix-vmtest-electron-x11 = x11Only;
            flatnix-vmtest-electron-x11-forced = x11Only // {
              environment.XDG_SESSION_TYPE = "wayland";
            };
          }
          (lib.mkIf innerSandbox (
            lib.mapAttrs (_: _: { environment.ELECTRON_DISABLE_SANDBOX = null; }) (
              lib.filterAttrs (_: a: a.kind == "electron") apps
            )
          ))
        ];
      };
      environment.systemPackages = [
        pkgs.element-desktop
        pkgs.signal-desktop
        pkgs.chromium
      ]
      ++ lib.attrValues x11Electron
      # the x11-only app's window on Xwayland, read by the test script
      ++ [
        pkgs.xwininfo
        pkgs.xprop
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      import time

      APPS = json.loads(r"""${builtins.toJSON apps}""")
      INNER_SANDBOX = ${if innerSandbox then "True" else "False"}
      SWAYMSG = "${pkgs.sway}/bin/swaymsg"
      XWININFO = "${pkgs.xwininfo}/bin/xwininfo"
      XPROP = "${pkgs.xprop}/bin/xprop"
      GRIM = "${pkgs.grim}/bin/grim"
      # the negative control's chromium dies within seconds; this only bounds
      # a chromium that keeps running (which fails the test)
      DEATH_TIMEOUT = 60


      def views(node, acc):
          if node.get("pid") and node.get("type") in ("con", "floating_con"):
              acc.append(node)
          for k in ("nodes", "floating_nodes"):
              for n in node.get(k, []):
                  views(n, acc)
          return acc


      def status_field(pid, key):
          for ln in sh(f"cat /proc/{pid}/status").splitlines():
              if ln.startswith(key + ":"):
                  return ln.split(":", 1)[1].strip()
          return None


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()
          # Xwayland is available on the host (sway's lazy :0) and every app
          # is started with DISPLAY=:0: the policy, not its absence, keeps
          # X11 away
          machine.wait_until_succeeds("test -S /tmp/.X11-unix/X0", timeout=30)

      if not CFG["preconditionsOnly"]:
          for name, a in APPS.items():
              app_id = a["appId"]
              bin_path = f"/run/current-system/sw/bin/{a['bin']}"
              unit = f"vmtest-{name}"

              with subtest(f"{name}: profile"):
                  run, prof_path, orig = wrapper_script(bin_path)
                  prof = read_json(prof_path)
                  check(prof["appId"] == app_id, f"app id {prof['appId']}")
                  env = prof["permissions"].get("environment", {})
                  layers = prof["match"]["layers"]
                  extra = prof["command"].get("extraArgs", [])
                  machine.log(f"{name}: layers {layers}, environment {env}, extraArgs {extra}")
                  check(a["layer"] in layers, f"{a['layer']} not in {layers}")
                  # X11 policy: no unconditional x11, the policy layer, and no
                  # per-tool Ozone settings
                  socks = prof["permissions"]["context"]["sockets"]
                  check("wayland" in socks and "x11" not in socks and "fallback-x11" in socks, f"sockets {socks}")
                  check("policy:x11=wayland-preferred" in layers, f"no policy layer: {layers}")
                  check(not any(ln.startswith("nix-ozone") for ln in layers), f"nix-ozone layer: {layers}")
                  check(not any("OZONE" in k for k in env), f"Ozone variables: {env}")
                  check(not any("ozone" in x for x in extra), f"Ozone arguments: {extra}")
                  check(prof["options"]["x11"] == "wayland-preferred", f"options {prof['options']}")
                  if a["kind"] == "chromium":
                      check(extra == ["--no-sandbox"], f"extraArgs {extra}")
                      check("ELECTRON_DISABLE_SANDBOX" not in env, f"environment {env}")
                      check(orig in prof["command"]["binaries"].values(), f"{orig} not a group program")
                      # the negative control runs `orig` through its interpreter
                      interp = sh(f"head -n1 {orig}")[2:].split()[0]
                      check(interp not in prof["command"]["binaries"].values(), f"{interp} is a group program")
                      check(store_root(interp) in sh(f"cat {prof['storeClosure']}").split(), f"{interp} outside the closure")
                  elif INNER_SANDBOX:
                      check(extra == [], f"extraArgs {extra}")
                      check(env.get("ELECTRON_DISABLE_SANDBOX", "absent") is None, f"environment {env}")
                  else:
                      check(extra == [], f"extraArgs {extra}")
                      check(env.get("ELECTRON_DISABLE_SANDBOX") == "1", f"environment {env}")

              with subtest(f"{name}: start"):
                  # The VM has no GPU: Chromium's GPU process fails on EGL and Signal
                  # then sometimes never maps its window; --disable-gpu goes
                  # straight to software compositing (arguments pass through
                  # the wrapper and flatnix-run unchanged).
                  if INNER_SANDBOX and a["kind"] == "chromium":
                      # the same wrapper script, but the resolved command is its
                      # interpreter, so the launcher inserts no --no-sandbox; in
                      # the foreground with its output in a file: the transient
                      # unit's journal loses Chromium's last words
                      cmd = f"{run} --profile {prof_path} -- {interp} {orig}"
                      # no core dump (ulimit -c sets the hard limit too, so
                      # nothing below can raise it): systemd-coredump keeps an
                      # aborting process alive until its core is written, which
                      # takes over 20 s on slow runners, so `timeout` would kill
                      # an already dying chromium and count it as running
                      t0 = time.monotonic()
                      rc = machine.execute(as_alice(f"ulimit -c 0; timeout {DEATH_TIMEOUT} {cmd} {a['args']} >/tmp/{unit}.log 2>&1"))[0]
                      took = time.monotonic() - t0
                      active = "active" if rc == 124 else f"exited {rc} after {took:.0f} s"
                      jlog = machine.execute(f"tail -n 60 /tmp/{unit}.log")[1]
                  else:
                      # LimitCORE=0 in the negative control: as above, a dying
                      # app must not stay "active" while its core is written
                      limit = " --property=LimitCORE=0" if INNER_SANDBOX else ""
                      alice(f"systemd-run --user --unit={unit} --property=Type=exec{limit} --setenv=DISPLAY=:0 {bin_path} {a['args']}")
                      # 20 s as the task demands; Electron with software GL is slow
                      machine.sleep(20)  # sleep-ok: the app must still run after 20 s (a duration, not a wait)
                      active = machine.execute(as_alice(f"systemctl --user is-active {unit}"))[1].strip()
                      # by journal field: a failed transient unit is gone for `-u`
                      jlog = machine.execute(f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={unit}.service | tail -n 60")[1]
                  machine.log(f"{name}: unit {active}\n{jlog}")

              if INNER_SANDBOX:
                  with subtest(f"{name}: dies without the rule"):
                      check(active != "active", f"{name} survived with Chromium's sandbox enabled")
                      check(
                          any(m in jlog.lower() for m in ("suid sandbox helper", "no usable sandbox")),
                          f"{name} did not fail on the sandbox:\n{jlog}",
                      )
                  continue

              with subtest(f"{name}: alive with a sandboxed window"):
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
                  tree = json.loads(alice(f"{SWAYMSG} -t get_tree"))
                  allv = [
                      {k: v.get(k) for k in ("pid", "app_id", "shell", "name", "sandbox_engine", "sandbox_app_id")}
                      for v in views(tree, [])
                  ]
                  machine.log(f"{name}: sway views {allv}")
                  if not mine:
                      machine.log(machine.execute(as_alice(
                          f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={unit}.service | grep -v -e EGL -e ANGLE -e egl -e gl_display -e GLDisplay | tail -n 80; "
                          f"systemctl --user status {unit} --no-pager | head -n 40; "
                          f"find {HOME}/.var/app/{app_id} -name '*.log' -exec grep -i -e window -e error {{}} + | tail -n 60"
                      ))[1])
                  check(bool(mine), f"no window of {app_id} in sway's tree: {allv}")
                  v = mine[0]
                  check(v.get("sandbox_engine") == "org.flatpak", f"sandbox_engine {v.get('sandbox_engine')}")
                  # native Wayland, not an Xwayland view
                  check(v.get("shell") == "xdg_shell", f"shell {v.get('shell')}")
                  pid = v["pid"]
                  environ = sh(f"tr '\\0' '\\n' < /proc/{pid}/environ").splitlines()
                  check(not any(e.startswith("DISPLAY=") for e in environ), f"DISPLAY inside: {[e for e in environ if 'DISPLAY' in e]}")
                  check(sh(f"ls -A /proc/{pid}/root/tmp/.X11-unix").strip() == "", "/tmp/.X11-unix not empty inside")
                  info = sh(f"cat /proc/{pid}/root/.flatpak-info")
                  check(f"name={app_id}" in info, f"pid {pid} /.flatpak-info:\n{info}")
                  check(status_field(pid, "Seccomp") == "2", "window owner has no seccomp filter")
                  check(status_field(pid, "NoNewPrivs") == "1", "window owner without NoNewPrivs")
                  check(status_field(pid, "CapEff") == "0000000000000000", "window owner has capabilities")
                  # Flathub's Chromium has filesystems=home (so ~/.ssh shows, as in Flatpak)
                  if "home" not in prof["permissions"]["context"]["filesystems"]:
                      sh(f"test ! -e /proc/{pid}/root{HOME}/.ssh/id_vmtest")
                  # renderers run without Chromium's own sandbox (documented)
                  procs = sh(f"ps -o args= --ppid {pid} --pid {pid} | cut -c1-300")
                  machine.log(f"{name}: processes\n{procs}")

              with subtest(f"{name}: screenshot"):
                  alice(f"{SWAYMSG} '[pid={pid}]' focus; {SWAYMSG} '[pid={pid}]' fullscreen enable")
                  # grab every 0.5 s until the window has content (more
                  # than 16 colours) and two grabs in a row agree, at most 30 s
                  png = f"/tmp/{name}.png"
                  deadline = time.monotonic() + 30
                  prev = None
                  while True:
                      alice(f"{GRIM} -t ppm /tmp/{name}.ppm")
                      st = json.loads(sh(f"{CFG['python']} -I ${ppmStat} /tmp/{name}.ppm"))
                      if (st["colours"] > 16 and st == prev) or time.monotonic() >= deadline:
                          break
                      prev = st
                      time.sleep(0.5)  # sleep-ok: the poll interval between two screenshots
                  alice(f"{GRIM} {png}")
                  machine.copy_from_machine(png)
                  machine.log(f"{name}: screenshot {st}")
                  # an empty sway output is a single colour
                  check(st["colours"] > 16 and st["lit"] > 0.05, f"screenshot looks empty: {st}")

              with subtest(f"{name}: stop"):
                  alice(f"systemctl --user stop {unit}")

      if not CFG["preconditionsOnly"] and not INNER_SANDBOX:
          XE = "/run/current-system/sw/bin/flatnix-vmtest-electron-x11"
          XE_TITLE = "flatnix-vmtest-electron-x11"
          XE_UNIT = "vmtest-electron-x11"


          def named_views(node, acc):
              if node.get("shell") and node.get("name") == XE_TITLE:
                  acc.append({k: node.get(k) for k in ("pid", "shell", "name", "sandbox_app_id")})
              for k in ("nodes", "floating_nodes"):
                  for n in node.get(k, []):
                      named_views(n, acc)
              return acc


          def xe_views():
              return named_views(json.loads(alice(f"{SWAYMSG} -t get_tree")), [])


          def xe_window(timeout=90):
              return wait_for(xe_views, timeout=timeout, interval=1)


          def xe_xwindows():
              """The app's viewable top-level windows on the X server (sway's
              Xwayland, :0): what the app itself mapped, whether or not the
              compositor has made a view of it yet. Xwayland is lazy: when it
              is not running, this starts it, and there is no window."""
              rc, out = machine.execute(as_alice(f"DISPLAY=:0 {XWININFO} -root -children"))
              if rc != 0:
                  return []
              found = []
              for ln in out.splitlines():
                  if f'"{XE_TITLE}"' not in ln:
                      continue
                  wid = ln.split()[0]
                  info = machine.execute(as_alice(f"DISPLAY=:0 {XWININFO} -id {wid}"))[1]
                  if "Map State: IsViewable" in info:
                      found.append(wid)
              return found


          def xe_paired(wids):
              """The X windows that sway's window manager lists as mapped
              (_NET_CLIENT_LIST, set by wlroots once it has paired the X window
              with its Wayland surface), and the full root properties for the
              log."""
              props = machine.execute(as_alice(f"DISPLAY=:0 {XPROP} -root _NET_CLIENT_LIST _NET_CLIENT_LIST_STACKING"))[1]
              listed = next((ln for ln in props.splitlines() if ln.startswith("_NET_CLIENT_LIST(")), "")
              return [w for w in wids if w in listed.replace(",", " ").split()], props


          def xe_mapped(unit, timeout):
              """Wait for the app's X11 window: viewable on Xwayland (what the
              sandbox controls, asserted by the caller), then a view in sway's
              tree. The view is not asserted: wlroots sometimes never pairs a
              mapped X11 window with its Wayland surface (about 1 in 100 starts
              on CI, first starts and restarts alike; the window is viewable,
              has WM_STATE Normal and is in _NET_CLIENT_LIST_STACKING but never
              in _NET_CLIENT_LIST, and a repaint does not help), which is the
              compositor's, not the sandbox's. Returns (X windows, sway views)."""
              xwins = wait_for(xe_xwindows, timeout=timeout, interval=1)
              mine = xe_window(timeout=10) if xwins else []
              if xwins and not mine:
                  paired, props = xe_paired(xwins)
                  log = xe_log(unit)
                  machine.log(
                      f"WARNING (not a failure): X11 window {xwins} is viewable but sway has no view of it "
                      f"(paired by the window manager: {paired}):\n{props}\n{log[-2000:]}"
                  )
              return xwins, mine


          def xe_log(unit):
              return machine.execute(f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={unit}.service")[1]


          def xe_logged(unit, text, timeout=30):
              """Whether `text` reaches the unit's journal within `timeout` s
              (the journal lags behind the window)."""
              try:
                  machine.wait_until_succeeds(
                      f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={unit}.service | grep -qF {shlex.quote(text)}",
                      timeout=timeout,
                  )
                  return True
              except Exception:
                  return False


          def xe_browser():
              """Host pid of the Electron browser process: the electron
              executable, our app directory on its command line, no --type=."""
              found = []
              for p in machine.execute("pgrep -u alice -f share/flatnix-vmtest-electron")[1].split():
                  cmd = machine.execute(f"tr '\\0' ' ' < /proc/{p}/cmdline")[1]
                  exe = machine.execute(f"readlink /proc/{p}/exe")[1].strip()
                  found.append((p, exe, cmd[:200]))
                  if "--type=" not in cmd and exe.endswith("/electron"):
                      return p
              machine.log(f"no Electron browser process among {found}")
              return None


          def xe_start(unit):
              alice(f"systemd-run --user --unit={unit} --property=Type=exec --setenv=DISPLAY=:0 {XE} --disable-gpu")


          with subtest("x11-only Electron app: profile"):
              xprof = {}
              for n in ("flatnix-vmtest-electron-x11", "flatnix-vmtest-electron-x11-forced"):
                  _run, path, _orig = wrapper_script(f"/run/current-system/sw/bin/{n}")
                  p = read_json(path)
                  xprof[n] = p
                  env = p["permissions"].get("environment", {})
                  machine.log(f"{n}: app id {p['appId']}, layers {p['match']['layers']}, environment {env}")
                  check(p["permissions"]["context"]["sockets"] == ["x11"], f"{n}: sockets {p['permissions']['context']['sockets']}")
                  # no Flathub entry: detected from the program (spawn.md 6.5)
                  check("nix-electron:program" in p["match"]["layers"], f"{n}: layers {p['match']['layers']}")
                  check(env.get("ELECTRON_DISABLE_SANDBOX") == "1", f"{n}: environment {env}")
              forced_env = xprof["flatnix-vmtest-electron-x11-forced"]["permissions"]["environment"]
              check(forced_env.get("XDG_SESSION_TYPE") == "wayland", f"forced: environment {forced_env}")
              XE_ID = xprof["flatnix-vmtest-electron-x11"]["appId"]
              # the sandbox environment itself, through the app's profile
              # (bash, the wrapper's interpreter, is in its closure)
              for n, want in (("flatnix-vmtest-electron-x11", "x11"), ("flatnix-vmtest-electron-x11-forced", "wayland")):
                  run, path, orig = wrapper_script(f"/run/current-system/sw/bin/{n}")
                  interp = sh(f"head -n1 {orig}")[2:].split()[0]
                  probe = shlex.quote('echo "SESSION=''${XDG_SESSION_TYPE-unset} DISPLAY=''${DISPLAY-unset} WL=''${WAYLAND_DISPLAY-unset}"')
                  out = alice(f"DISPLAY=:0 {run} --profile {path} -- {interp} -c {probe}").strip()
                  host = alice("echo host-session=''${XDG_SESSION_TYPE-unset}").strip()
                  machine.log(f"{n}: {out} ({host})")
                  # the host must say wayland, or x11 inside proves nothing
                  check(host == "host-session=wayland", f"{n}: host {host}")
                  check(out.startswith(f"SESSION={want} DISPLAY=:0 WL=unset"), f"{n}: {out} ({host})")
              # the units below start from the user manager's environment:
              # without wayland there, Chromium 156 would pick X11 on its own
              # and the window subtest would prove nothing
              umgr = alice("systemctl --user show-environment")
              check("XDG_SESSION_TYPE=wayland" in umgr.splitlines(), f"user manager environment:\n{umgr}")

              LOCK = f"{HOME}/.var/app/{XE_ID}/config/flatnix-vmtest-electron/SingletonLock"

          with subtest("x11-only Electron app with XDG_SESSION_TYPE=wayland inside dies (negative control)"):
              # the sandbox environment of every launch before the fix: X11
              # only, the host's session type
              t0 = time.monotonic()
              rc, out = machine.execute(as_alice(
                  f"ulimit -c 0; DISPLAY=:0 timeout {DEATH_TIMEOUT} /run/current-system/sw/bin/flatnix-vmtest-electron-x11-forced --disable-gpu 2>&1"
              ))
              machine.log(f"forced: exit {rc} after {time.monotonic() - t0:.0f} s\n{out[-4000:]}")
              check(rc not in (0, 124), f"forced: still running or clean exit ({rc})")
              check("Failed to connect to Wayland display" in out, f"forced: not the Wayland failure:\n{out[-4000:]}")
              check("FLATNIX-VMTEST: ozone=" not in out, "forced: reached app.whenReady()")

          with subtest("x11-only Electron app picks X11 and maps an Xwayland window"):
              xe_start(XE_UNIT)
              xwins, mine = xe_mapped(XE_UNIT, timeout=90)
              ozone, lock = xe_logged(XE_UNIT, "FLATNIX-VMTEST: ozone=x11"), xe_logged(XE_UNIT, "FLATNIX-VMTEST: lock")
              log = xe_log(XE_UNIT)
              machine.log(f"x11 electron: X11 windows {xwins}, sway views {mine}\n{log[-4000:]}")
              check(bool(xwins), f"no viewable X11 window titled {XE_TITLE} on Xwayland:\n{log[-4000:]}")
              # a view sway made of it is an Xwayland one, not a Wayland one
              check(all(v["shell"] == "xwayland" for v in mine), f"sway views {mine}")
              check(ozone, f"Ozone platform:\n{log[-4000:]}")
              check(lock, f"single-instance lock:\n{log[-4000:]}")
              bp = xe_browser()
              check(bp is not None, "no Electron browser process")
              # (its /proc/<pid>/environ is empty: Chromium reuses that memory
              # for its process title, so the profile probe above checks the
              # environment)
              check(f"name={XE_ID}" in sh(f"cat /proc/{bp}/root/.flatpak-info"), f"pid {bp} is not in the app's sandbox")
              check(status_field(bp, "Seccomp") == "2", "browser process has no seccomp filter")

          with subtest("x11-only Electron app: a second launch reaches the first instance"):
              # another sandbox (own pid namespace) of the same app: the
              # singleton socket is in the per-app /tmp, as in Flatpak
              rc, out = machine.execute(as_alice(f"DISPLAY=:0 timeout {DEATH_TIMEOUT} {XE} --disable-gpu 2>&1"))
              machine.log(f"second launch: exit {rc}\n{out[-3000:]}")
              check(rc == 0 and "FLATNIX-VMTEST: no-lock" in out, f"second launch: exit {rc}:\n{out[-3000:]}")
              machine.wait_until_succeeds(
                  f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={XE_UNIT}.service | grep -q 'FLATNIX-VMTEST: second-instance'",
                  timeout=30,
              )

          with subtest("x11-only Electron app: a stale SingletonLock does not block the next start"):
              again_unit = XE_UNIT + "-again"
              killed = "/tmp/vmtest-electron-killed"
              first = sh(f"readlink {LOCK}").strip()
              alice(f"systemctl --user kill --signal=SIGKILL {XE_UNIT}")
              machine.wait_until_succeeds(as_alice(unit_stopped(XE_UNIT)), timeout=30)
              machine.wait_until_succeeds(no_process("-u alice -f share/flatnix-vmtest-electron"), timeout=30)
              # sway lets go of the killed client's X11 window only after
              # the process is gone: a window the restart maps before that
              # races with the teardown in Xwayland and sway's window manager
              left = wait_gone(xe_views, timeout=30)
              check(left == [], f"the killed instance's window is still in sway's tree: {left}")
              left = wait_gone(xe_xwindows, timeout=30)
              check(left == [], f"the killed instance's window is still on Xwayland: {left}")
              stale = sh(f"readlink {LOCK}").strip()
              hostname = sh("hostname").strip()
              machine.log(f"SingletonLock: {first} while running, {stale} after SIGKILL")
              check(stale == first and stale.startswith(hostname + "-"), f"no stale lock: {stale!r} (running: {first!r})")
              # the bug report's case: the stale lock names pid 2, the pid
              # the next start has in its own namespace
              check(stale == f"{hostname}-2", f"stale lock does not name pid 2: {stale!r}")
              # any SingletonLock newer than this file is the restart's own
              sh(f"touch {killed}")
              alice(f"systemctl --user reset-failed {XE_UNIT} || true")
              xe_start(again_unit)
              # what the restart proves, from the app itself: it got the
              # lock (requestSingleInstanceLock() is true), replaced the
              # stale link with its own, and painted its window
              lock = xe_logged(again_unit, "FLATNIX-VMTEST: lock", timeout=90)
              shown = xe_logged(again_unit, "FLATNIX-VMTEST: shown", timeout=90)
              again = machine.execute(f"readlink {LOCK}")[1].strip()
              renewed = machine.execute(f"find {LOCK} -newer {killed} | grep -q .")[0] == 0
              # the restarted window, mapped on Xwayland (xe_mapped: sway's
              # view of it is logged, not asserted)
              xwins, mine = xe_mapped(again_unit, timeout=30)
              log = xe_log(again_unit)
              machine.log(
                  f"after restart: SingletonLock {again} (stale {stale}, renewed {renewed}); "
                  f"X11 windows {xwins}, sway views {mine}\n{log[-3000:]}"
              )
              check(lock, f"the restart after SIGKILL did not get the single-instance lock:\n{log[-4000:]}")
              check(shown, f"the restart after SIGKILL did not show its window:\n{log[-4000:]}")
              check(renewed and again.startswith(hostname + "-"), f"lock after restart: {again!r}, renewed {renewed}")
              check(bool(xwins), f"after restart, no viewable X11 window titled {XE_TITLE} on Xwayland:\n{log[-4000:]}")
              check(all(v["shell"] == "xwayland" for v in mine), f"after restart: sway views {mine}")
              alice(f"systemctl --user stop {again_unit}")
    '';
}
