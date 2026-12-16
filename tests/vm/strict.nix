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
#     with that ID is installed (escape review D5);
#   * runtime overrides (roadmap-v2.md section 5, enabled here): user
#     override files are applied, a bad one aborts the launch, and an app
#     with home access (and an explicit grant of the directory) can neither
#     see nor change $XDG_DATA_HOME/flatnix/overrides.
{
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
  # strict base layer plus home access and a grant of the override dir
  # itself (which the launcher must refuse)
  homeApp = common.mkTestApp {
    pname = "flatnix-vmtest-homeovr";
    desktopId = "flatnix-vmtest-homeovr";
  };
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
          # where the directory must stay masked (security audit 2026-12-16)
          "--filesystem=xdg-data/flatnix"
        ];
        runtimeOverrides = true;
      };
      users.users.${common.user}.packages = [
        common.strictApp
        ownIdApp
        homeApp
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      BIN = f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-strict-check"
      PROBE_BIN = f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-strict-probe"

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()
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
              check(set(entries) <= {".var"}, f"unexpected entries in sandbox $HOME: {entries}")
              sh(f"test -f {HOME}/.var/app/{APP}/data/vmtest-written")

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
              alice(f"rm -rf {HOME}/.local/share/flatpak")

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
              alice(f"rm -rf {HOME}/.local/share/flatpak")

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
              alice(f"mkdir -p {OVR} && printf '[Context]\\nshared=network;\\n' > {OTHER}")
              # the sandbox's own $XDG_DATA_HOME (~/.var/app/<id>/data)
              MIR = f"{HOME}/.var/app/{HAPP}/data/flatnix/overrides"
              hres = run_checker(
                  HBIN,
                  f"--path {OVR} --path {OTHER} --write {OVR}/global --write {OVR}/{HAPP} "
                  f"--write {OTHER} --rename {OVR} "
                  f"--path {MIR} --path {MIR}/org.flatnix.vmtest.Other --write {MIR}/global",
              )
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
              check(sh(f"stat -c %a {OVR}").strip() == "700", "override dir is not 0700")
              alice(f"rm -f {OTHER}")

          with subtest("an app ID of an installed Flatpak is refused (escape D5)"):
              orun, oprof_path, _ = wrapper_script(f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-ownid-check")
              oprof = read_json(oprof_path)
              OID = "io.github.flatnixvmtest.OwnId"
              check((oprof["appId"], oprof["match"]["method"]) == (OID, "own-id"), f"{oprof['appId']} {oprof['match']['method']}")
              alice(f"{orun} --profile {oprof_path} --print-bwrap-args >/dev/null")
              alice(f"mkdir -p {HOME}/.local/share/flatpak/app/{OID}/current")
              st, _ = machine.execute(as_alice(f"{orun} --profile {oprof_path} --print-bwrap-args >/dev/null 2>/tmp/ownid.err"))
              err = sh("cat /tmp/ownid.err")
              check(st == 126 and "belongs to the Flatpak installed" in err, f"exit {st}: {err}")
              alice(f"rm -rf {HOME}/.local/share/flatpak")
    '';
}
