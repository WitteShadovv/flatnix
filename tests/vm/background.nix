# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-background: the `flatpak` shim (docs/architecture.md 6.15) with the
# portals that write `flatpak run` command lines. Default (no system
# Flatpak): the shim is on by default and the only `flatpak`.
# `withFlatpak = true` (vm-background-flatpak): services.flatpak.enable
# plus the opt-in flatpakShim.enable, the shim in front of the real one.
# A non-interactive portal backend (bgbackend.py) answers the Background
# and DynamicLauncher portals; the background permission is set in the
# permission store, so no dialog is ever asked for.
#
#   * wiring: `flatpak` resolves to the shim in the login shell, in the
#     systemd user manager's PATH (what systemd-xdg-autostart-generator
#     resolves Exec with) and in xdg-desktop-portal's PATH (DynamicLauncher
#     Launch); /etc/flatnix/apps.json indexes the system app for everyone
#     and the user's own app for that user only;
#   * inspection: `flatnix info --show-permissions` and the shim's
#     `flatpak info --show-permissions` print the same permissions,
#     `flatnix list` has both apps and `flatnix report` prints the
#     configuration's report (/etc/flatnix/report.txt);
#   * doctor: `flatnix doctor` in the session passes user namespaces, the
#     security modules, the portal and its backend, sway's security
#     context, no X server on TCP, Spawn, no unsandboxed copies and no
#     override files in the old place, fails nothing and exits 0;
#   * Background: a sandboxed app calls RequestBackground with autostart;
#     the portal writes ~/.config/autostart/<appId>.desktop with
#     `Exec=flatpak run --command=<cmd> <appId> <args>`; the generator's
#     unit runs it through the shim and the app starts in its flatnix
#     sandbox (/.flatpak-info app id); the same Exec through the login
#     shell does too;
#   * background monitor: a running instance is listed by `flatpak ps` and
#     in org.freedesktop.background.Monitor's BackgroundApps (with its
#     SetStatus message); `flatpak kill <appId>` ends it; with the
#     background permission "no" the portal's monitor kills it;
#   * DynamicLauncher (architecture.md 6.7): an app without
#     apps.<name>.dynamicLauncher gets AccessDenied from the proxy for its
#     methods (also without an interface) while its other portal calls
#     (version properties, Introspect, Ping, Settings, Background, OpenURI,
#     the document portal) work; for the app that opts in (CHECK in the
#     report), PrepareInstall + Install write a launcher with a
#     `flatpak run` Exec; Launch (from the portal's PATH) and `gio launch`
#     (from the session's) start the app sandboxed;
#   * binding: a portal-written line of an app runs only that app (not
#     another flatnix app, not a shell in it) and never with
#     `--file-forwarding`, also with Terminal=true in the launcher (the
#     terminal runs the line in its child), and does not reach the real
#     flatpak with another app's id: the launching entry's X-Flatpak must
#     be the requested app, and --file-forwarding is refused; the entry is
#     read as GLib reads it (also with Unicode spaces in its keys);
#   * launchers without a signal (Quickshell's Exec parser, GLib's launch
#     from a key file as rofi does, an autostart runner that splits Exec):
#     an app's own portal-written lines start it, other lines start
#     nothing;
#   * planted autostart entries (an unknown or path-like app id,
#     --command outside the closure or with `..`, a sandbox option, the
#     portals' `run --command=…` form) run nothing on the host; one with
#     `--user --command=<in closure>` runs inside the app's sandbox;
#   * real Flatpak (withFlatpak): every other call reaches it unchanged
#     (--version, remotes, list, an unknown app id gets its error), and a
#     real flatpak in the user's own profile does not come before the
#     shim; without it they exit 127 and ps/kill are the shim's own.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  withFlatpak ? false,
  ...
}:

