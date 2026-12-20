# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-compat: flatnix next to other NixOS modules and other sandboxes.
#
#   * programs.firefox: the module's finalPackage (in
#     environment.systemPackages) is the flatnix wrapper of
#     org.mozilla.firefox. Its policies (environment.etc
#     "firefox/policies/policies.json", here a marker preference) are not in
#     the sandbox by default: a control profile without the `extraBinds`
#     entry sees no policies, and the browser (headless, Marionette) does
#     not have the preference. Firefox in a Flatpak sandbox (it sees
#     /.flatpak-info) reads its system configuration from /app/etc, not
#     /etc, as Flathub's Firefox does: a bind at /etc/firefox makes the
#     file readable, but the policies stay inactive. With
#     `apps.firefox.extraBinds = [ { src = "/etc/firefox";
#     dest = "/app/etc/firefox"; mode = "ro"; } ]` the file is readable
#     there and the browser has the preference, locked (docs/faq.md, "Does
#     it work with `programs.firefox`?").
#   * another tool's bubblewrap sandbox (security-tradeoffs.md 7.3): a
#     nixpak-style package (symlinkJoin of a desktop entry and a bin/ script
#     that starts bwrap) is still wrapped, the detection never unsandboxes
#     it: its bin/ is a flatnix wrapper, its own bwrap cannot start inside
#     (the inner program never runs), and system.build.flatnixReport marks
#     it CHECK. A second copy with `apps.<name>.enable = false` is left
#     alone: its own script runs its own bwrap (no /.flatpak-info, its
#     tmpfs home). A nix-bwrapper-style
#     buildFHSEnv (its own bubblewrap options make the sandbox) runs in FHS
#     mode in flatnix's sandbox instead, and the report lists the options it
#     does not apply.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  marker = "flatnix-vmtest-policy-marker";
  # what a program sees in the sandbox it runs in
  inner = pkgs.writeShellScriptBin "flatnix-vmtest-inner" ''
    if [ -e /.flatpak-info ]; then echo flatpak-info=yes; else echo flatpak-info=no; fi
    if [ -e "$HOME/.ssh" ]; then echo ssh=yes; else echo ssh=no; fi
  '';
  # nixpak's shape: the app's desktop entry and a bin/ script that starts
  # bwrap with the tool's own policy (here: an empty home)
  otherSandbox =
    name:
    pkgs.symlinkJoin {
      name = "${name}-1.0";
      paths = [
        (pkgs.writeShellScriptBin name ''
          # where the package's own script runs, before its bwrap
          if [ -e /.flatpak-info ]; then echo launcher-in-flatnix=yes; else echo launcher-in-flatnix=no; fi
          exec ${pkgs.bubblewrap}/bin/bwrap --ro-bind /nix/store /nix/store --proc /proc \
            --dev /dev --tmpfs /home --setenv HOME "$HOME" --unshare-all --die-with-parent \
            -- ${inner}/bin/flatnix-vmtest-inner "$@"
        '')
        (pkgs.makeDesktopItem {
          inherit name;
          desktopName = name;
          exec = name;
        })
      ];
    };
  # nix-bwrapper's shape: a buildFHSEnv whose own bubblewrap options make
  # the sandbox
  bwrapper = pkgs.buildFHSEnv {
    name = "flatnix-vmtest-bwrapper";
    runScript = "${inner}/bin/flatnix-vmtest-inner";
    extraBwrapArgs = [ "--tmpfs /home" ];
    extraInstallCommands = ''
      mkdir -p $out/share/applications
      printf '[Desktop Entry]\nType=Application\nName=bwrapper\nExec=flatnix-vmtest-bwrapper\n' \
        > $out/share/applications/flatnix-vmtest-bwrapper.desktop
    '';
  };
