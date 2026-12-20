# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-dconf: security.flatnix.dconf.enable (security-tradeoffs.md 4.13).
# The test app takes the app ID
# org.gnome.Calculator, whose Flathub entry has [X-DConf]
# migrate-path=/org/gnome/calculator/, and ships two GSettings schemas: one
# at that path and one at the app ID's own path /org/gnome/Calculator/
# (dconf paths are case-sensitive). The host has a system dconf database
# with defaults at both paths and a lock at the app's own path, and alice
# a value of her own under the migrate-path:
#   * with the option off (a copy of the profile without options.dconf),
#     the sandbox has no /etc/glib-2.0/settings, sees the schema's
#     defaults, and no keyfile is written;
#   * with it on, GLib's keyfile backend in the sandbox sees the system
#     default and the lock of the app's own path (the key is not writable
#     and keeps its value) but, as in Flatpak, not the system default under
#     the migrate-path, and, on the first start, alice's value, copied into
#     ~/.var/app/<appId>/config/glib-2.0/settings/keyfile; what the app
#     writes goes to that file, not to dconf;
#   * a later start does not copy again: a value alice sets on the host
#     after the first start does not reach the app.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;
  appId = "org.gnome.Calculator";
  py = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);
  typelibs = lib.concatStringsSep ":" [
    "${lib.getLib pkgs.glib}/lib/girepository-1.0"
    "${lib.getLib pkgs.gobject-introspection}/lib/girepository-1.0"
  ];
  schema = pkgs.writeText "org.flatnix.VmTestDconf.gschema.xml" ''
    <?xml version="1.0" encoding="UTF-8"?>
    <schemalist>
      <schema id="org.flatnix.VmTestDconf" path="/org/gnome/calculator/">
        <key name="migrated" type="s"><default>'schema'</default></key>
        <key name="migdefault" type="s"><default>'schema'</default></key>
      </schema>
      <schema id="org.flatnix.VmTestDconf.Own" path="/org/gnome/Calculator/">
        <key name="sysdefault" type="s"><default>'schema'</default></key>
        <key name="locked" type="i"><default>1</default></key>
      </schema>
    </schemalist>
  '';
  app = common.mkTestApp {
    pname = "flatnix-vmtest-dconf";
    desktopId = "org.flatnix.VmTestDconf";
    extraInstall = ''
      mkdir -p $out/share/glib-2.0/schemas
      cp ${schema} $out/share/glib-2.0/schemas/org.flatnix.VmTestDconf.gschema.xml
      ${pkgs.glib.dev}/bin/glib-compile-schemas $out/share/glib-2.0/schemas
      cat > $out/bin/flatnix-vmtest-dconf-settings <<EOF
      #!${pkgs.bash}/bin/bash
      export GI_TYPELIB_PATH=${typelibs}
      export GSETTINGS_SCHEMA_DIR=$out/share/glib-2.0/schemas
      exec ${py}/bin/python3 -I ${./dconfsettings.py} "\$@"
      EOF
      chmod 0755 $out/bin/flatnix-vmtest-dconf-settings
    '';
  };