let
  inherit (pkgs) lib;
  py = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);
  typelibs = lib.concatStringsSep ":" [
    "${lib.getLib pkgs.glib}/lib/girepository-1.0"
    "${lib.getLib pkgs.gobject-introspection}/lib/girepository-1.0"
  ];
  pyBin = name: script: ''
    cat > ${name} <<EOF
    #!${pkgs.bash}/bin/bash
    export GI_TYPELIB_PATH=${typelibs}
    exec ${py}/bin/python3 -I ${script} "\$@"
    EOF
    chmod 0755 ${name}
  '';

  # The test app: its desktop entry starts it without arguments.
  mkBgApp =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/share/applications
      ${pyBin "$out/bin/${pname}" ./bgapp.py}
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Terminal=false
      Categories=Utility;
      EOF
    '';
  bgApp = mkBgApp "flatnix-vmtest-bg";

  # A terminal for entries with Terminal=true (GLib puts `xterm -e` in
  # front when it finds no other): like every terminal, it runs the command
  # in a child process and passes its environment on.
  terminal = pkgs.writeShellScriptBin "xterm" ''
    echo "$$ $*" >> /tmp/vmtest-terminal.log
    [ "$1" = -e ] && shift
    "$@"
    exit $?
  '';
  userApp = mkBgApp "flatnix-vmtest-bguser";

  # Launchers that give the shim no signal (nosignal.py).
  nosignal = pkgs.runCommand "flatnix-vmtest-nosignal" { passthru.flatnixSkip = true; } ''
    mkdir -p $out/bin
    ${pyBin "$out/bin/flatnix-vmtest-nosignal" ./nosignal.py}
  '';

  backend =
    pkgs.runCommand "flatnix-vmtest-portal-backend"
      {
        passthru.flatnixSkip = true;
      }
      ''
        mkdir -p $out/libexec $out/share/xdg-desktop-portal/portals $out/share/dbus-1/services
        ${pyBin "$out/libexec/flatnix-vmtest-portal" ./bgbackend.py}
        cat > $out/share/xdg-desktop-portal/portals/flatnixtest.portal <<EOF
        [portal]
        DBusName=org.freedesktop.impl.portal.desktop.flatnixtest
        Interfaces=org.freedesktop.impl.portal.Background;org.freedesktop.impl.portal.DynamicLauncher;
        EOF
        cat > $out/share/dbus-1/services/org.freedesktop.impl.portal.desktop.flatnixtest.service <<EOF
        [D-BUS Service]
        Name=org.freedesktop.impl.portal.desktop.flatnixtest
        Exec=$out/libexec/flatnix-vmtest-portal
        EOF
      '';