in
{
  name = "flatnix-compat";

  nodes.machine =
    { config, lib, ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      virtualisation.memorySize = lib.mkForce 3072;
      virtualisation.cores = lib.mkForce 2;
      security.flatnix = {
        enable = true;
        apps.firefox = {
          # the policies of programs.firefox in the sandbox
          extraBinds = [
            {
              src = "/etc/firefox";
              dest = "/app/etc/firefox";
              mode = "ro";
            }
          ];
          # Marionette's chrome context (the test reads preferences there)
          environment.MOZ_REMOTE_ALLOW_SYSTEM_ACCESS = "1";
        };
      };
      programs.firefox = {
        enable = true;
        # a preference policy (Status "locked"); the Preferences policy only
        # sets preferences under the prefixes Firefox allows, such as
        # "browser."
        preferences."browser.flatnix-vmtest.marker" = marker;
      };
      # the configuration leaves this copy to its own sandbox
      security.flatnix.apps.flatnix-vmtest-nested-off.enable = false;
      environment.systemPackages = [
        (otherSandbox "flatnix-vmtest-nested")
        (otherSandbox "flatnix-vmtest-nested-off")
        bwrapper
      ];
      # for the test script
      environment.etc."flatnix-vmtest/firefox-final".text = "${config.programs.firefox.finalPackage}";
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly marker;
        report = "${nodes.machine.system.build.flatnixReport}";
        geckoinspect = "${./geckoinspect.py}";
      }
      // common.nodeCfg nodes
    )
    + ''
      APP_ID = "org.mozilla.firefox"
      FF = "/run/current-system/sw/bin/firefox"
      CONTROL_PROF = "/tmp/vmtest-firefox-control.profile.json"
      CONTROL_BIN = "/tmp/vmtest-firefox-control"
      ETC_PROF = "/tmp/vmtest-firefox-etc.profile.json"
      ETC_BIN = "/tmp/vmtest-firefox-etc"
      PORT = 2828
      POLICY = "/etc/firefox/policies/policies.json"
      # where Firefox reads it in a Flatpak sandbox
      APP_POLICY = "/app/etc/firefox/policies/policies.json"
      # in the browser's chrome context: the marker preference and whether
      # a policy locked it
      PREF_JS = (
          'let v = null; try { v = Services.prefs.getStringPref("browser.flatnix-vmtest.marker"); } catch (e) {} '
          'return { marker: v, locked: Services.prefs.prefIsLocked("browser.flatnix-vmtest.marker"), '
          "status: Services.policies.status };"
      )
      # nsIEnterprisePolicies: INACTIVE (no policies found), ACTIVE
      POLICIES_INACTIVE, POLICIES_ACTIVE = 0, 1
      # each logical line on one line (wrapped CHECK lines joined)
      report = "\n".join(report_entries(sh(f"cat {CFG['report']}/report.txt")))


      def browser_prefs(bin_path: str, unit: str) -> dict:
          alice(f"rm -rf {HOME}/.var/app/{APP_ID}")
          alice(
              f"systemd-run --user --unit={unit} --property=Type=exec "
              f"{bin_path} --headless --marionette --remote-allow-system-access --new-instance about:blank"
          )
          machine.wait_until_succeeds(
              f"{CFG['python']} -I -c \"import socket; socket.create_connection(('127.0.0.1', {PORT}), 3)\"",
              timeout=120,
          )
          out = None
          for _ in range(20):
              st, out = machine.execute(f"{CFG['python']} -I {CFG['geckoinspect']} marionette {PORT} {shlex.quote(PREF_JS)} 2>&1")
              if st == 0:
                  break
              machine.sleep(2)  # sleep-ok: the retry interval of the Marionette query
          alice(f"systemctl --user stop {unit}")
          machine.wait_until_fails(f"{CFG['python']} -I -c \"import socket; socket.create_connection(('127.0.0.1', {PORT}), 1)\"", timeout=60)
          check(st == 0, f"{unit}: Marionette failed: {out}")
          res = json.loads(out.strip().splitlines()[-1])
          machine.log(f"{unit}: {res}")
          return res


      with subtest("session preconditions (sway, portals, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("programs.firefox: its finalPackage is wrapped as org.mozilla.firefox"):
              final = sh("cat /etc/flatnix-vmtest/firefox-final").strip()
              run, prof_path, orig = wrapper_script(FF)
              prof = read_json(prof_path)
              check(prof["appId"] == APP_ID, f"app id {prof['appId']}")
              check(prof["match"]["source"] == "flathub", f"source {prof['match']}")
              check(store_root(orig) == final, f"the wrapper runs {orig}, not programs.firefox.finalPackage {final}")
              check(CFG["marker"] in sh(f"cat {POLICY}"), f"no marker in the host's {POLICY}")
              binds = prof["permissions"].get("extraBinds") or []
              check(any(b.get("src") == "/etc/firefox" for b in binds), f"extraBinds {binds}")
              # the control: the same profile without the entry (the default)
              ctl = dict(prof, permissions=dict(prof["permissions"], extraBinds=[b for b in binds if b.get("src") != "/etc/firefox"]))
              machine.succeed(f"printf '%s\\n' {shlex.quote(json.dumps(ctl))} > {CONTROL_PROF} && chmod 644 {CONTROL_PROF}")
              machine.succeed(f"sed 's|{prof_path}|{CONTROL_PROF}|g' $(readlink -f {FF}) > {CONTROL_BIN} && chmod 755 {CONTROL_BIN}")
              # the same directory bound at /etc/firefox instead of /app/etc/firefox
              etc = dict(prof, permissions=dict(prof["permissions"], extraBinds=[
                  {k: v for k, v in b.items() if k != "dest"} if b.get("src") == "/etc/firefox" else b for b in binds
              ]))
              machine.succeed(f"printf '%s\\n' {shlex.quote(json.dumps(etc))} > {ETC_PROF} && chmod 644 {ETC_PROF}")
              machine.succeed(f"sed 's|{prof_path}|{ETC_PROF}|g' $(readlink -f {FF}) > {ETC_BIN} && chmod 755 {ETC_BIN}")

          with subtest("programs.firefox policies: not in the sandbox by default"):
              seen = alice_run(f"{run} --profile {CONTROL_PROF} -- bash -c 'cat {POLICY} {APP_POLICY} 2>/dev/null || echo ABSENT'", "/tmp/vmtest-ff-ctl.err")
              check(seen.strip().splitlines()[-1] == "ABSENT", f"the policies are visible without extraBinds: {seen}")
              res = browser_prefs(CONTROL_BIN, "vmtest-ff-ctl")
              check(res["marker"] is None and res["status"] == POLICIES_INACTIVE, f"the policies applied without extraBinds: {res}")

          with subtest("programs.firefox policies: a bind at /etc/firefox is not read"):
              # Firefox that sees /.flatpak-info reads /app/etc, not /etc
              seen = alice_run(f"{run} --profile {ETC_PROF} -- bash -c 'cat {POLICY} 2>/dev/null || echo ABSENT'", "/tmp/vmtest-ff-etc.err")
              check(CFG["marker"] in seen, f"{POLICY} not readable with the /etc bind: {seen}")
              res = browser_prefs(ETC_BIN, "vmtest-ff-etc")
              check(res["marker"] is None and res["status"] == POLICIES_INACTIVE, f"Firefox read the policies at /etc/firefox: {res}")

          with subtest("programs.firefox policies: applied with apps.firefox.extraBinds"):
              seen = alice_run(f"{run} --profile {prof_path} -- bash -c 'cat {APP_POLICY} 2>/dev/null || echo ABSENT'", "/tmp/vmtest-ff-bind.err")
              check(CFG["marker"] in seen, f"{APP_POLICY} not readable with extraBinds: {seen}")
              res = browser_prefs(FF, "vmtest-ff-bind")
              check(
                  res["status"] == POLICIES_ACTIVE and res["marker"] == CFG["marker"] and res["locked"] is True,
                  f"the policy's preference is not applied: {res}",
              )

          with subtest("another tool's bubblewrap: still wrapped, its bwrap cannot start"):
              nested = "/run/current-system/sw/bin/flatnix-vmtest-nested"
              _nrun, _nprof, norig = wrapper_script(nested)
              check(norig.endswith("/bin/flatnix-vmtest-nested"), f"the wrapper runs {norig}")
              # a host directory no sandbox below may see (each has its own home)
              alice(f"mkdir -p {HOME}/.ssh")
              alice(f"test -d {HOME}/.ssh")
              st, out = machine.execute(as_alice(f"{nested} 2>/tmp/vmtest-nested.err"))
              err = sh("cat /tmp/vmtest-nested.err")
              machine.log(f"{nested}: exit {st}: {out} / {err}")
              # the package's own script ran in flatnix's sandbox, and its bwrap
              # failed to set up its namespaces (not flatnix's own bwrap)
              check(
                  st != 0
                  and "launcher-in-flatnix=yes" in out
                  and "flatpak-info=" not in out
                  and "bwrap:" in err
                  and "namespace" in err,
                  f"the nested bwrap started in flatnix's sandbox: {st} {out} {err}",
              )
              line = next((ln for ln in report.splitlines() if ln.startswith("flatnix-vmtest-nested-1.0 ")), "")
              check("wrapped" in line and "not-wrapped" not in line, f"report row: {line!r}")
              check(
                  "CHECK: starts another tool's bubblewrap sandbox (flatnix-vmtest-nested.desktop: " in report
                  and "apps.flatnix-vmtest-nested.enable = false leaves only the other tool's sandbox" in report,
                  f"no CHECK for the nested sandbox in the report:\n{report}",
              )

          with subtest("another tool's bubblewrap: apps.<name>.enable = false leaves it alone"):
              off = "/run/current-system/sw/bin/flatnix-vmtest-nested-off"
              text = sh(f"cat $(readlink -f {off})")
              check("flatnix-run" not in text and "/bin/bwrap " in text, f"{off} is not the package's own script:\n{text}")
              out = alice_run(off, "/tmp/vmtest-nested-off.err")
              check(
                  "launcher-in-flatnix=no" in out and "flatpak-info=no" in out and "ssh=no" in out,
                  f"{off} did not run in its own sandbox only: {out}",
              )
              line = next((ln for ln in report.splitlines() if ln.startswith("flatnix-vmtest-nested-off-1.0 ")), "")
              check("not-wrapped" in line and "disabled" in line, f"report row: {line!r}")

          with subtest("a buildFHSEnv sandbox: FHS mode in flatnix's sandbox"):
              bw = "/run/current-system/sw/bin/flatnix-vmtest-bwrapper"
              _brun, bprof_path, _borig = wrapper_script(bw)
              out = alice_run(bw, "/tmp/vmtest-bwrapper.err")
              check("flatpak-info=yes" in out and "ssh=no" in out, f"{bw} is not in flatnix's sandbox: {out}")
              check(
                  "CHECK: FHS mode; the package's own bubblewrap options are not applied: extraBwrapArgs --tmpfs /home"
                  in report,
                  f"no FHS CHECK for the dropped option in the report:\n{report}",
              )
    '';
}
