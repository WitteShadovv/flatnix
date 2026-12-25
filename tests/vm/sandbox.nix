# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-sandbox: a real user session (lingering user, headless sway with
# wp_security_context_v1, xdg-desktop-portal + gtk backend, document portal).
# A test app whose profile is matched to Flathub (forced app ID
# org.gnome.Calculator) runs the static probe and checker.py in its sandbox:
#   * no access to ~/.ssh or other home content;
#   * /nix/store holds only the closure (+ host closures, icon roots);
#   * seccomp blocks unshare(CLONE_NEWUSER) with EPERM;
#   * /.flatpak-info content (architecture.md 6.2) == host instance info;
#   * xdg-desktop-portal treats the caller as sandboxed (Documents.Lookup
#     -> org.freedesktop.portal.Error.NotAllowed);
#   * D-Bus filtered: ListNames hides org.flatnix.HostSecret, Ping fails
#     by well-known and by unique name, org.freedesktop.Flatpak (running
#     flatpak-session-helper) unreachable, BecomeMonitor and
#     UpdateActivationEnvironment denied;
#   * the portal identifies *this* app: a Documents.Add from inside is
#     granted to exactly the app's ID;
#   * the desktop entry's rewritten Exec= (flatnix-run --file-forwarding
#     ... @@ %F @@) is executed with a host file: the app gets the usual
#     sandbox and sees the file only through the document portal;
#   * live instance: .ref locked, bwrapinfo.json, proxy bwrap carries the
#     same /.flatpak-info, wayland security-context socket, `flatpak ps`;
#   * two concurrent launches get distinct instances; filesystems=host keeps
#     /nix/store closure-only; symlinks planted in the persist= dir or the
#     cache dir (CVE-2024-42472 class) and a ~/vmlink -> /nix export are not
#     followed, while a granted ~/hmlink -> store file works (its store path
#     only); symlinks pre-planted at $XDG_RUNTIME_DIR/.flatpak/<app> or
#     its tmp/xdg-run: either refused, or followed exactly as Flatpak 1.18.6
#     does (only runtime-dir members / mount points created, nothing existing
#     changed);
#   * D-Bus activation of the app's own name starts the sandboxed copy even
#     though the package is in both systemPackages and services.dbus.packages
#     (architecture.md 8, item 1), for the selected bus implementation, and that
#     copy is confined like a direct launch (seccomp, closure-only store, no
#     home, no host env);
#   * the portal's XDG_DATA_DIRS covers system and per-user profiles (8.2);
#   * flatnix-migrate (docs/configuration.md, "Moving existing app data"): a
#     host config directory, named by the package name, is only planned
#     without a terminal, then copied (a relative link as a link) into
#     ~/.var/app/<appId>/config, where the app reads it through
#     $XDG_CONFIG_HOME; the copy is not replaced without --force, and the
#     host copy stays;
#   * startup cost with the closure size (8.5) is logged;
#   * extraBinds of a NixOS environment.etc directory (links through
#     /etc/static into the store) into a GUI app: the files are readable,
#     and so is a store path a file names (its closure), while /etc/static
#     and the /etc tree's store path stay out (architecture.md 6.11); an
#     /etc entry whose closure holds the system's package set, and a bind
#     into that package set, bring none of it in;
#   * a System Bus Policy (--system-talk-name) gets the filtering system-bus
#     proxy: through $DBUS_SYSTEM_BUS_ADDRESS and /run/dbus/system_bus_socket
#     alike only the granted name answers (not a second service of the same
#     test, systemd1 or login1, also not by unique name), ListNames hides
#     the rest, BecomeMonitor is refused, and the socket is not the host's;
#     an --own-name grant is the only name outside the app ID it may own;
#   * filesystems=host: other apps' ~/.var/app and the cli sandboxes'
#     ~/.var/cli stay hidden (C3);
#   * the probe of the matched app is compared with the Flatpak capture of
#     the same app (tests/probe/compare.py with parity-allow.json and the
#     VM host's parity-allow-vm.json): anything else more permissive fails;
#   * filesystems=host: ~/.local/share/flatpak (Flatpak's user
#     installation) is an empty tmpfs.
{
  pkgs,
  flatnixModule,
  common,
  dbusImplementation ? "broker",
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;
  # A GUI app that binds a directory of environment.etc links read-only (a
  # browser's managed policies, say). The policy names another store path,
  # which is only in the policy file's closure.
  etcBindApp = common.mkTestApp {
    pname = "flatnix-vmtest-etcbind";
    desktopId = "flatnix-vmtest-etcbind";
  };
  outOfStoreLink = pkgs.runCommand "flatnix-vmtest-oos" { } ''
    mkdir $out
    ln -s ${common.home}/vmoos $out/bind
    ln -s ${common.home}/.config/vmoos-real $out/xdg
  '';
  etcBindExt = pkgs.writeText "flatnix-vmtest-etcbind-ext" "extension-payload\n";
  etcBindPolicy = pkgs.writeText "flatnix-vmtest-policies.json" (
    builtins.toJSON {
      marker = "policy-marker";
      extension = "${etcBindExt}";
    }
  );
  # an app with a System Bus Policy: one of two test services on the system
  # bus, plus one own-name grant on the session bus
  sysBusApp = common.mkTestApp {
    pname = "flatnix-vmtest-sysbus";
    desktopId = "flatnix-vmtest-sysbus";
  };
  systemNames = [
    "org.flatnix.SystemOk"
    "org.flatnix.SystemSecret"
  ];
  # root owns them, everyone may call them (so the host control reaches both)
  sysBusConf = pkgs.writeTextDir "share/dbus-1/system.d/org.flatnix.vmtest.conf" ''
    <!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
     "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
    <busconfig>
      <policy user="root">
        ${lib.concatMapStrings (n: ''<allow own="${n}"/>'') systemNames}
      </policy>
      <policy context="default">
        ${lib.concatMapStrings (n: ''<allow send_destination="${n}"/>'') systemNames}
      </policy>
    </busconfig>
  '';
  # compare.py with what it needs (no Markdown: hygiene's docs-only rule)
  probeCompare = lib.fileset.toSource {
    root = ../probe;
    fileset = lib.fileset.unions [
      ../probe/compare.py
      ../probe/scrub.py
      ../probe/parity-allow.json
      ../probe/parity-allow-vm.json
      ../probe/reference/flatpak-org.gnome.Calculator.json
    ];
  };
in
{
  name = "flatnix-sandbox-${dbusImplementation}";

  nodes.machine =
    { config, ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      services.dbus.implementation = dbusImplementation;
      security.flatnix = {
        enable = true;
        apps = {
          flatnix-vmtest-app = {
            appId = common.matchedAppId;
            envPassthrough = common.probeEnv;
          };
          flatnix-vmtest-hostfs.permissions = common.hostfsPermissions;
          flatnix-vmtest-sysbus = {
            permissions = [
              "--system-talk-name=org.flatnix.SystemOk"
              "--own-name=org.mpris.MediaPlayer2.vmtestx"
            ];
            envPassthrough = common.probeEnv;
          };
          flatnix-vmtest-persist.permissions = common.persistPermissions;
          flatnix-vmtest-etcbind.extraBinds = [
            {
              src = "/etc/flatnix-vmtest-policies";
              mode = "ro";
            }
            # its entry names the system's package set (as a NixOS unit or
            # D-Bus configuration does): left as on the host
            {
              src = "/etc/flatnix-vmtest-sysref";
              mode = "ro";
            }
            # a directory inside the system's package set: not walked
            {
              src = "/run/current-system/sw/share/applications";
              dest = "/run/flatnix-vmtest-sw-applications";
              mode = "ro";
            }
            # a link through the store (Home Manager's mkOutOfStoreSymlink),
            # made by the test
            {
              src = "~/vmoos-link";
              dest = "/run/flatnix-vmtest-oos";
              mode = "rw";
              optional = true;
            }
          ];
          flatnix-vmtest-etcbind.permissions = [
            "--filesystem=~/vmoos/sub"
            # its second mount, at the app's own directory, follows the link
            "--filesystem=xdg-config/vmoos"
            "--filesystem=~/.config/vmoos-real/sub"
          ];
        };
      };
      environment.etc = {
        "flatnix-vmtest-policies/policies.json".source = etcBindPolicy;
        "flatnix-vmtest-policies/sub/nested.conf".text = "nested-marker\n";
        # a copy, not a link
        "flatnix-vmtest-policies/local.conf" = {
          text = "local-marker\n";
          mode = "0444";
        };
        "flatnix-vmtest-sysref/ref.conf".text = "sysref-marker ${config.system.path}\n";
      };
      environment.systemPackages = [
        common.matchedApp
        common.hostfsApp
        common.persistApp
        etcBindApp
        sysBusApp
      ];
      # The same session service also reaches the bus through
      # services.dbus.packages (wrapServicePackages, default true).
      services.dbus.packages = [
        common.matchedApp
        sysBusConf
      ];
      systemd.services = lib.listToAttrs (
        map (n: {
          name = "vmtest-${lib.toLower (lib.last (lib.splitString "." n))}";
          value = {
            description = "${n} on the system bus (flatnix VM tests)";
            wantedBy = [ "multi-user.target" ];
            serviceConfig = {
              Type = "dbus";
              BusName = n;
              ExecStart = "${pkgs.dbus}/bin/dbus-test-tool echo --system --name=${n}";
            };
          };
        }) systemNames
      );
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly dbusImplementation;
        etcBindExt = "${etcBindExt}";
        outOfStoreLink = "${outOfStoreLink}";
        etcBindPolicy = "${etcBindPolicy}";
        unixListen = "${./unixlisten.py}";
        probeCompare = "${probeCompare}";
      }
      // common.nodeCfg nodes
    )
    + ''
      APP = CFG["matchedAppId"]
      BIN = "/run/current-system/sw/bin/flatnix-vmtest-app-check"
      PROBE_BIN = "/run/current-system/sw/bin/flatnix-vmtest-app-probe"

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()
          start_host_socket_standins()

      if not CFG["preconditionsOnly"]:
          with subtest("portal environment (architecture 8.2)"):
              check_portal_environment()

          with subtest("wrapper and profile"):
              run, prof_path, orig = wrapper_script(BIN)
              prof = read_json(prof_path)
              check(prof["appId"] == APP, f"appId {prof['appId']}")
              check(prof["match"]["source"] == "flathub", f"source {prof['match']['source']}")
              check(prof["match"]["method"] == "override", f"method {prof['match']['method']}")
              for v in ("PROBE_HOST_NS", "PROBE_HOST_HOME"):
                  check(v in prof["options"]["extraEnvPassthrough"], f"{v} not in extraEnvPassthrough")
              d = sh("cat /run/current-system/sw/share/applications/org.flatnix.VmTestApp.desktop")
              check(f"X-Flatpak={APP}" in d, "X-Flatpak missing")
              check("--file-forwarding" in d and "@@ %F @@" in d, f"Exec not rewritten with @@ markers:\n{d}")
              alias = sh(f"cat /run/current-system/sw/share/applications/{APP}.desktop")
              check("NoDisplay=true" in alias, "alias desktop file not hidden")

          with subtest("matched sandbox: checker + probe"):
              secret_unique = host_unique_name("org.flatnix.HostSecret")
              res = run_checker(BIN, f"--doc-add --unique {secret_unique}")
              probe = run_probe(PROBE_BIN, save="/tmp/vmtest-probe-calculator.json")
              info = check_common_sandbox(res, probe, APP, prof)
              check("ping_unique" in res, "unique-name ping not run")
              check_no_home(res, probe)
              check_document_owner(res, APP)
              ctx = info["Context"]
              check(set(klist(ctx.get("shared"))) == {"ipc", "network"}, f"shared={ctx.get('shared')}")
              check("wayland" in klist(ctx.get("sockets")), f"sockets={ctx.get('sockets')}")
              fs = klist(ctx.get("filesystems"))
              check(not any(f.split(":")[0] in ("home", "host", "~") for f in fs), f"filesystems={fs}")
              # shared=network: host netns is shared (control for vm-strict)
              check(res["host_tcp"] == "OK", f"host listener unreachable with shared=network: {res['host_tcp']}")
              check(probe["network"]["host_tcp_listener"]["reachable"] is True, "probe: host listener unreachable")
              # ... but not its abstract sockets: Landlock scopes them (stricter than Flatpak)
              ab = probe["network"]["host_abstract_unix"]
              check(ab["result"] == "EPERM", f"probe: host abstract socket with shared=network: {ab}")

          with subtest("probe parity: the capture next to Flatpak's (compare.py)"):
              # the Flatpak capture of the same app (tests/probe/PARITY.md),
              # with the rules of parity-allow.json and those of the VM
              # host (parity-allow-vm.json: the reference was taken on a
              # masked desktop host, with its home under /tmp/<env>, no
              # portals and no document mount). Anything else more
              # permissive than Flatpak fails.
              PC = CFG["probeCompare"]
              machine.copy_from_machine("/tmp/vmtest-probe-calculator.json", "")
              st, cmp = machine.execute(
                  f"{CFG['python']} -I -B {PC}/compare.py --allow {PC}/parity-allow.json "
                  f"--allow {PC}/parity-allow-vm.json --fail-on-more-permissive "
                  f"{PC}/reference/flatpak-org.gnome.Calculator.json /tmp/vmtest-probe-calculator.json 2>&1"
              )
              machine.log(f"compare.py exit {st}:\n{cmp}")
              check(
                  st == 0 and "=== MORE PERMISSIVE in B (0)" in cmp,
                  "more permissive than Flatpak (tests/probe/PARITY.md; a difference of the VM host "
                  f"goes to tests/probe/parity-allow-vm.json, with why):\n{cmp[:6000]}",
              )

          with subtest("desktop entry Exec= with file forwarding"):
              fwd = f"{HOME}/Documents/forwarded.txt"
              alice(f"mkdir -p {HOME}/Documents && echo FORWARDED-CONTENT > {fwd}")
              d = sh("cat /run/current-system/sw/share/applications/org.flatnix.VmTestApp.desktop")
              exec_value = next(ln.split("=", 1)[1] for ln in d.splitlines() if ln.startswith("Exec="))
              argv = expand_desktop_exec(exec_value, [fwd])
              machine.log(f"Exec={exec_value} -> {argv}")
              check(fwd in argv, f"Exec= expansion lost the file: {argv}")
              out = alice_run(f"env {LEAK_ENV_SH} {shlex.join(argv)} --path {fwd}", "/tmp/vmtest-exec.err")
              dres = json.loads(out.strip().splitlines()[-1])
              check_common_sandbox(dres, None, APP, prof)
              check_no_home(dres, None)
              files = dres["files"]
              check(len(files) == 1, f"the app got {len(files)} file arguments: {files}")
              f0 = files[0]
              check(f0["arg"] != fwd, f"the host path was passed unchanged: {f0}")
              check(
                  f0["arg"].startswith(f"{RUNTIME}/doc/") or f0["arg"].startswith("/run/flatpak/doc/"),
                  f"forwarded file is not a document-portal path: {f0}",
              )
              check(f0["arg"].endswith("/forwarded.txt"), f"forwarded file lost its name: {f0}")
              check(f0.get("content", "").strip() == "FORWARDED-CONTENT", f"forwarded file unreadable: {f0}")
              check(not dres["paths"][fwd]["exists"], f"the host path {fwd} is visible in the sandbox")
              # the portal granted the document to this app
              doc_id = f0["arg"].split("/doc/", 1)[1].split("/")[0]
              info_out = alice(
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Documents "
                  f"--object-path /org/freedesktop/portal/documents --method org.freedesktop.portal.Documents.Info {doc_id}"
              )
              check(set(re.findall(r"'([^']+)':\s*\[", info_out)) == {APP}, f"forwarded document permissions: {info_out}")

          with subtest("live instance seen from the host"):
              hold_and_inspect(BIN, APP)

          with subtest("concurrent launches get distinct instances"):
              concurrent_instances(BIN, APP)

          with subtest("filesystems=host keeps /nix/store closure-only"):
              HBIN = "/run/current-system/sw/bin/flatnix-vmtest-hostfs-check"
              _, hprof_path, _ = wrapper_script(HBIN)
              hprof = read_json(hprof_path)
              check("host" in hprof["permissions"]["context"].get("filesystems", []), "hostfs profile lacks filesystems=host")
              # C3: a cli sandbox's private home (start_session planted
              # ~/.var/app/org.other.App)
              alice(f"mkdir -p {HOME}/.var/cli/agent && echo CLI-TOKEN > {HOME}/.var/cli/agent/token")
              hres = run_checker(HBIN, VAR_HIDDEN_ARGS)
              hp = hres["paths"]
              check(hp[f"{HOME}/secret.txt"]["exists"], "control: filesystems=host does not export the home")
              check_var_hidden(hres, hprof["appId"])
              check(hp["/run/host/root"]["exists"], "filesystems=host without /run/host/root (host-root)")
              check(hp["/run/host/root/nix"].get("entries") == [], f"/run/host/root/nix not hidden: {hp['/run/host/root/nix']}")
              for q in ("/nix/var", "/nix/var/nix/daemon-socket/socket"):
                  check(not hp[q]["exists"], f"{q} visible with filesystems=host")
              hstore = hres["nix_store"]
              check(isinstance(hstore, list), f"/nix/store unreadable: {hstore}")
              hallowed = {q.split("/")[3] for q in allowed_store_paths(hprof)}
              hextra = sorted(set(hstore) - hallowed)
              check(not hextra, f"filesystems=host: /nix/store entries outside the closure: {hextra[:20]}")
              check(CFG["hello"].split("/")[3] not in hstore, "filesystems=host: hello visible")

          with subtest("a System Bus Policy gets the filtering system-bus proxy"):
              SBIN = "/run/current-system/sw/bin/flatnix-vmtest-sysbus-check"
              SPROBE = "/run/current-system/sw/bin/flatnix-vmtest-sysbus-probe"
              _, sprof_path, _ = wrapper_script(SBIN)
              sprof = read_json(sprof_path)
              SAPP = sprof["appId"]
              check(sprof["permissions"]["systemBus"] == {"org.flatnix.SystemOk": "talk"},
                    f"systemBus {sprof['permissions']['systemBus']}")
              SYS = ("org.flatnix.SystemOk", "org.flatnix.SystemSecret", "org.freedesktop.systemd1", "org.freedesktop.login1")
              # host peers the policy does not reach, by unique name
              uniques = [system_unique_name(n) for n in SYS[1:]]
              uargs = " ".join(f"--system-unique {u}" for u in uniques)
              # control: on the host every one of them is listed and answers
              ctl = run_checker(CFG["rawChecker"], f"--system-bus {uargs}")
              sh(f"rm -f {HOME}/.flatnix-vmtest-written")
              for key in ("env", "path"):
                  hb = ctl["system_bus"][key]
                  if key == "env" and hb.get("status") == "no-address":
                      continue
                  check(hb.get("status") == "connected", f"host system bus ({key}): {hb}")
                  for n in SYS:
                      check(n in hb["list_names"], f"host system bus ({key}) lacks {n}: {hb['list_names']}")
                      check(hb["ping"][n]["ok"], f"host cannot Ping {n} ({key}): {hb['ping'][n]}")
                  for u in uniques:
                      check(hb["ping_unique"][u]["ok"], f"host cannot Ping {u} ({key}): {hb['ping_unique'][u]}")
              sres = run_checker(
                  SBIN,
                  f"--system-bus {uargs} --try-own org.mpris.MediaPlayer2.vmtestx --try-own org.mpris.MediaPlayer2.vmtesty",
              )
              sprobe = run_probe(SPROBE)
              # check_common_sandbox holds the system bus to the policy
              # (check_system_bus) and the session bus's RequestName to the
              # own= grant
              sinfo = check_common_sandbox(sres, sprobe, SAPP, sprof)
              check(sinfo.get("System Bus Policy") == {"org.flatnix.SystemOk": "talk"},
                    f"[System Bus Policy] {sinfo.get('System Bus Policy')}")
              rn = sres["request_name"]
              check(rn["org.mpris.MediaPlayer2.vmtestx"].get("ok") is True and rn["org.mpris.MediaPlayer2.vmtesty"].get("ok") is False,
                    f"own-name grant: {rn}")
              sb = sres["system_bus"]
              for key in ("env", "path"):
                  check(sb[key]["ping"]["org.flatnix.SystemOk"]["ok"], f"granted SystemOk unreachable ({key}): {sb[key]}")
                  machine.log(f"system bus ({key}) inside: {sb[key]['list_names']}; BecomeMonitor -> {sb[key]['become_monitor'].get('error')}")
              for sect in ("system", "system_default_path"):
                  d = sprobe["dbus"][sect]
                  check(d.get("status") == "connected", f"probe {sect}: {d.get('status')}")
                  check("org.flatnix.SystemSecret" not in d.get("names", []), f"probe {sect} lists SystemSecret")

          with subtest("pre-planted per-app runtime dir symlinks"):
              # Planting these needs write access to $XDG_RUNTIME_DIR/.flatpak,
              # i.e. code already running as the user on the host (sandboxes
              # cannot see it; the export guard refuses xdg-run/.flatpak).
              # Flatpak 1.18.6 follows such links (flatpak_instance_ensure_per_app_dir
              # / _tmp / _xdg_runtime_dir: glnx_shutil_mkdir_p_at + glnx_opendirat
              # with follow=TRUE, then --bind / --lock-file), and so does the
              # launcher (instance.rs ensure_per_app_*). Two outcomes pass:
              #   refused  (stricter than Flatpak): exit 126, ~/.ssh unchanged;
              #   followed (Flatpak-equivalent): the launcher and bwrap create
              #            only what Flatpak creates in that directory (the
              #            per-app dir members, runtime-dir member links and
              #            bind mount points, all empty) and change nothing
              #            that existed. Anything else fails.
              PBIN = "/run/current-system/sw/bin/flatnix-vmtest-persist-check"
              _, pprof_path, _ = wrapper_script(PBIN)
              PAPP = read_json(pprof_path)["appId"]
              alice(f"ln -sfn /nix {HOME}/vmlink")
              alice(f"ln -sfn {CFG['hmFile']} {HOME}/hmlink")
              pad = f"{RUNTIME}/.flatpak/{PAPP}"
              check(machine.execute(f"test -e {pad}")[0] != 0, f"{pad} exists before the first launch")
              # names Flatpak 1.18.6 creates in a per-app xdg-run (compare a real
              # $XDG_RUNTIME_DIR/.flatpak/<app>/xdg-run) and in the per-app dir
              xdg_run_members = re.compile(
                  r"(app|bus|doc|\.flatpak|flatpak-info|\.X11-unix|pulse|pipewire-\d+|p11-kit|dconf|at-spi|wayland-\d+)"
              )
              per_app_members = re.compile(r"(\.ref|tmp|xdg-run|dev-shm)")
              ssh_sum = sh(f"sha256sum {HOME}/.ssh/id_vmtest")
              for case, plant, members in (
                  ("tmp+xdg-run", f"mkdir -p {pad} && ln -s {HOME}/.ssh {pad}/tmp && ln -s {HOME}/.ssh {pad}/xdg-run", xdg_run_members),
                  ("per-app dir", f"mkdir -p {RUNTIME}/.flatpak && ln -s {HOME}/.ssh {pad}", per_app_members),
              ):
                  alice(plant)
                  before = set(sh(f"ls -A {HOME}/.ssh").split())
                  st, out = machine.execute(as_alice(checker_cmd(PBIN, "--quick") + " 2>/tmp/vmtest-pad.err"))
                  err = machine.execute("cat /tmp/vmtest-pad.err")[1][-800:]
                  machine.wait_until_succeeds(unlocked(f"{HOME}/.ssh/.ref", missing_ok=True), timeout=60)
                  after = set(sh(f"ls -A {HOME}/.ssh").split())
                  new = sorted(after - before)
                  machine.log(f"planted {case} symlink -> ~/.ssh: exit {st}, new entries in ~/.ssh {new}; stderr: {err}")
                  check(before <= after, f"{case}: entries of ~/.ssh removed: {sorted(before - after)}")
                  check(sh(f"sha256sum {HOME}/.ssh/id_vmtest") == ssh_sum, f"{case}: ~/.ssh/id_vmtest modified")
                  if st != 0:
                      check(st == 126, f"{case}: launcher failed with exit {st} (refusal must be 126): {err}")
                      check(new == [], f"{case}: refused, but created {new} in ~/.ssh")
                  else:
                      bad = [n for n in new if not members.fullmatch(n)]
                      check(not bad, f"{case}: launcher created non-Flatpak entries in ~/.ssh: {bad}")
                      # members are links, empty files, or dirs holding only such
                      # members (xdg-run/tmp below a followed per-app dir)
                      for n in new:
                          q = f"{HOME}/.ssh/{n}"
                          kind = sh(f"stat -c %F {q}").strip()
                          if kind == "regular empty file" or kind == "symbolic link":
                              continue
                          if kind == "regular file":
                              raise AssertionError(f"{case}: launcher wrote data into ~/.ssh/{n}")
                          check(kind == "directory", f"{case}: ~/.ssh/{n} is a {kind}")
                          data = sh(f"find {q} -mindepth 1 -type f -size +0 2>/dev/null | head -5").split()
                          check(data == [], f"{case}: data files below ~/.ssh/{n}: {data}")
                  # undo: remove what was created through the links, then the plant
                  for n in new:
                      sh(f"rm -rf {HOME}/.ssh/{shlex.quote(n)}")
                  sh(f"rm -rf {pad}")
              check(sorted(sh(f"ls -A {HOME}/.ssh").split()) == ["id_vmtest"], "~/.ssh not restored")

          with subtest("persist= and symlinked filesystem exports"):
              pres = run_checker(PBIN, f"--path {HOME}/.vmpersist --path {HOME}/vmlink --path {HOME}/hmlink --path /var/cache")
              pdir = f"{HOME}/.var/app/{PAPP}/.vmpersist"
              sh(f"test -d {pdir} && test ! -L {pdir}")
              check(pres["paths"][f"{HOME}/.vmpersist"]["exists"], "persist dir not mounted at ~/.vmpersist")
              pstore = pres["nix_store"]
              pallowed = {q.split("/")[3] for q in allowed_store_paths(read_json(pprof_path))}
              # ~/hmlink -> store file: readable through the recreated link,
              # and only its own (self-contained) store path is added
              hm = pres["paths"][f"{HOME}/hmlink"]
              check(hm["exists"] and hm.get("readable") and hm["realpath"] == CFG["hmFile"], f"~/hmlink: {hm}")
              pallowed.add(CFG["hmFile"].split("/")[3])
              check(isinstance(pstore, list) and not (set(pstore) - pallowed), "~/vmlink -> /nix re-exposed the store")
              check(not pres["paths"]["/nix/var"]["exists"], "~/vmlink -> /nix exposed /nix/var")

          with subtest("persist/cache symlink swap (CVE-2024-42472 class)"):
              # what a malicious app could do from inside: replace its own dirs
              # with symlinks to the user's secrets, then wait for a relaunch
              cdir = f"{HOME}/.var/app/{PAPP}/cache"
              alice(f"rm -rf {pdir} {cdir} && ln -s ../../../.ssh {pdir} && ln -s ../../../.ssh {cdir}")
              ssh_before = sh(f"ls -A {HOME}/.ssh")
              st, out = machine.execute(as_alice(
                  checker_cmd(PBIN, f"--path {HOME}/.vmpersist/id_vmtest --path /var/cache/id_vmtest") + " 2>/tmp/vmtest-swap.err"
              ))
              machine.log(f"relaunch after symlink swap: exit {st}; " + machine.execute("cat /tmp/vmtest-swap.err")[1][-1500:])
              if st == 0:
                  r = json.loads(out.strip().splitlines()[-1])
                  check(not r["paths"][f"{HOME}/.vmpersist/id_vmtest"]["exists"], "persist symlink followed: ~/.ssh exposed (CVE-2024-42472)")
                  check(not r["paths"]["/var/cache/id_vmtest"]["exists"], "cache symlink followed: ~/.ssh exposed at /var/cache")
                  check(not r["paths"][f"{HOME}/.ssh/id_vmtest"]["exists"], "~/.ssh exposed after the symlink swap")
              check(sh(f"ls -A {HOME}/.ssh") == ssh_before, "the launcher wrote into ~/.ssh through the swapped symlink")
              alice(f"rm -f {pdir} {cdir}")

          with subtest("a link below a writable grant is not followed"):
              # ~/.vmgrant:create and ~/.vmgrant/sub: the first launch makes the
              # parent; the app (here the test, as the same user) then puts a
              # link where the second grant is missing
              sub = f"{HOME}/.vmgrant/sub"
              probe = f"--path {HOME}/.vmgrant --path {HOME}/.ssh/id_vmtest --path {HOME}/secret.txt"
              r = run_checker(PBIN, probe)
              check(r["paths"][f"{HOME}/.vmgrant"]["exists"], "control: ~/.vmgrant not shared")
              sh(f"test ! -e {sub}")
              for target in (HOME, f"{HOME}/.ssh", "../.ssh"):
                  alice(f"ln -sfn {target} {sub}")
                  r = run_checker(PBIN, probe)
                  check(r["paths"][f"{HOME}/.vmgrant"]["exists"], f"{target}: ~/.vmgrant not shared")
                  for q in (f"{HOME}/.ssh/id_vmtest", f"{HOME}/secret.txt"):
                      check(not r["paths"][q]["exists"], f"link to {target} followed: {q} visible")
                  err = alice(checker_cmd(PBIN, probe) + " 2>&1 >/dev/null")
                  check("is a symbolic link in a place this app can write" in err, f"{target}: no warning: {err}")
              # the real directory is shared, from the fd the launcher checked
              alice(f"rm {sub} && mkdir {sub} && echo ok > {sub}/f")
              r = run_checker(PBIN, f"--path {sub}/f")
              check(r["paths"][f"{sub}/f"]["exists"], "~/.vmgrant/sub not shared")
              alice(f"rm -r {HOME}/.vmgrant")

          with subtest(f"D-Bus activation starts the sandboxed service ({CFG['dbusImplementation']})"):
              marker = f"{HOME}/.var/app/{APP}/data/activated.json"
              raw_marker = f"{HOME}/.local/share/activated.json"
              sh(f"rm -f {marker} {raw_marker}")
              # a variable in the activation environment must not reach the sandbox
              alice("systemctl --user set-environment VMTEST_LEAK=leaked")
              alice(f"{CFG['dbusUpdateEnv']} VMTEST_LEAK=leaked")
              act_names = alice(
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus "
                  "--method org.freedesktop.DBus.ListActivatableNames"
              )
              check(f"'{APP}'" in act_names, f"{APP} not activatable: {act_names}")
              alice(
                  f"{CFG['gdbus']} call --session --timeout 60 --dest {APP} --object-path / "
                  "--method org.freedesktop.DBus.Peer.Ping"
              )
              machine.wait_until_succeeds(f"test -s {marker} || test -s {raw_marker}", timeout=60)
              sh(f"test ! -e {raw_marker}")
              act = read_json(marker)
              check(act["flatpak_info"] is not None, "activated service runs without /.flatpak-info")
              ai = parse_keyfile(act["flatpak_info"])
              check(ai["Application"]["name"] == APP, f"activated service has app id {ai['Application'].get('name')}")
              check("VMTEST_LEAK" not in act["env"], "env leaked into the activated service")
              check("VMTEST_SANDBOX_INJECT" not in act["env"], "activation environment leaked into the activated service")
              check_activated_confinement(act, APP, prof)
              alice("systemctl --user unset-environment VMTEST_LEAK")
              alice(f"{CFG['dbusUpdateEnv']} VMTEST_LEAK=")

          with subtest("flatnix-migrate: a host config directory reaches the app"):
              migrate = "/run/current-system/sw/bin/flatnix-migrate"
              src = f"{HOME}/.config/vmtest-migrate"
              dst = f"{HOME}/.var/app/{APP}/config/vmtest-migrate"
              alice(f"mkdir -p {src}/sub && echo MIGRATED-CONFIG > {src}/sub/settings.ini"
                    f" && ln -s sub/settings.ini {src}/current")
              listed = alice(f"{migrate} --list")
              check(re.search(rf"^{re.escape(APP)} .*flatnix-vmtest-app", listed, re.M) is not None,
                    f"{APP} not in the app index:\n{listed}")
              # no terminal: the plan only
              plan = alice(f"{migrate} flatnix-vmtest-app {src} </dev/null")
              check(f"-> ~/.var/app/{APP}/config/vmtest-migrate" in plan, f"plan:\n{plan}")
              check("nothing copied" in plan, f"copied without being asked:\n{plan}")
              sh(f"test ! -e {dst}")
              alice(f"{migrate} --yes flatnix-vmtest-app {src}")
              check(sh(f"readlink {dst}/current").strip() == "sub/settings.ini", "link not copied as a link")
              res = run_checker(BIN, "--read-config vmtest-migrate/sub/settings.ini --read-config vmtest-migrate/current")
              reads = res["config_reads"]
              check(reads["vmtest-migrate/sub/settings.ini"] == "MIGRATED-CONFIG\n", f"the app reads {reads}")
              check(reads["vmtest-migrate/current"] == "MIGRATED-CONFIG\n", f"the app reads {reads}")
              check(res["env"].get("XDG_CONFIG_HOME") == f"{HOME}/.var/app/{APP}/config",
                    f"XDG_CONFIG_HOME={res['env'].get('XDG_CONFIG_HOME')}")
              # existing data is kept without --force, replaced with it
              alice(f"echo CHANGED > {src}/sub/settings.ini")
              status, out = machine.execute(as_alice(f"{migrate} --yes {APP} {src} 2>&1"))
              check(status == 1 and "EXISTS" in out, f"existing data replaced without --force ({status}):\n{out}")
              check(sh(f"cat {dst}/sub/settings.ini") == "MIGRATED-CONFIG\n", "app copy changed")
              alice(f"{migrate} --yes --force {APP} {src}")
              check(sh(f"cat {dst}/sub/settings.ini") == "CHANGED\n", "--force did not replace")
              sh(f"test -f {src}/sub/settings.ini && test -L {src}/current")

          with subtest("extraBinds of an environment.etc directory (links into the store)"):
              EBIN = "/run/current-system/sw/bin/flatnix-vmtest-etcbind-check"
              POL = "/etc/flatnix-vmtest-policies"
              # control: on the host the entries lead through /etc/static
              for f in ("policies.json", "sub/nested.conf"):
                  t = sh(f"readlink {POL}/{f}").strip()
                  check(t.startswith("/etc/static/"), f"host {POL}/{f} -> {t}, not through /etc/static")
              sh(f"test -f {POL}/local.conf && test ! -L {POL}/local.conf")
              _, eprof_path, _ = wrapper_script(EBIN)
              eres = run_checker(
                  EBIN,
                  f"--path {POL} --path {POL}/sub --path /etc/static --write {POL}/new "
                  f"{POL}/policies.json {POL}/sub/nested.conf {POL}/local.conf {CFG['etcBindExt']}",
              )
              ep = eres["paths"]
              check(ep[POL].get("entries") == ["local.conf", "policies.json", "sub"], f"{POL}: {ep[POL]}")
              check(ep[f"{POL}/sub"].get("entries") == ["nested.conf"], f"{POL}/sub: {ep[f'{POL}/sub']}")
              files = {f["arg"]: f for f in eres["files"]}
              machine.log(f"files read in the sandbox: {json.dumps(files, sort_keys=True)}")
              pol = files[f"{POL}/policies.json"]
              check("policy-marker" in pol.get("content", ""), f"{POL}/policies.json unreadable: {pol}")
              check(pol["realpath"] == CFG["etcBindPolicy"], f"{POL}/policies.json resolves to {pol['realpath']}")
              nested = files[f"{POL}/sub/nested.conf"]
              check(nested.get("content") == "nested-marker\n", f"{POL}/sub/nested.conf unreadable: {nested}")
              local = files[f"{POL}/local.conf"]
              check(local.get("content") == "local-marker\n", f"{POL}/local.conf unreadable: {local}")
              # the store path the policy names comes with its closure
              ext = files[CFG["etcBindExt"]]
              check(ext.get("content") == "extension-payload\n", f"store path named by the policy: {ext}")
              check(eres["writes"][f"{POL}/new"] != "OK", f"{POL} is writable: {eres['writes']}")
              # neither /etc/static nor the /etc tree's store path is bound,
              # only the closures of the link targets
              check(not ep["/etc/static"]["exists"], f"/etc/static visible: {ep['/etc/static']}")
              estore = eres["nix_store"]
              check(isinstance(estore, list), f"/nix/store unreadable: {estore}")
              etc_root = realpath_root("/etc/static")
              check(etc_root is not None and etc_root.split("/")[3] not in estore, "the /etc tree's store path is bound")
              eallowed = {q.split("/")[3] for q in allowed_store_paths(read_json(eprof_path))}
              for f in ("policies.json", "sub/nested.conf"):
                  root = realpath_root(f"{POL}/{f}")
                  assert root is not None
                  eallowed |= {q.split("/")[3] for q in sh(f"nix-store -qR {root}").split()}
              eextra = sorted(set(estore) - eallowed)
              check(not eextra, f"/nix/store entries outside the closures: {eextra[:20]}")

          with subtest("extraBinds whose store closure holds the system's package set"):
              SREF = "/etc/flatnix-vmtest-sysref"
              SWAPPS = "/run/flatnix-vmtest-sw-applications"
              sys_root = realpath_root("/run/current-system/sw")
              assert sys_root is not None
              ref_root = realpath_root(f"{SREF}/ref.conf")
              assert ref_root is not None
              # control: the entry's closure does hold the system's package set
              check(sys_root in sh(f"nix-store -qR {ref_root}").split(), f"{ref_root}: closure without {sys_root}")
              sres = run_checker(EBIN, f"--path {SREF} --path {SWAPPS} {SREF}/ref.conf")
              sp = sres["paths"]
              check(sp[SREF].get("entries") == ["ref.conf"], f"{SREF}: {sp[SREF]}")
              ref = {f["arg"]: f for f in sres["files"]}[f"{SREF}/ref.conf"]
              check("sysref-marker" not in ref.get("content", ""), f"{SREF}/ref.conf readable: {ref}")
              check(sp[SWAPPS]["exists"], f"{SWAPPS}: {sp[SWAPPS]}")
              sstore = sres["nix_store"]
              check(isinstance(sstore, list), f"/nix/store unreadable: {sstore}")
              for r in (sys_root, ref_root):
                  check(r.split("/")[3] not in sstore, f"{r} is bound")
              sextra = sorted(set(sstore) - eallowed)
              check(not sextra, f"/nix/store entries outside the closures: {sextra[:20]}")

          with subtest("read-write mounts through a store link count as writable"):
              oos, target, dest = f"{HOME}/vmoos-link", f"{HOME}/vmoos", "/run/flatnix-vmtest-oos"
              alice(f"mkdir -p {target}/sub && ln -s {CFG['outOfStoreLink']}/bind {oos}")
              probe = f"--path {target}/sub --path {HOME}/.ssh/id_vmtest --write {dest}/new"
              r = run_checker(EBIN, probe)
              check(r["writes"][f"{dest}/new"] == "OK", f"control: {dest} not writable: {r['writes']}")
              check(r["paths"][f"{target}/sub"]["exists"], f"control: {target}/sub not shared")
              alice(f"rmdir {target}/sub && ln -s {HOME}/.ssh {target}/sub")
              r = run_checker(EBIN, probe)
              check(not r["paths"][f"{HOME}/.ssh/id_vmtest"]["exists"], f"{target}/sub was followed")
              alice(f"rm -r {oos} {target}")
              # the same for an xdg grant
              oos, target = f"{HOME}/.config/vmoos", f"{HOME}/.config/vmoos-real"
              dest = f"{HOME}/.var/app/{read_json(eprof_path)['appId']}/config/vmoos"
              alice(f"mkdir -p {target}/sub && ln -s {CFG['outOfStoreLink']}/xdg {oos}")
              probe = f"--path {target}/sub --path {HOME}/.ssh/id_vmtest --write {dest}/new"
              r = run_checker(EBIN, probe)
              check(r["writes"][f"{dest}/new"] == "OK", f"control: {dest} not writable: {r['writes']}")
              check(r["paths"][f"{target}/sub"]["exists"], f"control: {target}/sub not shared")
              sh(f"test -e {target}/new")
              alice(f"rmdir {target}/sub && ln -s {HOME}/.ssh {target}/sub")
              r = run_checker(EBIN, probe)
              check(not r["paths"][f"{HOME}/.ssh/id_vmtest"]["exists"], f"{target}/sub was followed")
              alice(f"rm -r {oos} {target}")

          with subtest("startup cost (architecture 8.5)"):
              n = len(sh(f"cat {prof['storeClosure']}").split())
              t = sh(
                  f"{as_alice(BIN + ' --quick >/dev/null')} >/dev/null; s=$(date +%s%N); "
                  f"{as_alice(BIN + ' --quick >/dev/null')}; e=$(date +%s%N); echo $(( (e - s) / 1000000 ))"
              ).strip()
              machine.log(f"startup cost: {t} ms for a {n}-path group closure (second run, runuser overhead included)")
              check(int(t) < 20000, f"startup took {t} ms")
    '';
}