in
{
  name = if withFlatpak then "flatnix-background-flatpak" else "flatnix-background";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      services.flatpak.enable = withFlatpak;
      security.flatnix = {
        enable = true;
        apps.flatnix-vmtest-bg = {
          appId = "org.flatnix.VmBackground";
          # the DynamicLauncher checks below; the user's app does not opt in
          dynamicLauncher = true;
        };
        apps.flatnix-vmtest-bguser.appId = "org.flatnix.VmBackgroundUser";
      }
      // lib.optionalAttrs withFlatpak {
        flatpakShim.enable = true;
        # Spawn would give way to the system Flatpak with a warning
        spawn.enable = false;
      };
      environment.systemPackages = [
        bgApp
        pkgs.glib.bin # gio launch
        terminal
        nosignal
      ];
      # with Flatpak, also a real flatpak in the user's own profile, which
      # comes before the system profile in PATH: the shim must still win
      users.users.${common.user}.packages = [
        userApp
      ]
      ++ lib.optional withFlatpak pkgs.flatpak;
      xdg.portal = {
        extraPortals = [ backend ];
        config.common = {
          "org.freedesktop.impl.portal.Background" = [ "flatnixtest" ];
          "org.freedesktop.impl.portal.DynamicLauncher" = [ "flatnixtest" ];
        };
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly withFlatpak;
        realFlatpak = "${nodes.machine.services.flatpak.package}/bin/flatpak";
        report = "${nodes.machine.system.build.flatnixReport}";
      }
      // common.nodeCfg nodes
    )
    + ''
      import shlex as _shlex

      APP = "org.flatnix.VmBackground"
      UAPP = "org.flatnix.VmBackgroundUser"
      DATA = f"{HOME}/.var/app/{APP}/data"
      BG = "flatnix-vmtest-bg"
      GDBUS = CFG["gdbus"]
      PS = "flatpak ps --columns=instance,application"


      def marker_path(tag: str, app: str = APP) -> str:
          return f"{HOME}/.var/app/{app}/data/bg-marker-{tag}.json"


      def clear_marker(tag: str, app: str = APP) -> None:
          sh(f"rm -f {marker_path(tag, app)}")


      def wait_marker(tag: str, app: str = APP, timeout: int = 60) -> dict:
          """The app ran in its flatnix sandbox: the marker is in its
          per-app data directory and carries its /.flatpak-info."""
          p = marker_path(tag, app)
          try:
              machine.wait_until_succeeds(f"test -s {p}", timeout=timeout)
          except Exception as e:
              log = machine.execute(f"journalctl _UID={UID} --no-pager -o cat | tail -n 60")[1]
              raise AssertionError(f"no marker {tag} of {app}: {e}\n{log}") from e
          m = read_json(p)
          info = m["flatpak_info"]
          check(isinstance(info, str), f"{tag}: not sandboxed (no /.flatpak-info): {m}")
          kf = parse_keyfile(info)
          check(kf["Application"]["name"] == app, f"{tag}: sandbox of {kf['Application']['name']}")
          check("flatnix-version" in kf["Instance"], f"{tag}: not a flatnix instance: {kf['Instance']}")
          check(m["xdg_data_home"] == f"{HOME}/.var/app/{app}/data", f"{tag}: XDG_DATA_HOME {m}")
          return m


      def set_bg_permission(value: str) -> None:
          alice(
              f"{GDBUS} call --session --dest org.freedesktop.impl.portal.PermissionStore "
              "--object-path /org/freedesktop/impl/portal/PermissionStore "
              "--method org.freedesktop.impl.portal.PermissionStore.SetPermission "
              f"background true background {APP} \"['{value}']\""
          )


      def autostart_units() -> list[str]:
          out = alice("systemctl --user list-unit-files --no-legend 'app-*@autostart.service' || true")
          return [ln.split()[0] for ln in out.splitlines() if ln.strip()]


      def instances() -> str:
          return alice(f"{PS} 2>&1 || true")


      def ps_has(app: str) -> bool:
          return any(app in ln.split() for ln in instances().splitlines())


      def hold(tag: str) -> None:
          sh(f"rm -f {DATA}/release-{tag}")
          sh(f"{as_alice(f'flatpak run {APP} hold {tag}')} >/tmp/hold-{tag}.out 2>/tmp/hold-{tag}.err &")
          wait_marker(tag)


      def is_shim(path: str) -> bool:
          real = sh(f"readlink -f {path}").strip()
          bindir = real.rsplit("/", 1)[0]
          return sh(f"test -e {bindir}/../share/flatnix-shim/config.json && echo y || echo n").strip() == "y"


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("wiring: flatpak is the shim for the session, the user manager and the portal"):
              login = alice("command -v flatpak").strip()
              check(is_shim(login), f"login shell flatpak {login} is not the shim")
              mgr_path = alice("systemctl --user show-environment | sed -n 's/^PATH=//p'").strip()
              mgr = alice(f"env -i PATH={_shlex.quote(mgr_path)} sh -c 'command -v flatpak'").strip()
              check(is_shim(mgr), f"user manager PATH ({mgr_path}) finds {mgr}, not the shim")
              # the portal is up (start_session activated it)
              pid = alice("systemctl --user show -P MainPID xdg-desktop-portal.service").strip()
              ppath = sh(f"tr '\\0' '\\n' < /proc/{pid}/environ | sed -n 's/^PATH=//p'").strip()
              pflatpak = alice(f"env -i PATH={_shlex.quote(ppath)} sh -c 'command -v flatpak'").strip()
              check(is_shim(pflatpak), f"xdg-desktop-portal PATH ({ppath}) finds {pflatpak}")
              idx = read_json("/etc/flatnix/apps.json")
              machine.log(f"app index: {idx}")
              check(APP in idx["apps"] and idx["apps"][APP].startswith("/nix/store/"), f"index: {idx}")
              check(UAPP in idx["users"].get(CFG["user"], {}) and UAPP not in idx["apps"], f"index: {idx}")
              check(sh("readlink -f /etc/flatnix/apps.json").startswith("/nix/store/"), "index not in the store")

          with subtest("inspection: flatnix info, flatpak info, flatnix list, flatnix report"):
              mine = alice(f"flatnix info {APP} --show-permissions")
              shim = alice(f"flatpak info --show-permissions {APP}")
              check(mine.startswith("[Context]") and mine == shim, f"flatnix info:\n{mine}\nflatpak info:\n{shim}")
              listed = alice("flatnix list --columns=application").split()
              check(APP in listed and UAPP in listed, f"flatnix list: {listed}")
              check(sh("readlink -f /etc/flatnix/report.txt").startswith("/nix/store/"), "report not in the store")
              check(alice("flatnix report") == sh("cat /etc/flatnix/report.txt"), "flatnix report is not the report")

          with subtest("flatnix doctor: the host checks in a working session"):
              st, out = machine.execute(as_alice("flatnix doctor"))
              machine.log(out)
              got = {}
              for ln in out.splitlines():
                  label, _, rest = ln.partition("  ")
                  if label in ("PASS", "WARN", "FAIL", "SKIP"):
                      got[rest.split(": ", 1)[0]] = label
              must_pass = [
                  "user namespaces",
                  # no SELinux in the VM: PASS, "SELinux not active"
                  "Linux security modules",
                  "xdg-desktop-portal",
                  "portal backend",
                  "Wayland security context",
                  "X server on TCP",
                  "Spawn portal",
                  "desktop components",
                  "unsandboxed copies",
                  "runtime override files",
                  "user directories",
              ]
              for name in must_pass:
                  check(got.get(name) == "PASS", f"flatnix doctor: {name} is {got.get(name)}:\n{out}")
              # the kernel, the sound stack and the database's date are the
              # VM's own: these may warn, never fail
              for name in ["Landlock", "PipeWire socket", "PulseAudio socket"]:
                  check(got.get(name) in ("PASS", "WARN"), f"flatnix doctor: {name} is {got.get(name)}:\n{out}")
              # SKIP: a test database without a generation date
              check(got.get("Flathub database") in ("PASS", "WARN", "SKIP"), f"flatnix doctor: database:\n{out}")
              check(len(got) == 15, f"flatnix doctor: {sorted(got)}")
              check(st == 0, f"flatnix doctor exited {st}:\n{out}")
              if CFG["withFlatpak"]:
                  check("(as configured)" in out, f"flatnix doctor: Spawn line:\n{out}")

          with subtest("the real flatpak gets everything else"):
              if CFG["withFlatpak"]:
                  ver = alice("flatpak --version").strip()
                  check(ver.startswith("Flatpak "), f"flatpak --version: {ver}")
                  alice("flatpak remotes >/dev/null && flatpak list >/dev/null")
                  st, out = machine.execute(as_alice("flatpak run org.example.NotInstalled 2>&1"))
                  check(st != 0 and "flatnix" not in out and "not installed" in out,
                        f"unknown app id did not reach the real flatpak ({st}): {out}")
              else:
                  for cmd in ("--version", "remotes", "run org.example.NotInstalled"):
                      st, out = machine.execute(as_alice(f"flatpak {cmd} 2>&1"))
                      check(st == 127 and "no real flatpak" in out, f"flatpak {cmd} ({st}): {out}")

          with subtest("the per-user app runs for its user only"):
              alice(f"flatpak run {UAPP} marker useridx")
              wait_marker("useridx", UAPP)
              # root (another user) is not given alice's app
              st, out = machine.execute(f"/run/current-system/sw/bin/flatpak run {UAPP} marker root 2>&1")
              check(st != 0, f"root ran alice's app through the shim: {out}")

          with subtest("Background: RequestBackground with autostart writes a flatpak run entry"):
              set_bg_permission("yes")
              out = alice_run(f"{BG} request {BG} marker autostart", "/tmp/bg-request.err")
              res = json.loads(out.strip().splitlines()[-1])
              check(res["response"] == 0 and res["results"].get("background") is True
                    and res["results"].get("autostart") is True, f"RequestBackground: {res}")
              entry = parse_keyfile(sh(f"cat {HOME}/.config/autostart/{APP}.desktop"))["Desktop Entry"]
              EXEC = f"flatpak run --command={BG} {APP} marker autostart"
              check(entry["Exec"] == EXEC, f"autostart Exec: {entry}")
              check(entry.get("X-Flatpak") == APP and entry.get("X-XDP-Autostart") == APP, f"{entry}")

          with subtest("login autostart: systemd-xdg-autostart-generator runs it through the shim"):
              clear_marker("autostart")
              alice("systemctl --user daemon-reload")
              unit = f"app-{APP}@autostart.service"
              check(unit in autostart_units(), f"no {unit}: {autostart_units()}")
              cat = alice(f"systemctl --user cat {unit}")
              m = re.search(r"^ExecStart=:?(\S+) (.*)$", cat, re.M)
              check(m is not None, f"{unit} has no ExecStart:\n{cat}")
              assert m is not None
              check(is_shim(m.group(1)), f"{unit} ExecStart:\n{cat}")
              check(m.group(2) == EXEC.split(" ", 1)[1], f"{unit} arguments: {m.group(2)}")
              alice(f"systemctl --user start {unit}")
              mk = wait_marker("autostart")
              check(mk["argv"] == ["marker", "autostart"], f"autostart argv {mk['argv']}")
              # the same line through the session's PATH
              clear_marker("autostart")
              alice(EXEC)
              wait_marker("autostart")

          with subtest("background monitor, ps and kill"):
              hold("bg1")
              machine.wait_until_succeeds("test -s /tmp/hold-bg1.out", timeout=60)
              check(json.loads(sh("cat /tmp/hold-bg1.out").splitlines()[0])["set_status"] == "ok",
                    "SetStatus failed: " + sh("cat /tmp/hold-bg1.out /tmp/hold-bg1.err"))
              check(ps_has(APP), f"flatpak ps does not list {APP}:\n{instances()}")
              mon = (f"{GDBUS} call --session --dest org.freedesktop.background.Monitor "
                     "--object-path /org/freedesktop/background/monitor --method "
                     "org.freedesktop.DBus.Properties.Get org.freedesktop.background.Monitor BackgroundApps")
              machine.wait_until_succeeds(as_alice(f"{mon} | grep -F {APP} | grep -F 'flatnix bg1'"), timeout=60)
              alice(f"flatpak kill {APP}")
              machine.wait_until_succeeds(as_alice(no_match(PS, APP, fixed=True)), timeout=30)
              # the portal kills a background app without the permission
              set_bg_permission("no")
              hold("bg2")
              machine.wait_until_succeeds(as_alice(no_match(PS, APP, fixed=True)), timeout=90)
              set_bg_permission("yes")
              sh(f"touch {DATA}/release-bg1 {DATA}/release-bg2")

          with subtest("DynamicLauncher: not reachable without the opt-in, other portals are"):
              idx = read_json("/etc/flatnix/apps.json")
              opts = read_json(idx["apps"][APP])["options"]
              uopts = read_json(idx["users"][CFG["user"]][UAPP])["options"]
              check(opts.get("dynamicLauncher") is True, f"{APP} options: {opts}")
              check("dynamicLauncher" not in uopts, f"{UAPP} options: {uopts}")
              rep = sh(f"cat {CFG['report']}/report.txt")
              lines = [ln for ln in report_entries(rep) if "DynamicLauncher portal reachable" in ln]
              check(len(lines) == 1 and APP in lines[0], f"report CHECK lines: {lines}")
              out = alice_run("flatnix-vmtest-bguser probe", "/tmp/bg-probe.err")
              res = json.loads(out.strip().splitlines()[-1])
              machine.log(f"probe ({UAPP}): {json.dumps(res, indent=1)}")
              denied = "org.freedesktop.DBus.Error.AccessDenied"
              for k in ("dl_prepare", "dl_install", "dl_launch", "dl_install_noiface"):
                  check(not res[k]["ok"] and res[k]["error"] == denied, f"{k} not refused by the proxy: {res[k]}")
              for k in ("version org.freedesktop.portal.DynamicLauncher", "version org.freedesktop.portal.Settings",
                        "version org.freedesktop.portal.FileChooser"):
                  check(res[k]["ok"] and isinstance(res[k]["value"], int) and res[k]["value"] >= 1, f"{k}: {res[k]}")
              check(res["introspect"]["ok"] and len(res["introspect"]["interfaces"]) == 3, f"introspect: {res['introspect']}")
              for k in ("ping", "settings", "set_status"):
                  check(res[k]["ok"], f"{k}: {res[k]}")
              # the portal itself rejected the URI (response 2), after the proxy passed the call
              check(res["open_uri"] == {"ok": True, "response": 2}, f"open_uri: {res['open_uri']}")
              check(res["documents"]["ok"] and res["documents"]["value"].startswith("/run/user/"),
                    f"documents: {res['documents']}")
              left = sh(f"ls {HOME}/.local/share/xdg-desktop-portal/applications 2>/dev/null | grep -F {UAPP} || true")
              check(left.strip() == "", f"a launcher of {UAPP} was written: {left}")
              # the app that opts in reaches the portal (its errors are the portal's own)
              out = alice_run(f"{BG} probe", "/tmp/bg-probe-optin.err")
              res = json.loads(out.strip().splitlines()[-1])
              machine.log(f"probe ({APP}): {json.dumps(res, indent=1)}")
              for k in ("dl_install", "dl_launch"):
                  check(not res[k]["ok"] and res[k]["error"] != denied, f"{k} with the opt-in: {res[k]}")
              check(res["dl_prepare"]["ok"], f"dl_prepare with the opt-in: {res['dl_prepare']}")

          with subtest("DynamicLauncher: an installed launcher starts the app sandboxed"):
              clear_marker("dl")
              out = alice_run(f"{BG} dl-install launcher1 '{BG} marker dl'", "/tmp/bg-dl.err")
              res = json.loads(out.strip().splitlines()[-1])
              machine.log(f"dynamic launcher: {res}")
              check(res["prepare"]["response"] == 0 and res.get("Install") == "ok"
                    and res.get("Launch") == "ok", f"DynamicLauncher: {res}")
              did = f"{APP}.launcher1.desktop"
              path = f"{HOME}/.local/share/xdg-desktop-portal/applications/{did}"
              entry = parse_keyfile(sh(f"cat {path}"))["Desktop Entry"]
              check(entry["Exec"] == f"flatpak run --command={BG} '{APP}' marker dl", f"launcher: {entry}")
              check(entry.get("X-Flatpak") == APP, f"launcher: {entry}")
              sh(f"test -L {HOME}/.local/share/applications/{did}")
              wait_marker("dl")  # started by the portal's Launch
              clear_marker("dl")
              alice(f"gio launch {HOME}/.local/share/applications/{did}")
              wait_marker("dl")

          UBG = "flatnix-vmtest-bguser"
          SECRET = f"{HOME}/secret.txt"
          REFUSED = "flatpak (flatnix shim)"


          def autostart_foreign(name: str, cmdline: list[str], expect: str) -> str:
              """APP (in its sandbox) asks for autostart with `cmdline`; the
              generator's unit is started, the shim refuses it (`expect` in
              its message). Returns the Exec."""
              q = " ".join(_shlex.quote(c) for c in cmdline)
              out = alice_run(f"{BG} request {q}", f"/tmp/foreign-{name}.err")
              res = json.loads(out.strip().splitlines()[-1])
              check(res["response"] == 0 and res["results"].get("autostart") is True, f"{name}: {res}")
              ex = parse_keyfile(sh(f"cat {HOME}/.config/autostart/{APP}.desktop"))["Desktop Entry"]["Exec"]
              machine.log(f"{name}: Exec={ex}")
              alice("systemctl --user daemon-reload")
              unit = f"app-{APP}@autostart.service"
              alice(f"systemctl --user reset-failed {unit} || true")
              since = sh("date +%s").strip()
              alice(f"systemctl --user start {unit} || true")
              machine.wait_until_succeeds(as_alice(unit_stopped(unit)), timeout=60)
              status = alice(f"systemctl --user show -P ExecMainStatus {unit}").strip()
              check(status == "125", f"{name}: {unit} exited {status}, not refused (125)")
              # (matched by uid: a process this short-lived may be logged
              # before journald can attribute it to its unit)
              machine.wait_until_succeeds(
                  f"journalctl _UID={UID} --since=@{since} -o cat --no-pager"
                  f" | grep -F '{REFUSED}' | grep -F -e {_shlex.quote(expect)}",
                  timeout=30,
              )
              return ex


          def dl_foreign(name: str, suffix: str, words: str, expect: str, lines: tuple[str, ...] = ()) -> None:
              """APP installs a launcher with `Exec=%c` whose translated
              Names are `words` (and more `lines`), and the portal
              launches it."""
              names = [f"Name[{lang}]={words}" for lang in ("en_US.UTF-8", "en_US", "en", "C")]
              extra = "\\n".join(names + list(lines))
              since = sh("date +%s").strip()
              out = alice_run(f"{BG} dl-install {suffix} %c {_shlex.quote(extra)}", f"/tmp/foreign-{name}.err")
              res = json.loads(out.strip().splitlines()[-1])
              check(res.get("Install") == "ok" and res.get("Launch") == "ok", f"{name}: {res}")
              did = f"{APP}.{suffix}.desktop"
              machine.log(f"{name}: " + sh(f"cat {HOME}/.local/share/xdg-desktop-portal/applications/{did}"))
              machine.wait_until_succeeds(
                  f"journalctl _UID={UID} --since=@{since} -o cat --no-pager | grep -F '{REFUSED}'"
                  f" | grep -F -e {_shlex.quote(expect.replace('@DID@', did))}",
                  timeout=60,
              )
              # the same entry from the session (gio launch)
              sh(f"rm -f /tmp/foreign-{name}.gio")
              alice(f"gio launch {HOME}/.local/share/applications/{did} 2>/tmp/foreign-{name}.gio || true")
              machine.wait_until_succeeds(
                  f"grep -F '{REFUSED}' /tmp/foreign-{name}.gio"
                  f" | grep -F -e {_shlex.quote(expect.replace('@DID@', did))}",
                  timeout=60,
              )


          def no_marker(tag: str, app: str) -> None:
              # sleep-ok: an absence has no event to wait for; a run would write the marker within 2 s
              sh("sleep 2")
              p = marker_path(tag, app)
              st, out = machine.execute(f"test -e {p} && cat {p}")
              check(st != 0, f"{tag}: {app} ran: {out}")

          with subtest("binding: a line runs only the app of its entry, without --file-forwarding"):
              sh(f"echo TOPSECRET-host-only > {SECRET} && chown {CFG['user']} {SECRET} && chmod 600 {SECRET}")
              for tag, app in (("swapped", UAPP), ("sh", UAPP), ("ff", APP), ("dlswap", UAPP), ("dlff", APP),
                               ("dlterm", UAPP), ("dlnbsp", UAPP), ("dlsecond", UAPP)):
                  clear_marker(tag, app)
              # a line that names another app
              ex = autostart_foreign("swap", [f"{UBG} {UAPP} marker swapped"], f"not of {UAPP}")
              check(ex.startswith(f"flatpak run --command={UBG} {UAPP} "), f"nothing to test: {ex}")
              no_marker("swapped", UAPP)
              # ... with a shell as the command
              autostart_foreign("sh", [f'sh {UAPP} -c "exec {UBG} marker sh"'], f"not of {UAPP}")
              no_marker("sh", UAPP)
              # --file-forwarding with a host file the app cannot see
              ex = autostart_foreign(
                  "ff", [f"{BG} --file-forwarding", "marker", "ff", "@@", SECRET, "@@"], "--file-forwarding is refused"
              )
              check("--file-forwarding" in ex.split(), f"nothing to test: {ex}")
              no_marker("ff", APP)
              # DynamicLauncher launchers that name another app
              dl_foreign("dlswap", "foreign1", f"{UBG} {UAPP} marker dlswap", "@DID@ of " + APP)
              no_marker("dlswap", UAPP)
              dl_foreign(
                  "dlff", "foreign2", f"{BG} --file-forwarding {APP} marker dlff @@ {SECRET} @@", "--file-forwarding is refused"
              )
              no_marker("dlff", APP)
              # Terminal=true (kept by the portal): GLib puts a terminal in
              # front, which runs the line in its child, so the shim is not
              # the process GIO_LAUNCHED_DESKTOP_FILE_PID names
              sh("rm -f /tmp/vmtest-terminal.log")
              dl_foreign("dlterm", "foreign3", f"{UBG} {UAPP} marker dlterm", "@DID@ of " + APP, ("Terminal=true",))
              no_marker("dlterm", UAPP)
              did = f"{APP}.foreign3.desktop"
              entry = parse_keyfile(sh(f"cat {HOME}/.local/share/xdg-desktop-portal/applications/{did}"))
              check(entry["Desktop Entry"].get("Terminal") == "true", f"Terminal=true not kept: {entry}")
              term = sh("cat /tmp/vmtest-terminal.log")
              check(term.count("flatpak run") >= 2, f"the launches did not go through the terminal: {term}")
              # entries with Unicode spaces in their keys are read as GLib
              # reads them
              dl_foreign("dlnbsp", "foreign4", f"{UBG} {UAPP} marker dlnbsp", "@DID@ of " + APP, ("\u00a0[x]=1",))
              no_marker("dlnbsp", UAPP)
              dl_foreign(
                  "dlsecond",
                  "foreign5",
                  f"{UBG} {UAPP} marker dlsecond",
                  "looks like X-Flatpak",
                  ("X-Flatpak=placeholder", f"X-Flatpak\u00a0={UAPP}"),
              )
              no_marker("dlsecond", UAPP)
              entry_text = sh(f"cat {HOME}/.local/share/xdg-desktop-portal/applications/{APP}.foreign5.desktop")
              check(f"X-Flatpak={APP}\n" in entry_text and f"X-Flatpak\u00a0={UAPP}" in entry_text, f"not as written: {entry_text}")
              # a line that names an app that is not a flatnix app: not
              # passed on to the real flatpak, nor answered with 127
              # without one
              autostart_foreign(
                  "other",
                  ['sh --filesystem=host org.example.NotInstalled -c "touch /tmp/vmtest-foreign-other"'],
                  "not of org.example.NotInstalled",
              )
              check(sh("ls /tmp | grep -c vmtest-foreign-other || true").strip() == "0", "the line ran")
              # nothing of the host file reached a sandbox
              st, out = machine.execute(f"grep -rl TOPSECRET {HOME}/.var/app")
              check(st != 0, f"the host file reached a sandbox: {out}")
              # the app's own lines still run
              clear_marker("after")
              autostart_ok = f"flatpak run --command={BG} {APP} marker after"
              alice_run(f"{BG} request {BG} marker after", "/tmp/foreign-after.err")
              ex = parse_keyfile(sh(f"cat {HOME}/.config/autostart/{APP}.desktop"))["Desktop Entry"]["Exec"]
              check(ex == autostart_ok, f"autostart Exec: {ex}")
              alice("systemctl --user daemon-reload")
              alice(f"systemctl --user reset-failed app-{APP}@autostart.service || true")
              alice(f"systemctl --user start app-{APP}@autostart.service")
              wait_marker("after")
              sh(f"rm -f {SECRET}")

          NOSIG = "flatnix-vmtest-nosignal"
          DLDIR = f"{HOME}/.local/share/xdg-desktop-portal/applications"

          def nosignal(mode: str, entry: str, name: str) -> tuple[int, str]:
              """Run `entry` the way a launcher without a signal does; its
              exit status and stderr (the shim's message)."""
              st, _ = machine.execute(as_alice(f"{NOSIG} {mode} {entry} 2>/tmp/nosig-{name}.err"))
              err = sh(f"cat /tmp/nosig-{name}.err")
              machine.log(f"nosignal {mode} {entry}: {st}: {err}")
              return st, err

          with subtest("launchers without a signal: an app's own lines only"):
              for tag, app in (("dl", APP), ("after", APP), ("dlswap", UAPP), ("qsswap", UAPP), ("dexswap", UAPP)):
                  clear_marker(tag, app)
              # the app's own launcher and autostart entry, however split
              for mode in ("quickshell", "keyfile"):
                  st, err = nosignal(mode, f"{DLDIR}/{APP}.launcher1.desktop", f"own-{mode}")
                  check(st == 0, f"{mode}: the app's own launcher did not run ({st}): {err}")
                  wait_marker("dl")
                  clear_marker("dl")
              st, err = nosignal("split", f"{HOME}/.config/autostart/{APP}.desktop", "own-split")
              check(st == 0, f"split: the app's own autostart entry did not run ({st}): {err}")
              wait_marker("after")
              # rofi: GLib's launch from a key file
              st, err = nosignal("keyfile", f"{DLDIR}/{APP}.foreign1.desktop", "rofi")
              check(st == 125 and REFUSED in err, f"rofi-style launch not refused ({st}): {err}")
              no_marker("dlswap", UAPP)
              # Quickshell's Exec parser
              qs = f"'{UBG}\" {UAPP} marker qsswap \"x' y"
              out = alice_run(f"{BG} dl-install foreign6 {_shlex.quote(qs)}", "/tmp/nosig-qs-install.err")
              check(json.loads(out.strip().splitlines()[-1]).get("Install") == "ok", f"install: {out}")
              ex = parse_keyfile(sh(f"cat {DLDIR}/{APP}.foreign6.desktop"))["Desktop Entry"]["Exec"]
              machine.log(f"qsswap: Exec={ex}")
              st, err = nosignal("quickshell", f"{DLDIR}/{APP}.foreign6.desktop", "qs")
              check(f"'--command={UBG}', '{UAPP}'" in err, f"nothing to test: {err}")
              check(st == 125 and REFUSED in err, f"Quickshell-style launch not refused ({st}): {err}")
              no_marker("qsswap", UAPP)
              # an autostart runner splitting the Background line
              alice_run(f"{BG} request {_shlex.quote(f'{UBG} {UAPP} marker dexswap')}", "/tmp/nosig-dex.err")
              st, err = nosignal("split", f"{HOME}/.config/autostart/{APP}.desktop", "dex")
              check(st == 125 and REFUSED in err and f"{UAPP}" in err, f"dex-style launch not refused ({st}): {err}")
              no_marker("dexswap", UAPP)
              # a line that names a non-flatnix app with sandbox options
              # (refused before any real flatpak; without one, not 127)
              alice_run(
                  f"{BG} request "
                  + _shlex.quote('sh --filesystem=host org.example.NotInstalled -c "touch /tmp/vmtest-nosig-other"'),
                  "/tmp/nosig-other.err",
              )
              st, err = nosignal("split", f"{HOME}/.config/autostart/{APP}.desktop", "other")
              check(st == 125 and REFUSED in err, f"pass-through not refused ({st}): {err}")
              check(sh("ls /tmp | grep -c vmtest-nosig-other || true").strip() == "0", "the line ran")
              alice_run(f"{BG} request {BG} marker after", "/tmp/nosig-restore.err")

          with subtest("planted autostart entries run nothing on the host"):
              planted = {
                  "planted_unknown": "flatpak run --command=touch org.flatnix.DoesNotExist /tmp/vmtest-planted-unknown",
                  "planted_path": "flatpak run ../../../run/current-system/sw/bin/touch /tmp/vmtest-planted-path",
                  "planted_outside": f"flatpak run --command=/run/current-system/sw/bin/touch {APP} /tmp/vmtest-planted-outside",
                  "planted_dotdot": f"flatpak run --command=/nix/store/../run/current-system/sw/bin/touch {APP} /tmp/vmtest-planted-dotdot",
                  "planted_option": f"flatpak run --filesystem=host --command=touch {APP} /tmp/vmtest-planted-option",
                  "planted_shape": f"flatpak run --command=touch {APP} /tmp/vmtest-planted-shape",
                  "planted_sandbox": f"flatpak run --user --command=touch {APP} /tmp/vmtest-planted-sandbox",
              }
              for name, ex in planted.items():
                  alice(f"printf '[Desktop Entry]\\nType=Application\\nName={name}\\nExec={ex}\\n' "
                        f"> {HOME}/.config/autostart/{name}.desktop")
              alice("systemctl --user daemon-reload")
              units = autostart_units()
              for name, ex in planted.items():
                  unit = f"app-{name}@autostart.service"
                  check(unit in units, f"no {unit}: {units}")
                  ust, _ = machine.execute(as_alice(f"systemctl --user start {unit}"))
                  st, out = machine.execute(as_alice(f"{ex} 2>&1"))
                  machine.log(f"{name}: unit {ust}, shell {st}: {out.strip()}")
                  if name == "planted_sandbox":
                      check(st == 0, f"{name}: the in-closure command did not run in the sandbox: {out}")
                  else:
                      check(st != 0, f"{name} exited {st}: {out}")
              # sleep-ok: an absence has no event to wait for; a planted command would run within 2 s
              sh("sleep 2")
              left = sh("ls /tmp | grep vmtest-planted || true").split()
              check(left == [], f"planted entries ran on the host: {left}")
              for name in planted:
                  alice(f"rm -f {HOME}/.config/autostart/{name}.desktop")
              alice("systemctl --user daemon-reload")

          with subtest("removing the autostart entry"):
              alice(f"rm -f {HOME}/.config/autostart/{APP}.desktop")
              alice("systemctl --user daemon-reload")
              check(f"app-{APP}@autostart.service" not in autostart_units(), "autostart unit left")
    '';
}
