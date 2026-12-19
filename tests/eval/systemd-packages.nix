# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-systemd-packages: the `systemd.packages` hook (modules/nixos.nix),
# through which a graphical app's user units reach /etc/systemd/user:
# every element is wrapped except the aggregate system-path and the
# built-in excludes; with
# `wrapSystemdPackages = false` the list is the unhooked one;
# `services.dbus.packages` keeps the unwrapped system-path (its members are
# wrapped by the systemPackages hook), recognised by store path: another
# package named `system-path` is wrapped; man-db's skip list gets the wrapped
# forms. vm-basic runs a unit installed this way. Imported by
# tests/flake-checks.nix.
{
  pkgs,
  mkSystem,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  unitApp = pkgs.runCommand "flatnix-eval-unitapp-1.0" { } ''
    mkdir -p $out/bin $out/share/applications $out/share/systemd/user $out/lib/systemd/user
    printf '#!/bin/sh\necho unit\n' > $out/bin/flatnix-eval-unitapp
    chmod +x $out/bin/flatnix-eval-unitapp
    printf '[Desktop Entry]\nType=Application\nName=unitapp\nExec=flatnix-eval-unitapp\n' \
      > $out/share/applications/flatnix-eval-unitapp.desktop
    printf '[Service]\nExecStart=%s/bin/flatnix-eval-unitapp\n' $out \
      | tee $out/share/systemd/user/flatnix-eval-unitapp.service \
      > $out/lib/systemd/user/flatnix-eval-unitapp.service
  '';
  # named like the system profile, but not config.system.path
  fakeSystemPath = pkgs.runCommand "system-path" { } ''
    mkdir -p $out/share/dbus-1/services
  '';
  sysWith =
    settings:
    mkSystem {
      security.flatnix = {
        enable = true;
      }
      // settings;
      systemd.packages = [ unitApp ];
      services.dbus.packages = [ fakeSystemPath ];
      documentation.man.man-db.skipPackages = [ unitApp ];
    };
  hooked = sysWith { };
  unhooked = sysWith { wrapSystemdPackages = false; };
  # the same configuration without the hook at all
  disabled = mkSystem {
    security.flatnix.enable = false;
    systemd.packages = [ unitApp ];
  };

  isSystemPath = p: (p.name or "") == "system-path";
  drvs = map (p: p.drvPath);
  sp = hooked.config.systemd.packages;
  # the built-in excludes (system components such as the portals) stay as
  # they are
  builtinExcludes = builtins.attrNames (lib.importJSON ../../lib/data/excludes.json).excludes;
  notWrapped = lib.filter (
    p:
    !isSystemPath p && !(p.flatnixWrapped or false) && !(builtins.elem (lib.getName p) builtinExcludes)
  ) sp;
  appIn = lib.findFirst (p: lib.getName p == "flatnix-eval-unitapp") null;
  wrappedApp = appIn sp;
  dbusSystemPath = lib.filter (
    p: isSystemPath p && !(p.flatnixWrapped or false)
  ) hooked.config.services.dbus.packages;
  dbusForged = lib.filter (
    p: isSystemPath p && (p.flatnixWrapped or false)
  ) hooked.config.services.dbus.packages;
  skip = hooked.config.documentation.man.man-db.skipPackages;
  expectedWrapper = (hooked.config.security.flatnix.wrapPackage unitApp).drvPath;
in
{
  eval-systemd-packages =
    assert lib.assertMsg (notWrapped == [ ])
      "eval-systemd-packages: unwrapped in systemd.packages: ${toString (map (p: p.name) notWrapped)}";
    assert lib.assertMsg (
      wrappedApp != null && wrappedApp.drvPath == expectedWrapper
    ) "eval-systemd-packages: the app in systemd.packages is not its wrapper";
    assert lib.assertMsg (
      drvs unhooked.config.systemd.packages == drvs disabled.config.systemd.packages
    ) "eval-systemd-packages: wrapSystemdPackages = false changes systemd.packages";
    assert lib.assertMsg (
      (appIn unhooked.config.systemd.packages).drvPath == unitApp.drvPath
    ) "eval-systemd-packages: wrapSystemdPackages = false wraps the app";
    assert lib.assertMsg (
      builtins.length dbusSystemPath == 1
      && !((builtins.head dbusSystemPath).flatnixWrapped or false)
      && (builtins.head dbusSystemPath).drvPath == hooked.config.system.path.drvPath
    ) "eval-systemd-packages: services.dbus.packages does not hold the unwrapped system-path";
    assert lib.assertMsg (
      map (p: p.unwrapped.drvPath) dbusForged == [ fakeSystemPath.drvPath ]
    ) "eval-systemd-packages: a package named system-path in services.dbus.packages is not wrapped";
    assert lib.assertMsg (
      builtins.elem unitApp.drvPath (drvs skip) && builtins.elem expectedWrapper (drvs skip)
    ) "eval-systemd-packages: man-db.skipPackages lacks the original or the wrapped form";
    evalCheck "eval-systemd-packages" expectedWrapper;
}
