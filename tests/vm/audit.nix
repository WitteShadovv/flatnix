# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-audit: audit mode, first version (FLATNIX_AUDIT=1,
# launcher/src/run/audit.rs, docs/troubleshooting.md "Audit mode").
#   * an app without grants talks to a host service, asks to own a name and
#     talks to a host-escape name (a stand-in for org.kde.KWin); the proxy
#     refuses all three. At exit the launcher prints the permission lines
#     for the first two and names the host-escape one without a line.
#   * the printed lines, as apps.<name>.permissions of a second app, let
#     the same run pass, and that run's audit has no lines left to suggest.
#   * without FLATNIX_AUDIT nothing is printed; with FLATNIX_LOG_DBUS=session
#     as well, the proxy's log still reaches stdout.
{
  flatnixModule,
  common,
  pkgs,
  preconditionsOnly ? false,
  ...
}:

let
  py = pkgs.python3.withPackages (ps: [ ps.dbus-python ]);
  mkClient =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/share/applications
      printf '#!${pkgs.runtimeShell}\nexec ${py}/bin/python3 -I ${./auditclient.py} "$@"\n' \
        > $out/bin/${pname}
      chmod +x $out/bin/${pname}
      printf '[Desktop Entry]\nType=Application\nName=${pname}\nExec=${pname}\n' \
        > $out/share/applications/${pname}.desktop
    '';
  # an app flatnix does not know: the strict profile, no bus names
  auditApp = mkClient "flatnix-vmtest-audit";
  # the same, with what the audit of the first one suggests
  grantApp = mkClient "flatnix-vmtest-auditgrant";
  grants = [
    "--talk-name=org.flatnix.AuditTarget"
    "--own-name=org.flatnix.AuditOwn"
  ];
in
{
  name = "flatnix-audit";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        apps.flatnix-vmtest-auditgrant.permissions = grants;
      };
      users.users.${common.user}.packages = [
        auditApp
        grantApp
      ];
      systemd.user.services = {
        vmtest-audit-target = {
          description = "org.flatnix.AuditTarget (flatnix VM tests)";
          serviceConfig = {
            Type = "dbus";
            BusName = "org.flatnix.AuditTarget";
            ExecStart = "${common.matchedApp}/bin/flatnix-vmtest-app-service org.flatnix.AuditTarget --forever";
          };
        };
        vmtest-audit-kwin = {
          description = "org.kde.KWin stand-in (flatnix VM tests)";
          serviceConfig = {
            Type = "dbus";
            BusName = "org.kde.KWin";
            ExecStart = "${common.matchedApp}/bin/flatnix-vmtest-app-service org.kde.KWin --forever";
          };
        };
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
      }
      // common.nodeCfg nodes
    )
    + ''
      GRANTS = set(json.loads(${builtins.toJSON (builtins.toJSON grants)}))
      UNKNOWN = "org.freedesktop.DBus.Error.ServiceUnknown"
      ACTIONS = "talk:org.flatnix.AuditTarget own:org.flatnix.AuditOwn talk:org.kde.KWin"


      def suggested(err: str) -> set[str]:
          """The quoted lines between `permissions = [` and `];`."""
          out: set[str] = set()
          inside = False
          for line in err.splitlines():
              if line.rstrip().endswith("permissions = ["):
                  inside = True
              elif inside and line.strip() == "];":
                  inside = False
              elif inside:
                  m = re.match(r'\s*"([^"]+)"', line)
                  if m is None:
                      raise AssertionError(f"not a permission line: {line!r}")
                  out.add(m.group(1))
          return out


      def result(out: str) -> dict:
          lines = [ln for ln in out.splitlines() if ln.startswith("{")]
          check(len(lines) == 1, f"no single JSON line in the output:\n{out[-3000:]}")
          return json.loads(lines[0])


      with subtest("session preconditions"):
          start_session()
          alice("systemctl --user start vmtest-audit-target.service vmtest-audit-kwin.service")

      if not CFG["preconditionsOnly"]:
          with subtest("audit mode prints the lines for what the proxy refused"):
              res = result(alice_run(f"FLATNIX_AUDIT=1 flatnix-vmtest-audit {ACTIONS}", "/tmp/audit.err"))
              err = sh("cat /tmp/audit.err")
              machine.log(f"audit: {res}\n{err}")
              want = {a: UNKNOWN for a in ACTIONS.split()}
              check(res == want, f"replies {res}, want {want}")
              check("flatnix audit of " in err, f"no audit report:\n{err}")
              got = suggested(err)
              check(got == GRANTS, f"suggested {got}, want {GRANTS}")
              # the host-escape name is named, never offered as a line
              check("org.kde.KWin" not in "".join(got), f"host-escape name suggested: {got}")
              check(re.search(r"^  org\.kde\.KWin \(--talk-name", err, re.M) is not None, f"KWin not named:\n{err}")
              check("only what this run did" in err, f"no caveat:\n{err}")
              # the proxy ends its log when the sandbox exits: the launcher
              # must not have waited out its drain timeout
              check("the D-Bus proxy was still running" not in err, f"log not drained in time:\n{err}")
              check("end of the flatnix audit of " in err, f"no end marker:\n{err}")
              # an own-name outside the app ID is marked for checking
              check(
                  re.search(r'^\s*"--own-name=org\.flatnix\.AuditOwn".*CHECK', err, re.M) is not None,
                  f"own-name not marked:\n{err}",
              )

          with subtest("the printed lines, applied, let the same run pass"):
              res = result(alice_run(f"FLATNIX_AUDIT=1 flatnix-vmtest-auditgrant {ACTIONS}", "/tmp/auditgrant.err"))
              err = sh("cat /tmp/auditgrant.err")
              machine.log(f"auditgrant: {res}\n{err}")
              want = {
                  "talk:org.flatnix.AuditTarget": "ok",
                  "own:org.flatnix.AuditOwn": "ok",
                  "talk:org.kde.KWin": UNKNOWN,
              }
              check(res == want, f"replies {res}, want {want}")
              check(suggested(err) == set(), f"lines left to suggest:\n{err}")
              check("permissions = [" not in err, f"a snippet was printed:\n{err}")
              check("the D-Bus proxy was still running" not in err, f"log not drained in time:\n{err}")
              check(re.search(r"^  org\.kde\.KWin \(--talk-name", err, re.M) is not None, f"KWin not named:\n{err}")

          with subtest("without FLATNIX_AUDIT nothing is printed"):
              res = result(alice_run(f"flatnix-vmtest-audit {ACTIONS}", "/tmp/noaudit.err"))
              err = sh("cat /tmp/noaudit.err")
              check(res == {a: UNKNOWN for a in ACTIONS.split()}, f"replies {res}")
              check("flatnix audit" not in err, f"audit output without FLATNIX_AUDIT:\n{err}")

          with subtest("FLATNIX_LOG_DBUS=session still logs to stdout"):
              out = alice_run(
                  f"FLATNIX_AUDIT=1 FLATNIX_LOG_DBUS=session flatnix-vmtest-audit {ACTIONS}",
                  "/tmp/auditlog.err",
              )
              err = sh("cat /tmp/auditlog.err")
              check(
                  "Filtering message due to arg0 org.flatnix.AuditOwn" in out,
                  f"no proxy log on stdout:\n{out[-3000:]}",
              )
              check(suggested(err) == GRANTS, f"suggested {suggested(err)}:\n{err}")
    '';
}
