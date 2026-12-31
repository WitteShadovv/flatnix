# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-dbus-precedence-<impl>: verification item 1 of architecture.md 8.
# With wrapServicePackages = false the session bus sees the same service
# name twice: the wrapped copy through XDG_DATA_DIRS
# (<standard_session_servicedirs/>, /run/current-system/sw/share) and the raw
# copy through the <servicedir> that services.dbus.packages adds after it.
# This test records which one the bus implementation activates and asserts
# that it is the sandboxed one. A failure here means that
# wrapServicePackages = false is unsafe with that implementation (the default,
# true, wraps both copies and is covered by vm-sandbox*).
#
# The system also runs with `onlyListedApps` (docs/configuration.md, "Sandbox
# only some apps"): the test app is listed and sandboxed, swayimg is not
# listed and is the plain package.
{
  pkgs,
  flatnixModule,
  common,
  dbusImplementation ? "broker",
  preconditionsOnly ? false,
  ...
}:

{
  name = "flatnix-dbus-precedence-${dbusImplementation}";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      services.dbus.implementation = dbusImplementation;
      security.flatnix = {
        enable = true;
        onlyListedApps = true;
        wrapServicePackages = false;
        apps.flatnix-vmtest-app.appId = common.matchedAppId;
      };
      environment.systemPackages = [
        common.matchedApp
        pkgs.swayimg
      ];
      services.dbus.packages = [ common.matchedApp ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly dbusImplementation;
        swayimg = "${pkgs.swayimg}";
      }
      // common.nodeCfg nodes
    )
    + ''
      APP = CFG["matchedAppId"]
      with subtest("session preconditions"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("onlyListedApps leaves an app that is not listed alone"):
              real = sh("readlink -f /run/current-system/sw/bin/swayimg").strip()
              check(real.startswith(CFG["swayimg"] + "/"), f"sw/bin/swayimg -> {real}")
              report = sh("flatnix report")
              check("Only listed apps are sandboxed (onlyListedApps): " in report, f"flatnix report:\n{report}")
              check(APP in report and "swayimg" not in report, f"flatnix report:\n{report}")

          with subtest(f"which copy does {CFG['dbusImplementation']} activate"):
              dirs = sh(
                  "grep -ho '<servicedir>[^<]*</servicedir>' /etc/dbus-1/session.conf /etc/dbus-1/session.d/*.conf "
                  "/run/current-system/sw/share/dbus-1/session.conf 2>/dev/null || true"
              )
              machine.log(f"session.conf servicedirs:\n{dirs}")
              marker = f"{HOME}/.var/app/{APP}/data/activated.json"
              raw_marker = f"{HOME}/.local/share/activated.json"
              sh(f"rm -f {marker} {raw_marker}")
              alice(
                  f"{CFG['gdbus']} call --session --timeout 60 --dest {APP} --object-path / "
                  "--method org.freedesktop.DBus.Peer.Ping"
              )
              machine.wait_until_succeeds(f"test -s {marker} || test -s {raw_marker}", timeout=60)
              sandboxed = machine.execute(f"test -s {marker}")[0] == 0
              machine.log(f"{CFG['dbusImplementation']}: activated the {'WRAPPED' if sandboxed else 'RAW'} copy")
              check(sandboxed, f"{CFG['dbusImplementation']} activated the raw (unsandboxed) service copy")
              _, prof_path, _ = wrapper_script("/run/current-system/sw/bin/flatnix-vmtest-app-check")
              check_activated_confinement(read_json(marker), APP, read_json(prof_path))
    '';
}
