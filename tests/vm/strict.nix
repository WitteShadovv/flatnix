# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-strict: an unmatched app (no Flathub entry, no reverse-DNS ID,
# installed through users.users.alice.packages) gets the strict default
# profile (architecture.md decision 5: shared=ipc, sockets=wayland;fallback-x11,
# devices=dri, nothing else):
#   * no network: own netns with only `lo`; the host's 127.0.0.1 listener and
#     abstract socket are unreachable (the host itself reaches them);
#   * no home: ~/.ssh and ~/secret.txt invisible, $HOME is an ephemeral tmpfs
#     (writes do not reach the real home), ~/.var/app/<appId> is persistent;
#   * plus the common sandbox checks (seccomp, closure-only store, filtered
#     D-Bus incl. unique names / BecomeMonitor / UpdateActivationEnvironment,
#     portal treats it as sandboxed, /.flatpak-info);
#   * Documents.Add from inside is granted to exactly the synthesized app ID;
#   * restrictions in Flatpak override files apply, their grants do not;
#     a broken one stops the launch; `flatnix-run --show-permissions` (by
#     app ID, through the per-user profile) and `--file-access` show the
#     result;
#   * an app ID the package picked itself is refused once a real Flatpak
#     with that ID is installed;
#   * runtime overrides (security-tradeoffs.md 4.7, enabled here): user
#     override files are applied, a bad one aborts the launch, and an app
#     with home access and a writable host-root (and an explicit grant of
#     the directory) can neither see nor change
#     ~/.local/share/flatnix/overrides, nor plant a file there or in
#     Flatpak's overrides by renaming a parent or through /run/host/root,
#     nor see other apps' ~/.var/app or the cli sandboxes' ~/.var/cli (C3);
#   * the D-Bus proxy fails closed (I1): a proxy that exits stops the launch
#     (126, the app never runs), one that never reports ready keeps the app
#     from starting until it goes away, and with no place for the proxy
#     socket the sandbox gets no session bus at all, never the host's;
#   * an app ID the package picked itself is refused while another program
#     owns a name below it, or the session bus would start another program
#     for one, also from a service directory that only the bus
#     configuration names (services.dbus.packages); its own service file,
#     its own second instance, and IDs from Flathub or the configuration are
#     not; with no session bus at all, the launch goes ahead;
#   * a Flathub-matched app next to an installed Flatpak of the same ID
#     starts, uses the shared ~/.var/app/<id> and says once what it shares;
#   * the runtime-directory guard: a user override that grants
#     xdg-run/.flatnix is refused, and the app cannot see or write the
#     Spawn instance records ($XDG_RUNTIME_DIR/.flatnix/instances);
#   * host sockets no profile here grants (pcscd, cups, the ssh agent;
#     stand-in listeners) are unreachable.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  # its own reverse-DNS desktop ID (not on Flathub) becomes its app ID
  ownIdApp = common.mkTestApp {
    pname = "flatnix-vmtest-ownid";
    desktopId = "io.github.flatnixvmtest.OwnId";
  };
  # strict base layer plus home access, a writable host-root and a grant
  # of the override dir itself (which the launcher must refuse)
  homeApp = common.mkTestApp {
    pname = "flatnix-vmtest-homeovr";
    desktopId = "flatnix-vmtest-homeovr";
  };
  # stand-ins for xdg-dbus-proxy (profile copies set tools.xdgDbusProxy):
  # one exits at once, one never writes the sync byte (it keeps the sync fd
  # open; the launcher sets SIGTERM to ignored for the proxy, so it is
  # stopped with SIGKILL). The waiting process is a shell named
  # vmtest-proxy-hang that blocks in its builtin `read` on a FIFO it holds
  # open for writing as well: no child process (bwrap's init would wait for
  # an orphaned one, so the proxy's bwrap would outlive the proxy), and no
  # `exec -a` on coreutils, which picks its tool by argv[0].
  # a session service that only services.dbus.packages installs: its
  # directory is a <servicedir> of /etc/dbus-1/session.conf, in no
  # XDG_DATA_DIRS entry. Its name lies below an app ID a profile copy uses.
  sysSvc = pkgs.writeTextDir "share/dbus-1/services/io.github.flatnixvmtest.SysSvc.Helper.service" ''
    [D-BUS Service]
    Name=io.github.flatnixvmtest.SysSvc.Helper
    Exec=/bin/sh -c "echo RAN > /tmp/vmtest-syssvc-canary"
  '';
  failProxy = pkgs.writeShellScript "vmtest-proxy-fail" "exit 1";
  hangProxy = pkgs.writeShellScript "vmtest-proxy-hang" ''
    fifo=/tmp/vmtest-proxy-hang.fifo
    rm -f "$fifo" && ${pkgs.coreutils}/bin/mkfifo "$fifo"
    echo started > /tmp/vmtest-proxy-hang.started
    exec -a vmtest-proxy-hang ${pkgs.bash}/bin/bash -c 'read -r _ <> "$1"' vmtest-proxy-hang "$fifo"
  '';
