# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-compat-lib-disabled, vm-compat-lib-none: the library without the
# module (docs/configuration.md, "Using the library without the
# modules"). One wrapper made with flatnix.lib.wrapPackage (the matched
# test app, app ID forced to org.gnome.Calculator) in
# environment.systemPackages, with the module
# imported but `security.flatnix.enable = false` ("disabled"), or without
# the module ("none"):
#
#   * the system has no /etc/flatnix/host.json; the app runs sandboxed all
#     the same: /.flatpak-info, seccomp (Flatpak's errnos), closure-only
#     /nix/store, no home, filtered D-Bus (the checks of vm-sandbox);
#   * the document portal works: a Documents.Add from inside is granted to
#     exactly the app's ID;
#   * the fallback for the missing index: the launcher computed the host
#     closures with nix-store into $XDG_RUNTIME_DIR/.flatnix/cache/v<n>/closures;
#   * what the missing module leaves out: Spawn for flatnix apps (no
#     org.freedesktop.portal.Flatpak service), the `flatpak` shim; and with
#     the module imported, the evaluation warning says so
#     (eval-library-without-module checks its text).
{
  pkgs,
  flatnixModule,
  common,
  withModule,
  preconditionsOnly ? false,
  ...
}:

let
  flatnixLib = import ../../lib { inherit pkgs; };
  wrapped = flatnixLib.wrapPackage {
    package = common.matchedApp;
    appId = common.matchedAppId;
    envPassthrough = common.probeEnv;
  };
in
{
  name = "flatnix-compat-lib-${if withModule then "disabled" else "none"}";

  nodes.machine =
    { lib, ... }:
    {
      imports = [ common.sessionModule ] ++ lib.optional withModule flatnixModule;
      environment.systemPackages = [ wrapped ];
    }
    // lib.optionalAttrs withModule { security.flatnix.enable = false; };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        warnings = nodes.machine.warnings;
      }
      // common.nodeCfg nodes
    )
    + ''
      APP = CFG["matchedAppId"]
      BIN = "/run/current-system/sw/bin/flatnix-vmtest-app-check"
      PROBE_BIN = "/run/current-system/sw/bin/flatnix-vmtest-app-probe"

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("no module set-up"):
              machine.fail("test -e /etc/flatnix/host.json")
              machine.fail("test -e /etc/flatnix/apps.json")
              check(machine.execute("command -v flatpak")[0] != 0, "a flatpak command is installed")
              machine.log(f"evaluation warnings: {CFG['warnings']}")
              if ${if withModule then "True" else "False"}:
                  check(
                      any("flatnix wrappers made" in w and "security.flatnix.enable = true" in w for w in CFG["warnings"]),
                      f"the disabled module does not warn: {CFG['warnings']}",
                  )
              else:
                  check(CFG["warnings"] == [], f"warnings without the module: {CFG['warnings']}")

          with subtest("the library wrapper runs sandboxed"):
              run, prof_path, orig = wrapper_script(BIN)
              prof = read_json(prof_path)
              check(prof["appId"] == APP and prof["match"]["method"] == "override", f"profile {prof['appId']} {prof['match']}")
              alice(f"rm -rf {RUNTIME}/.flatnix/cache")
              secret_unique = host_unique_name("org.flatnix.HostSecret")
              res = run_checker(BIN, f"--doc-add --unique {secret_unique}")
              probe = run_probe(PROBE_BIN)
              check_common_sandbox(res, probe, APP, prof)
              check_no_home(res, probe)

          with subtest("the document portal works"):
              check_document_owner(res, APP)

          with subtest("fallbacks: host closures from nix-store"):
              # $XDG_RUNTIME_DIR/.flatnix/cache/v<format>/closures/<store name>
              cached = alice(f"find {RUNTIME}/.flatnix/cache -path '*/closures/*' -type f 2>/dev/null || true").split()
              machine.log(f"host closures computed with nix-store: {cached}")
              check(cached != [], "no host closure was computed with nix-store without /etc/flatnix/host.json")

          with subtest("missing: Spawn for flatnix apps"):
              st, out = machine.execute(as_alice(
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Flatpak "
                  "--object-path /org/freedesktop/portal/Flatpak --method org.freedesktop.DBus.Peer.Ping"
              ))
              machine.log(f"org.freedesktop.portal.Flatpak from the host: {st} {out}")
              check(st != 0, "org.freedesktop.portal.Flatpak answers without the module")
    '';
}
