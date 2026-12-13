# SPDX-License-Identifier: LGPL-2.1-or-later
#
# vm-electron: Electron apps from nixpkgs (element-desktop, signal-desktop)
# run wrapped in the headless sway session (architecture.md 8.3).
#
# flatnix has no user namespaces inside the sandbox (--disable-userns plus
# the seccomp clone rule) and no setuid helper (NoNewPrivs), so Chromium's
# own sandbox cannot start; Flathub's zypak needs the
# org.freedesktop.portal.Flatpak Spawn sub-sandboxes, which flatnix does not
# implement. The builder therefore adds ELECTRON_DISABLE_SANDBOX=1 to
# Electron apps (layer `nix-electron:*`). This test checks that:
#   * both profiles carry the layer and the variable;
#   * each app, started as a user service, is alive after 20 s, runs in the
#     flatnix sandbox (/.flatpak-info, seccomp, NoNewPrivs, no capabilities),
#     and owns a window in sway's tree that came through the app's Wayland
#     security context (sandbox_engine org.flatpak, sandbox_app_id = app ID);
#   * a grim screenshot of each window is copied to the test output.
#
# With innerSandbox = true (vm-electron-inner-sandbox, the negative control)
# the user layer unsets the variable again: the apps must then die at start
# with Chromium's sandbox error, which shows the rule is what makes them work.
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
    };
    signal-desktop = {
      appId = "org.signal.Signal";
      bin = "signal-desktop";
      layer = "nix-electron:base";
    };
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
        apps = lib.mkIf innerSandbox (
          lib.mapAttrs (_: _: { environment.ELECTRON_DISABLE_SANDBOX = null; }) apps
        );
      };
      environment.systemPackages = [
        pkgs.element-desktop
        pkgs.signal-desktop
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      APPS = json.loads(r"""${builtins.toJSON apps}""")
      INNER_SANDBOX = ${if innerSandbox then "True" else "False"}
      SWAYMSG = "${pkgs.sway}/bin/swaymsg"
      GRIM = "${pkgs.grim}/bin/grim"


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
                  machine.log(f"{name}: layers {layers}, environment {env}")
                  check(a["layer"] in layers, f"{a['layer']} not in {layers}")
                  if INNER_SANDBOX:
                      check(env.get("ELECTRON_DISABLE_SANDBOX", "absent") is None, f"environment {env}")
                  else:
                      check(env.get("ELECTRON_DISABLE_SANDBOX") == "1", f"environment {env}")

              with subtest(f"{name}: start"):
                  # The VM has no GPU: Chromium's GPU process fails on EGL and Signal
                  # then sometimes never maps its window; --disable-gpu goes
                  # straight to software compositing (arguments pass through
                  # the wrapper and flatnix-run unchanged).
                  alice(f"systemd-run --user --unit={unit} --property=Type=exec {bin_path} --disable-gpu")
                  # 20 s as the task demands; Electron with software GL is slow
                  machine.sleep(20)
                  active = machine.execute(as_alice(f"systemctl --user is-active {unit}"))[1].strip()
                  # by journal field: a failed transient unit is gone for `-u`
                  jlog = machine.execute(f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={unit}.service | tail -n 60")[1]
                  machine.log(f"{name}: unit {active}\n{jlog}")

              if INNER_SANDBOX:
                  with subtest(f"{name}: dies without the rule"):
                      check(active != "active", f"{name} survived with Chromium's sandbox enabled")
                      check(
                          "suid sandbox helper" in jlog.lower() or "no usable sandbox" in jlog.lower(),
                          f"{name} did not fail on the sandbox:\n{jlog}",
                      )
                  continue

              with subtest(f"{name}: alive with a sandboxed window"):
                  check(active == "active", f"{name} is not running after 20 s ({active}):\n{jlog}")
                  tree: dict = {}
                  mine: list = []
                  for _ in range(90):
                      tree = json.loads(alice(f"{SWAYMSG} -t get_tree"))
                      mine = [v for v in views(tree, []) if v.get("sandbox_app_id") == app_id]
                      if mine:
                          break
                      machine.sleep(1)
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
                  check(v.get("shell") == "xdg_shell", f"shell {v.get('shell')}")
                  pid = v["pid"]
                  info = sh(f"cat /proc/{pid}/root/.flatpak-info")
                  check(f"name={app_id}" in info, f"pid {pid} /.flatpak-info:\n{info}")
                  check(status_field(pid, "Seccomp") == "2", "window owner has no seccomp filter")
                  check(status_field(pid, "NoNewPrivs") == "1", "window owner without NoNewPrivs")
                  check(status_field(pid, "CapEff") == "0000000000000000", "window owner has capabilities")
                  sh(f"test ! -e /proc/{pid}/root{HOME}/.ssh/id_vmtest")
                  # renderers run without Chromium's own sandbox (documented)
                  procs = sh(f"ps -o args= --ppid {pid} --pid {pid} | cut -c1-300")
                  machine.log(f"{name}: processes\n{procs}")

              with subtest(f"{name}: screenshot"):
                  alice(f"{SWAYMSG} '[pid={pid}]' focus; {SWAYMSG} '[pid={pid}]' fullscreen enable")
                  machine.sleep(3)
                  png = f"/tmp/{name}.png"
                  alice(f"{GRIM} {png} && {GRIM} -t ppm /tmp/{name}.ppm")
                  machine.copy_from_machine(png)
                  st = json.loads(sh(f"{CFG['python']} -I ${ppmStat} /tmp/{name}.ppm"))
                  machine.log(f"{name}: screenshot {st}")
                  # an empty sway output is a single colour
                  check(st["colours"] > 16 and st["lit"] > 0.05, f"screenshot looks empty: {st}")

              with subtest(f"{name}: stop"):
                  alice(f"systemctl --user stop {unit}")
    '';
}