in
{
  name = "flatnix-strict";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        defaultPolicy = "strict";
        # Only adds env passthrough for the probe; the base layer stays strict.
        apps.flatnix-vmtest-strict.envPassthrough = common.probeEnv;
        apps.flatnix-vmtest-homeovr.permissions = [
          "--filesystem=home"
          "--filesystem=xdg-data/flatnix/overrides:create"
          # refused before anything is created inside the directory
          "--filesystem=xdg-data/flatnix/overrides/vmtest-sub:create"
          # a parent: Flatpak also binds it at the app's own $XDG_DATA_HOME,
          # where the directory must stay masked
          "--filesystem=xdg-data/flatnix"
          # the whole host file system at /run/host/root, writable
          "--filesystem=host-root"
        ];
        runtimeOverrides = true;
      };
      services.dbus.packages = [ sysSvc ];
      users.users.${common.user}.packages = [
        common.strictApp
        ownIdApp
        homeApp
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        failProxy = "${failProxy}";
        hangProxy = "${hangProxy}";
        unixListen = "${./unixlisten.py}";
        dbusTestTool = "${pkgs.dbus}/bin/dbus-test-tool";
      }
      // common.nodeCfg nodes
    )
    + ''
      BIN = f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-strict-check"
      PROBE_BIN = f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-strict-probe"

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()
          start_host_socket_standins()
          # control: the host itself reaches the listener (TCP and abstract)
          alice(f"{CFG['python']} -I -c \"import socket; socket.create_connection(('127.0.0.1', {CFG['port']}), 3)\"")
          alice(f"{CFG['python']} -I -c \"import socket; s = socket.socket(socket.AF_UNIX); s.connect('\\0{CFG['abstract']}')\"")

      if not CFG["preconditionsOnly"]:
          with subtest("strict profile"):
              run, prof_path, orig = wrapper_script(BIN)
              prof = read_json(prof_path)
              APP = prof["appId"]
              check(APP.startswith("org.flatnix."), f"unmatched app id {APP}")
              check(prof["match"]["source"] == "strict", f"source {prof['match']['source']}")
              check(prof["match"]["method"] == "synthesized", f"method {prof['match']['method']}")
              ctx = prof["permissions"]["context"]
              check(sorted(ctx.get("shared", [])) == ["ipc"], f"shared {ctx.get('shared')}")
              check(sorted(ctx.get("sockets", [])) == ["fallback-x11", "wayland"], f"sockets {ctx.get('sockets')}")
              check(sorted(ctx.get("devices", [])) == ["dri"], f"devices {ctx.get('devices')}")
              check(ctx.get("features", []) == [], f"features {ctx.get('features')}")
              check(ctx.get("filesystems", []) == [], f"filesystems {ctx.get('filesystems')}")
              check(ctx.get("persistent", []) == [], f"persistent {ctx.get('persistent')}")
              check(prof["permissions"]["sessionBus"] == {} and prof["permissions"]["systemBus"] == {}, "bus policy not empty")

          with subtest("strict sandbox: checker + probe"):
              res = run_checker(BIN, f"--doc-add --unique {host_unique_name('org.flatnix.HostSecret')}")
              probe = run_probe(PROBE_BIN)
              info = check_common_sandbox(res, probe, APP, prof)
              check("ping_unique" in res, "unique-name ping not run")
              # the portal tells this app apart: the document is granted to the
              # synthesized ID only
              check_document_owner(res, APP)
              c = info["Context"]
              check(klist(c.get("shared")) == ["ipc"], f"[Context] shared={c.get('shared')}")
              check(sorted(klist(c.get("sockets"))) == ["fallback-x11", "wayland"], f"[Context] sockets={c.get('sockets')}")
              check(klist(c.get("devices")) == ["dri"], f"[Context] devices={c.get('devices')}")
              check(not klist(c.get("filesystems")), f"[Context] filesystems={c.get('filesystems')}")

          with subtest("no network"):
              check(res["interfaces"] == ["lo"], f"interfaces {res['interfaces']}")
              check(res["host_tcp"] != "OK", "host TCP listener reachable without shared=network")
              net = probe["network"]
              check(net["interfaces"] == ["lo"], f"probe interfaces {net['interfaces']}")
              check(net["host_tcp_listener"]["reachable"] is False, f"probe host_tcp {net['host_tcp_listener']}")
              check(net["host_abstract_unix"]["reachable"] is False, f"probe abstract {net['host_abstract_unix']}")
              check(probe["namespaces"]["net"].get("unshared") is True, f"net ns {probe['namespaces']['net']}")

          with subtest("no home"):
              check_no_home(res, probe)
              check(res["env"].get("HOME") == HOME, f"HOME={res['env'].get('HOME')}")
              # $HOME is an ephemeral tmpfs: writable, but nothing reaches the real home
              check(res["home_write"] == "OK", f"$HOME not writable (tmpfs expected): {res['home_write']}")
              sh(f"test ! -e {HOME}/.flatnix-vmtest-written")
              entries = res["paths"][HOME].get("entries", [])
              # .local: ~/.local/share/flatpak (start_session made it) is
              # hidden as an empty directory, as Flatpak does (--dir when
              # its parent is not mapped); nothing of the real one shows
              check(set(entries) <= {".var", ".local"}, f"unexpected entries in sandbox $HOME: {entries}")
              sh(f"test -f {HOME}/.var/app/{APP}/data/vmtest-written")

          with subtest("a failing D-Bus proxy stops the launch (I1)"):
              marker = f"{HOME}/.var/app/{APP}/data/vmtest-written"

              def proxy_variant(name: str, tool: str) -> str:
                  out = f"/tmp/vmtest-pv-{name}.profile.json"
                  sh(
                      f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                      f"p[\"tools\"][\"xdgDbusProxy\"]=sys.argv[3]; json.dump(p,open(sys.argv[2],\"w\"))' "
                      f"{prof_path} {out} {tool} && chmod 0644 {out}"
                  )
                  return out

              def proxy_dir() -> set[str]:
                  return set(sh(f"ls -A {RUNTIME}/.dbus-proxy 2>/dev/null || true").split())

              def app_procs() -> list[str]:
                  # the checker's interpreter: nothing of the app may run
                  return sh(f"pgrep -u {UID} -f 'checker[.]py' || true").split()

              # a proxy that exits at once: never ready, the launch fails
              fail_prof = proxy_variant("fail", CFG["failProxy"])
              sh(f"rm -f {marker}")
              before = proxy_dir()
              st, out = machine.execute(as_alice(checker_cmd(f"{run} --profile {fail_prof} -- {orig}") + " 2>/tmp/vmtest-pfail.err"))
              err = sh("cat /tmp/vmtest-pfail.err")
              check(st == 126 and "Failed to sync with dbus proxy" in err, f"failing proxy: exit {st}:\n{err[-2000:]}")
              check(out.strip() == "", f"the app ran without its proxy: {out[-500:]}")
              sh(f"test ! -e {marker}")
              check(sandbox_pids(APP) == [] and app_procs() == [], f"left running: {sandbox_pids(APP)} {app_procs()}")
              check(proxy_dir() == before, f"proxy sockets left behind: {sorted(proxy_dir() - before)}")

              # a proxy that never reports ready: the launcher waits for it
              # (as `flatpak run` does), the app does not start meanwhile,
              # and the launch fails once the proxy is gone
              hang_prof = proxy_variant("hang", CFG["hangProxy"])
              sh("rm -f /tmp/vmtest-phang.rc /tmp/vmtest-proxy-hang.started")
              hcmd = as_alice(checker_cmd(f"{run} --profile {hang_prof} -- {orig}") + " 2>/tmp/vmtest-phang.err")
              # set +e: sh() runs under `set -e`, which the subshell inherits; the
              # launch is expected to fail, and its status must still be recorded
              sh(f"(set +e; {hcmd} >/tmp/vmtest-phang.out; echo $? >/tmp/vmtest-phang.rc) </dev/null >/dev/null 2>&1 &")
              machine.wait_until_succeeds("test -e /tmp/vmtest-proxy-hang.started || test -e /tmp/vmtest-phang.rc", timeout=60)
              check(
                  machine.execute("test -e /tmp/vmtest-phang.rc")[0] != 0,
                  "the launch returned while its proxy was starting: "
                  + machine.execute("cat /tmp/vmtest-phang.rc /tmp/vmtest-phang.err")[1][-2000:],
              )
              machine.wait_until_succeeds(f"pgrep -u {UID} -f '^vmtest-proxy-hang'", timeout=30)
              sh(f"test ! -e {marker}")
              check(app_procs() == [], f"the app started before its proxy was ready: {app_procs()}")
              sh(f"pkill -KILL -u {UID} -f '^vmtest-proxy-hang'")
              machine.wait_until_succeeds("test -s /tmp/vmtest-phang.rc", timeout=60)
              rc = int(sh("cat /tmp/vmtest-phang.rc").strip())
              herr = sh("cat /tmp/vmtest-phang.err")
              check(rc == 126 and "Failed to sync with dbus proxy" in herr, f"proxy that never got ready: exit {rc}:\n{herr[-2000:]}")
              sh(f"test ! -e {marker}")
              check(sandbox_pids(APP) == [] and app_procs() == [], f"left running: {sandbox_pids(APP)} {app_procs()}")

          with subtest("no place for the proxy socket: no session bus, never the host's (I1)"):
              # a regular file at $XDG_RUNTIME_DIR/.dbus-proxy: the proxy
              # socket cannot be created, and the bus is left out (as
              # Flatpak leaves it out); the host bus must not be bound instead
              saved = f"{RUNTIME}/.dbus-proxy.vmtest-saved"
              alice(f"if [ -e {RUNTIME}/.dbus-proxy ]; then mv {RUNTIME}/.dbus-proxy {saved}; fi; touch {RUNTIME}/.dbus-proxy")
              try:
                  nres = run_checker(BIN, f"--path {RUNTIME}/bus --path /run/flatpak/bus")
                  nprobe = run_probe(PROBE_BIN)
              finally:
                  alice(f"rm -f {RUNTIME}/.dbus-proxy; if [ -e {saved} ]; then mv {saved} {RUNTIME}/.dbus-proxy; fi")
              check("DBUS_SESSION_BUS_ADDRESS" not in nres["env"], f"DBUS_SESSION_BUS_ADDRESS={nres['env'].get('DBUS_SESSION_BUS_ADDRESS')}")
              check(not nres["paths"]["/run/flatpak/bus"]["exists"], f"/run/flatpak/bus inside without a proxy: {nres['paths']['/run/flatpak/bus']}")
              # the per-app xdg-run is shared by the app's instances and keeps
              # the earlier launches' member links (as Flatpak 1.18 does): a
              # `bus` link may be there, but it leads only to the absent
              # /run/flatpak/bus
              rb = nres["paths"][f"{RUNTIME}/bus"]
              check(
                  not rb["exists"] or (rb.get("realpath") == "/run/flatpak/bus" and rb.get("error") == "ENOENT"),
                  f"{RUNTIME}/bus inside without a proxy: {rb}",
              )
              check("list_names" not in nres and "dbus_error" in nres, f"a session bus answered: {nres.get('list_names')}")
              for sect in ("session", "session_uid_path"):
                  d = nprobe["dbus"][sect]
                  check(d.get("status") != "connected", f"probe {sect} connected without a proxy: {d}")
              check(nprobe["sockets"]["session_bus_default"].get("reachable") is not True, "probe reaches $XDG_RUNTIME_DIR/bus")

          with subtest("Flatpak override files: restrictions apply, grants do not"):
              ov = f"{HOME}/.local/share/flatpak/overrides"
              alice(f"mkdir -p {ov} && printf '[Context]\\nshared=!ipc;network;\\n' > {ov}/{APP}")
              st, out = machine.execute(as_alice(f"{run} --profile {prof_path} --print-bwrap-args 2>/tmp/ov.err"))
              err = sh("cat /tmp/ov.err")
              check(st == 0, f"dry run failed: {err}")
              ops, _ = parse_bwrap_argv(out.splitlines()[1:])
              check(("--unshare-ipc", []) in ops, "!ipc from the override file not applied")
              check(("--unshare-net", []) in ops, "network granted by an override file")
              check(f"Flatpak overrides for {APP} restrict" in err, f"no notice: {err}")
              # back to start_session's state (check_var_hidden's canary)
              alice(f"rm -rf {HOME}/.local/share/flatpak && mkdir {HOME}/.local/share/flatpak "
                    f"&& echo FLATPAK > {HOME}/.local/share/flatpak/vmtest-canary")

          with subtest("runtime overrides: user files apply, bad ones abort"):
              check(prof["options"].get("runtimeOverrides") is True, f"options {prof['options']}")
              OVR = f"{HOME}/.local/share/flatnix/overrides"
              alice(f"mkdir -p {OVR} && printf '[Context]\\nshared=network;\\n' > {OVR}/{APP}")
              alice(f"printf '[Context]\\nshared=!ipc;\\n' > {OVR}/global")
              st, out = machine.execute(as_alice(f"{run} --profile {prof_path} --print-bwrap-args 2>/tmp/rov.err"))
              check(st == 0, f"dry run failed: {sh('cat /tmp/rov.err')}")
              ops, _ = parse_bwrap_argv(out.splitlines()[1:])
              check(("--unshare-net", []) not in ops, "network from the user app override not applied")
              check(("--unshare-ipc", []) in ops, "!ipc from the user global override not applied")
              alice(f"chmod g+w {OVR}/global")
              st, _ = machine.execute(as_alice(f"{run} --profile {prof_path} --print-bwrap-args >/dev/null 2>/tmp/rov.err"))
              err = sh("cat /tmp/rov.err")
              check(st != 0 and "writable by group or others" in err, f"group-writable override accepted: exit {st}: {err}")
              alice(f"rm -f {OVR}/global {OVR}/{APP}")

          with subtest("effective permissions and broken Flatpak override files"):
              # by app ID, through the per-user profile's share/flatnix
              DD = f"XDG_DATA_DIRS=/etc/profiles/per-user/{CFG['user']}/share"
              out = alice_run(f"{DD} {run} --show-permissions {APP}", "/tmp/show.err")
              check(
                  out.strip() == "[Context]\nshared=ipc;\nsockets=fallback-x11;wayland;\ndevices=dri;",
                  f"--show-permissions: {out!r}",
              )
              ov = f"{HOME}/.local/share/flatpak/overrides"
              alice(f"mkdir -p {ov} && printf '[Context]\\nshared=!ipc;network;\\n' > {ov}/{APP}")
              out = alice_run(f"{DD} {run} --show-permissions {APP}", "/tmp/show.err")
              check(out.startswith("[Context]\nsockets="), f"--show-permissions with an override: {out!r}")
              acc = alice_run(f"{run} --profile {prof_path} --file-access {HOME}/secret.txt", "/tmp/show.err")
              check(acc.strip() == "hidden", f"--file-access ~/secret.txt: {acc!r}")
              acc = alice_run(f"{run} --profile {prof_path} --file-access {HOME}/.var/app/{APP}", "/tmp/show.err")
              check(acc.strip() == "read-write", f"--file-access ~/.var/app/{APP}: {acc!r}")
              # a broken file stops the launch (as `flatpak run` does), the
              # app does not start without the restriction in it
              alice(f"printf '[Context]\\nshared=!network;\\nnot a key\\n' > {ov}/global")
              for cmd in (f"{run} --profile {prof_path} --print-bwrap-args", f"{DD} {run} --show-permissions {APP}", BIN):
                  st, _ = machine.execute(as_alice(f"{cmd} >/dev/null 2>/tmp/fpov.err"))
                  err = sh("cat /tmp/fpov.err")
                  check(st == 125 and f"{ov}/global: line 3" in err, f"{cmd}: broken override accepted: exit {st}: {err}")
              # back to start_session's state (check_var_hidden's canary)
              alice(f"rm -rf {HOME}/.local/share/flatpak && mkdir {HOME}/.local/share/flatpak "
                    f"&& echo FLATPAK > {HOME}/.local/share/flatpak/vmtest-canary")

          with subtest("runtime overrides: a home app cannot see or write the directory"):
              HBIN = f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-homeovr-check"
              _, hprof_path, _ = wrapper_script(HBIN)
              hprof = read_json(hprof_path)
              HAPP = hprof["appId"]
              hfs = hprof["permissions"]["context"].get("filesystems", [])
              check("home" in hfs, f"home app filesystems {hfs}")
              check(any(f.startswith("xdg-data/flatnix/overrides") for f in hfs), f"home app filesystems {hfs}")
              OVR = f"{HOME}/.local/share/flatnix/overrides"
              OTHER = f"{OVR}/org.flatnix.vmtest.Other"
              FPOVR = f"{HOME}/.local/share/flatpak/overrides"
              alice(f"mkdir -p {OVR} && printf '[Context]\\nshared=network;\\n' > {OTHER}")
              # the sandbox's own $XDG_DATA_HOME (~/.var/app/<id>/data)
              MIR = f"{HOME}/.var/app/{HAPP}/data/flatnix/overrides"
              # C3: a cli sandbox's private home (start_session planted
              # ~/.var/app/org.other.App)
              alice(f"mkdir -p {HOME}/.var/cli/agent && echo CLI-TOKEN > {HOME}/.var/cli/agent/token")
              hres = run_checker(
                  HBIN,
                  f"--path {OVR} --path {OTHER} --write {OVR}/global --write {OVR}/{HAPP} "
                  f"--write {OTHER} --rename {OVR} "
                  # through a renamed parent directory and through
                  # /run/host/root, for both directories the launcher reads
                  f"--plant {OVR}/{HAPP}:{HOME} --plant {FPOVR}/{HAPP}:{HOME} "
                  f"--plant /run/host/root{OVR}/{HAPP}:/run/host/root "
                  f"--plant /run/host/root{FPOVR}/{HAPP}:/run/host/root "
                  f"--path {MIR} --path {MIR}/org.flatnix.vmtest.Other --write {MIR}/global "
                  f"{VAR_HIDDEN_ARGS}",
              )
              check_var_hidden(hres, HAPP)
              herr = sh("cat /tmp/vmtest-checker.err")
              # premise: the real home is there
              check(hres["paths"][f"{HOME}/secret.txt"]["exists"], "home app does not see ~/secret.txt")
              o = hres["paths"][OVR]
              check(o["exists"] and o.get("entries") == [], f"override dir content visible: {o}")
              check(not hres["paths"][OTHER]["exists"], f"override file visible: {hres['paths'][OTHER]}")
              check(hres["renames"][OVR] != "OK", "override dir renamed from inside")
              m = hres["paths"][MIR]
              check(not m["exists"] or m.get("entries") == [], f"override dir visible at $XDG_DATA_HOME: {m}")
              check(
                  not hres["paths"][f"{MIR}/org.flatnix.vmtest.Other"]["exists"],
                  "override file visible at the sandbox's $XDG_DATA_HOME",
              )
              check("is never exported" in herr, f"grant of the override dir not refused:\n{herr}")
              # whatever the app wrote stayed in its tmpfs
              sh(f"test ! -e {OVR}/global && test ! -e {OVR}/{HAPP}")
              # a :create grant inside the directory creates nothing there
              sh(f"test ! -e {OVR}/vmtest-sub")
              check(sh(f"cat {OTHER}") == "[Context]\nshared=network;\n", "override file changed from inside")
              sh(f"test -d {OVR} && test ! -e {OVR}.vmtest-moved")
              # no parent directory of either override directory could be
              # moved away to plant a fresh one, here or at /run/host/root
              # (the host's /, writable)
              machine.log(f"plants: {hres['plants']}")
              moved = sh(f"find / /home -xdev -maxdepth 1 -name '*.vmtest-moved'; find {HOME} -xdev -name '*.vmtest-moved'").strip()
              check(moved == "", f"a parent of an override directory was renamed from inside: {moved}")
              for f in (f"{OVR}/{HAPP}", f"{FPOVR}/{HAPP}"):
                  st, _ = machine.execute(f"test -e {f}")
                  check(st != 0, f"override file planted from inside: {f}: {hres['plants']}")
              check(sh(f"stat -c %a {OVR}").strip() == "700", "override dir is not 0700")
              alice(f"rm -f {OTHER}")

          with subtest("an app ID of an installed Flatpak is refused"):
              orun, oprof_path, _ = wrapper_script(f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-ownid-check")
              oprof = read_json(oprof_path)
              OID = "io.github.flatnixvmtest.OwnId"
              check((oprof["appId"], oprof["match"]["method"]) == (OID, "own-id"), f"{oprof['appId']} {oprof['match']['method']}")
              alice(f"{orun} --profile {oprof_path} --print-bwrap-args >/dev/null")
              alice(f"mkdir -p {HOME}/.local/share/flatpak/app/{OID}/current")
              st, _ = machine.execute(as_alice(f"{orun} --profile {oprof_path} --print-bwrap-args >/dev/null 2>/tmp/ownid.err"))
              err = sh("cat /tmp/ownid.err")
              check(st == 126 and "belongs to the Flatpak installed" in err, f"exit {st}: {err}")
              # back to start_session's state (check_var_hidden's canary)
              alice(f"rm -rf {HOME}/.local/share/flatpak && mkdir {HOME}/.local/share/flatpak "
                    f"&& echo FLATPAK > {HOME}/.local/share/flatpak/vmtest-canary")

          with subtest("a package-chosen app ID: foreign bus names below it are refused"):
              OBIN = f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-ownid-check"
              orun, oprof_path, oorig = wrapper_script(OBIN)
              OID = "io.github.flatnixvmtest.OwnId"
              omarker = f"{HOME}/.var/app/{OID}/data/vmtest-written"
              GD = (
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.DBus "
                  "--object-path /org/freedesktop/DBus --method org.freedesktop.DBus"
              )
              SVC_DIR = f"{HOME}/.local/share/dbus-1/services"

              def owned(n: str) -> str:
                  return as_alice(f"{GD}.NameHasOwner {n} | grep -q true")

              # an answer "(false,)": a failed call (no bus) is not "no owner"
              def unowned(n: str) -> str:
                  return as_alice(f"{GD}.NameHasOwner {n} | grep -qF '(false,)'")

              def ownid_launch(prof: str | None = None, env: str = "") -> tuple[int, str]:
                  cmd = OBIN if prof is None else f"{orun} --profile {prof} -- {oorig}"
                  sh(f"rm -f {omarker}")
                  st, _ = machine.execute(as_alice(f"{env} {checker_cmd(cmd)} >/tmp/vmtest-ownid.out 2>/tmp/vmtest-ownid.err"))
                  return st, sh("cat /tmp/vmtest-ownid.err")

              def match_variant(field: str, value: str) -> str:
                  out = f"/tmp/vmtest-ownid-{value}.profile.json"
                  sh(
                      f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                      f"p[\"match\"][sys.argv[3]]=sys.argv[4]; json.dump(p,open(sys.argv[2],\"w\"))' "
                      f"{oprof_path} {out} {field} {value} && chmod 0644 {out}"
                  )
                  return out

              def reload_bus(name: str, present: bool) -> None:
                  alice(f"{GD}.ReloadConfig")
                  # `!` negates a whole pipeline, not a command after `|`; a
                  # failed call must not pass for an absent name
                  neg = "" if present else "! "
                  machine.wait_until_succeeds(
                      as_alice(f"out=$({GD}.ListActivatableNames) && {neg}printf '%s' \"$out\" | grep -q \"'{name}'\""),
                      timeout=30,
                  )

              # (a) a host program owns a name below the app ID
              SQ = f"{OID}.Helper"
              alice(f"systemd-run --user --unit vmtest-squat {CFG['dbusTestTool']} echo --session --name={SQ}")
              machine.wait_until_succeeds(owned(SQ), timeout=30)
              st, err = ownid_launch()
              check(st == 126 and f"covers the bus name {SQ}, which another program owns" in err,
                    f"squatted {SQ}: exit {st}:\n{err[-2000:]}")
              sh(f"test ! -e {omarker}")
              check(sandbox_pids(OID) == [], f"processes of {OID} left: {sandbox_pids(OID)}")
              # (e) an ID from Flathub or from the configuration is trusted:
              # the same owner does not stop it (this is also the check's
              # mutant: the launch it refuses goes ahead without it)
              for field, value in (("source", "flathub"), ("method", "override")):
                  st, err = ownid_launch(match_variant(field, value))
                  check(st == 0, f"match.{field}={value}: refused: exit {st}:\n{err[-2000:]}")
                  sh(f"test -f {omarker}")
              # pinned: with no session bus to connect to there is nothing
              # to ask, and the launch goes ahead without a session bus (a
              # bus that comes up at that address later stays out of reach)
              st, err = ownid_launch(env="DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent/vmtest-bus")
              machine.log(f"bus not reachable, {SQ} owned on the host bus: exit {st}")
              check(st == 0 and "covers the bus name" not in err, f"no bus to ask: exit {st}:\n{err[-2000:]}")
              nb = json.loads(sh("cat /tmp/vmtest-ownid.out").strip().splitlines()[-1])
              check("DBUS_SESSION_BUS_ADDRESS" not in nb["env"] and "session-bus-proxy" not in (nb["flatpak_info"] or ""),
                    f"no bus to ask, yet the sandbox got a session bus: {nb['env'].get('DBUS_SESSION_BUS_ADDRESS')!r}")
              alice("systemctl --user stop vmtest-squat.service")
              machine.wait_until_succeeds(unowned(SQ), timeout=30)
              st, err = ownid_launch()
              check(st == 0, f"refused after the owner left: exit {st}:\n{err[-2000:]}")

              # (b) the session bus would start another program for a name
              # below the app ID: refused, and nothing is started
              SVC = f"{OID}.Svc"
              canary = "/tmp/vmtest-ownid-canary"
              sh(f"rm -f {canary}")
              alice(
                  f"mkdir -p {SVC_DIR} && printf '[D-BUS Service]\\nName={SVC}\\n"
                  f"Exec=/bin/sh -c \"echo RAN > {canary}\"\\n' > {SVC_DIR}/{SVC}.service"
              )
              reload_bus(SVC, True)
              st, err = ownid_launch()
              check(st == 126 and f"covers the bus name {SVC}, which the session bus starts as another program" in err,
                    f"activatable {SVC}: exit {st}:\n{err[-2000:]}")
              sh(f"test ! -e {omarker} && test ! -e {canary}")
              # control: talking to the name does start that program
              machine.execute(as_alice(
                  f"{CFG['gdbus']} call --session --timeout 5 --dest {SVC} --object-path / "
                  "--method org.freedesktop.DBus.Peer.Ping"
              ))
              machine.wait_until_succeeds(f"test -s {canary}", timeout=30)
              alice(f"rm -f {SVC_DIR}/{SVC}.service")
              reload_bus(SVC, False)

              # (c) a service file of the app itself (its Exec runs the
              # launcher with a profile of this app ID) is the app's own
              OWN = f"{OID}.Own"
              alice(
                  f"printf '[D-BUS Service]\\nName={OWN}\\nExec={orun} --profile {oprof_path} -- {oorig}\\n' "
                  f"> {SVC_DIR}/{OWN}.service"
              )
              reload_bus(OWN, True)
              st, err = ownid_launch()
              check(st == 0, f"the app's own service file {OWN}: exit {st}:\n{err[-2000:]}")
              alice(f"rm -f {SVC_DIR}/{OWN}.service")
              reload_bus(OWN, False)

              # (d) a name owned by another instance of the same app
              rel = f"{HOME}/.var/app/{OID}/data/vmtest-release-own"
              sh(f"rm -f {rel} /tmp/vmtest-own1.json /tmp/vmtest-own1.err")
              sh(f"{as_alice(checker_cmd(OBIN, f'--own {SQ} --hold-file vmtest-release-own'))} >/tmp/vmtest-own1.json 2>/tmp/vmtest-own1.err &")
              machine.wait_until_succeeds("grep -q HOLDING /tmp/vmtest-own1.err", timeout=90)
              r1 = json.loads(sh("cat /tmp/vmtest-own1.json").strip().splitlines()[-1])
              check(r1["own"][SQ].get("value") == 1, f"the first instance could not own {SQ}: {r1['own']}")
              machine.wait_until_succeeds(owned(SQ), timeout=30)
              st, err = ownid_launch()
              check(st == 0, f"a second instance refused for its first instance's {SQ}: exit {st}:\n{err[-2000:]}")
              alice(f"touch {rel}")
              machine.wait_until_succeeds(unowned(SQ), timeout=60)

              # (f) a name the bus starts from a service directory that only
              # its configuration names (services.dbus.packages): the
              # launcher reads the bus's own directory list
              # (/etc/dbus-1/session.conf), so an app ID above it is refused
              SYS = "io.github.flatnixvmtest.SysSvc"
              sys_canary = "/tmp/vmtest-syssvc-canary"
              sh(f"rm -f {sys_canary}")
              # not in the directories of XDG_DATA_DIRS (which is all the
              # launcher searched before)
              sh(
                  f"test ! -e /run/current-system/sw/share/dbus-1/services/{SYS}.Helper.service"
                  f" && test ! -e /etc/profiles/per-user/{CFG['user']}/share/dbus-1/services/{SYS}.Helper.service"
              )
              machine.wait_until_succeeds(
                  as_alice(f"out=$({GD}.ListActivatableNames) && printf '%s' \"$out\" | grep -q \"'{SYS}.Helper'\""),
                  timeout=30,
              )
              sys_prof = "/tmp/vmtest-syssvc.profile.json"
              sh(
                  f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                  f"p[\"appId\"]=sys.argv[3]; json.dump(p,open(sys.argv[2],\"w\"))' "
                  f"{oprof_path} {sys_prof} {SYS} && chmod 0644 {sys_prof}"
              )
              st, err = ownid_launch(sys_prof)
              check(st == 126 and f"covers the bus name {SYS}.Helper, which the session bus starts as another program" in err,
                    f"{SYS}.Helper from the bus configuration's directory: exit {st}:\n{err[-2000:]}")
              sh(f"test ! -e {sys_canary}")
              # the same app with the ID set in the configuration starts
              sh(
                  f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                  f"p[\"match\"][\"method\"]=\"override\"; json.dump(p,open(sys.argv[2],\"w\"))' "
                  f"{sys_prof} {sys_prof}.override && chmod 0644 {sys_prof}.override"
              )
              st, err = ownid_launch(f"{sys_prof}.override")
              check(st == 0, f"{SYS} with an explicit appId: exit {st}:\n{err[-2000:]}")

          with subtest("a Flathub-matched app next to an installed Flatpak of the same ID"):
              # the identity is shared by design (security-tradeoffs.md 4.5):
              # the launch goes ahead with the Flatpak's ~/.var/app/<id>, and
              # says so once
              flathub_prof = match_variant("source", "flathub")
              alice(f"mkdir -p {HOME}/.local/share/flatpak/app/{OID}/current {HOME}/.var/app/{OID}/data")
              alice(f"echo flatpak > {HOME}/.var/app/{OID}/data/vmtest-from-flatpak")
              st, err = ownid_launch(flathub_prof)
              check(st == 0, f"Flathub match next to the Flatpak: exit {st}:\n{err[-2000:]}")
              # the app's $XDG_DATA_HOME is the Flatpak's directory, and its
              # write (omarker) landed there next to the Flatpak's file
              co = json.loads(sh("cat /tmp/vmtest-ownid.out").strip().splitlines()[-1])
              check(co["xdg_data_home"] == f"{HOME}/.var/app/{OID}/data", f"XDG_DATA_HOME: {co['xdg_data_home']!r}")
              sh(f"test -f {omarker}")
              check(sh(f"cat {HOME}/.var/app/{OID}/data/vmtest-from-flatpak").strip() == "flatpak",
                    "the Flatpak's data changed")
              notice = f"app ID {OID} is also the ID of the Flatpak installed in {HOME}/.local/share/flatpak"
              check(err.count(notice) == 1, f"no single notice:\n{err[-2000:]}")
              check(f"~/.var/app/{OID}" in err and "security.flatnix.apps.<name>.appId" in err, err[-2000:])
              # the same ID claimed only by the package is still refused
              st, err = ownid_launch()
              check(st == 126 and "belongs to the Flatpak installed" in err, f"own-id next to the Flatpak: exit {st}:\n{err[-2000:]}")
              alice(f"rm -rf {HOME}/.local/share/flatpak {HOME}/.var/app/{OID}/data/vmtest-from-flatpak")

          with subtest("the runtime-directory guard: Spawn instance records"):
              # a user override granting the records' directory: refused
              # (export_guard), the dry run binds nothing from it, and a
              # running app neither sees nor writes the records of the host
              OVR = f"{HOME}/.local/share/flatnix/overrides"
              INST = f"{RUNTIME}/.flatnix/instances"
              alice(f"mkdir -p {OVR} && printf '[Context]\\nfilesystems=xdg-run/.flatnix;xdg-run/.flatnix/instances:ro;\\n' > {OVR}/{APP}")
              st, out = machine.execute(as_alice(f"{run} --profile {prof_path} --print-bwrap-args 2>/tmp/guard.err"))
              gerr = sh("cat /tmp/guard.err")
              check(st == 0, f"dry run failed: {gerr}")
              check("is reserved by flatnix" in gerr, f"grant of xdg-run/.flatnix not refused:\n{gerr}")
              check_bwrap_argv(
                  out.splitlines()[1:], APP, allowed_store_paths(prof), content_file_roots(),
                  forbidden_store_roots(), prof["permissions"]["context"],
              )
              rel = f"{HOME}/.var/app/{APP}/data/vmtest-release-guard"
              sh(f"rm -f {rel} /tmp/vmtest-guard.json /tmp/vmtest-guard.err")
              gcmd = checker_cmd(
                  BIN,
                  f"--path {RUNTIME}/.flatnix --path {INST} --write {INST}/vmtest-evil.json "
                  "--hold-file vmtest-release-guard",
              )
              sh(f"{as_alice(gcmd)} >/tmp/vmtest-guard.json 2>/tmp/vmtest-guard.err &")
              machine.wait_until_succeeds("grep -q HOLDING /tmp/vmtest-guard.err", timeout=90)
              # control: the running app's own record is there on the host
              records = sh(f"ls -A {INST}").split()
              check(records != [], f"no instance record on the host while {APP} runs")
              g = json.loads(sh("cat /tmp/vmtest-guard.json").strip().splitlines()[-1])
              alice(f"touch {rel}")
              machine.wait_until_succeeds(no_process(f"-u {UID} -f 'vmtest-release-guar[d]'"), timeout=60)
              check("is reserved by flatnix" in sh("cat /tmp/vmtest-guard.err"), "launch: grant of xdg-run/.flatnix not refused")
              for q in (f"{RUNTIME}/.flatnix", INST):
                  v = g["paths"][q]
                  check(not v["exists"] or v.get("entries") == [], f"{q} visible in the sandbox: {v}")
              seen = json.dumps(g["paths"])
              check(not any(r in seen for r in records), f"instance records visible: {seen}")
              sh(f"test ! -e {INST}/vmtest-evil.json")
              alice(f"rm -f {OVR}/{APP}")
    '';
}