in
{
  name = "flatnix-dconf";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        dconf.enable = true;
        apps.flatnix-vmtest-dconf.appId = appId;
      };
      environment.systemPackages = [
        app
        pkgs.dconf
      ];
      programs.dconf = {
        enable = true;
        profiles.user.databases = [
          {
            settings = {
              # the migrate-path: Flatpak gives no defaults here
              "org/gnome/calculator".migdefault = "system";
              # the app ID's own path: defaults and locks
              "org/gnome/Calculator" = {
                sysdefault = "system";
                locked = lib.gvariant.mkInt32 7;
              };
            };
            locks = [ "/org/gnome/Calculator/locked" ];
          }
        ];
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly appId;
        dconf = "${pkgs.dconf}/bin/dconf";
      }
      // common.nodeCfg nodes
    )
    + ''
      BIN = "/run/current-system/sw/bin/flatnix-vmtest-dconf-settings"
      KEY = "/org/gnome/calculator/migrated"


      def settings(cmd: str, label: str) -> dict[str, Any]:
          out = alice_run(cmd, f"/tmp/dconf-{label}.err")
          res = json.loads(out.strip().splitlines()[-1])
          machine.log(f"{label}: {res}")  # noqa: F821
          return res


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          run, prof_path, orig = wrapper_script(BIN)
          prof = read_json(prof_path)
          APP = prof["appId"]
          KEYFILE = f"{HOME}/.var/app/{APP}/config/glib-2.0/settings/keyfile"

          with subtest("the profile: the app's [X-DConf] and options.dconf"):
              check(APP == CFG["appId"], f"app ID {APP}")
              check(prof["permissions"]["dconf"].get("migrate-path") == "/org/gnome/calculator/", f"dconf {prof['permissions']['dconf']}")
              check(prof["options"].get("dconf") is True, f"options {prof['options']}")

          with subtest("host dconf: the system default, the lock, alice's value"):
              alice(f"{CFG['dconf']} write {KEY} \"'from-host'\"")
              check(alice(f"{CFG['dconf']} read {KEY}").strip() == "'from-host'", "dconf write failed")
              check(alice(f"{CFG['dconf']} read /org/gnome/Calculator/sysdefault").strip() == "'system'", "no system default")
              check(alice(f"{CFG['dconf']} read /org/gnome/calculator/migdefault").strip() == "'system'", "no system default")
              locks = alice(f"{CFG['dconf']} list-locks /org/gnome/Calculator/")
              check("/org/gnome/Calculator/locked" in locks, f"locks: {locks}")

          with subtest("option off: no settings files, the schema's defaults, no keyfile"):
              off = "/tmp/dconf-off.profile.json"
              sh(
                  f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                  f"p[\"options\"].pop(\"dconf\"); json.dump(p,open(sys.argv[2],\"w\"))' "
                  f"{prof_path} {off} && chmod 0644 {off}"
              )
              res = settings(f"{run} --profile {off} -- {orig}", "off")
              check(res["flatpak_info"] and res["backend"] == "GKeyfileSettingsBackend", f"backend: {res}")
              check(res["etc"] is None, f"/etc/glib-2.0/settings with the option off: {res['etc']}")
              check(
                  res["migrated"] == "schema" and res["migdefault"] == "schema" and res["sysdefault"] == "schema" and res["locked"] == 1,
                  f"values: {res}",
              )
              check(res["locked_writable"], "a lock with the option off")
              machine.fail(f"test -e {KEYFILE}")  # noqa: F821

          with subtest("option on, first start: defaults, lock and alice's value"):
              res = settings(f"{BIN} write changed-in-app", "first")
              check(res["backend"] == "GKeyfileSettingsBackend", f"backend: {res}")
              check(res["etc"] == ["defaults", "locks"], f"/etc/glib-2.0/settings: {res['etc']}")
              check(res["sysdefault"] == "system", f"system default not seen: {res}")
              check(res["locked"] == 7 and not res["locked_writable"], f"lock not applied: {res}")
              check(res["migrated"] == "from-host", f"alice's value not migrated: {res}")
              # as in Flatpak: defaults and locks only for the app ID's own
              # path and the entry's `paths`, not for the migrate-path
              check(res["migdefault"] == "schema", f"a default under the migrate-path: {res}")
              check(res["set_migrated"] and not res["set_locked"] and res["locked_after"] == 7, f"writes: {res}")
              kf = sh(f"cat {KEYFILE}")
              check("[org/gnome/calculator]" in kf and "migrated='changed-in-app'" in kf, f"keyfile:\n{kf}")
              check("locked=99" not in kf, f"the locked key was written:\n{kf}")
              # the app's write stays in the sandbox
              check(alice(f"{CFG['dconf']} read {KEY}").strip() == "'from-host'", "the app's write reached dconf")

          with subtest("a later start does not copy again"):
              alice(f"{CFG['dconf']} write {KEY} \"'host-later'\"")
              res = settings(BIN, "second")
              check(res["migrated"] == "changed-in-app", f"settings copied again: {res}")
              check(res["sysdefault"] == "system" and res["locked"] == 7, f"defaults or lock lost: {res}")
    '';
}
