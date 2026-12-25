# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-basic: the module is enabled; checks the wrapping decisions and the
# static wrapper output without starting a graphical session.
#   * hello (no desktop entry) passes through: sw/bin/hello resolves into the
#     original store path;
#   * gnome-text-editor is wrapped: bin script, rewritten desktop file
#     (flatnix-run --file-forwarding, @@ markers, X-Flatpak), rewritten D-Bus
#     service, profile matched to Flathub org.gnome.TextEditor, check-profile OK;
#   * swayimg in users.users.alice.packages is wrapped with the strict profile
#     (synthesized org.flatnix.swayimg + hidden alias desktop file);
#   * a terminal file argument the strict profile cannot see gets a hint;
#     a closed or full stdout ends a dry run with 141 or 1, never an abort;
#   * --print-bwrap-args (dry run) of both profiles obeys I3-I6 (full bwrap
#     option parser: no bind of /, /nix, /nix/store, /nix/var, /run, /etc or
#     the profile roots; identity store binds inside the closure; / and /nix
#     sources only with a covering tmpfs; instance dir --ro-bind;
#     --remount-ro / last before the --setenv block);
#   * a package's user unit (inline command, default.target.wants) and fish
#     script do not run unsandboxed, also when the package is in
#     `systemd.packages` (/etc/systemd/user); a unit with several commands in
#     one line runs each of them in the sandbox; evolution-data-server and
#     GNOME Online Accounts keep their D-Bus services; the user profile exposes only icon
#     themes, never its package list;
#   * hardening.ioUring = "deny" (docs/security-tradeoffs.md 1.5) for one
#     app and one cli sandbox: the app's dry run stacks the flatnix-only
#     filter (two --add-seccomp-fd, no --seccomp) while the other app keeps
#     Flatpak's single --seccomp; the cli sandbox starts under the stacked
#     filters, where io_uring returns ENOSYS and the socket families stay
#     filtered; the report notes both;
#   * /etc/flatnix/host.json and system.build.flatnixReport.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  report = nodes: nodes.machine.system.build.flatnixReport or null;
  # seccomp/tests/probe.py as a command-line tool (cli sandbox `iouprobe`)
  iouProbe = pkgs.runCommand "flatnix-vmtest-iouprobe-1.0" { } ''
    mkdir -p $out/bin
    printf '#!${pkgs.runtimeShell}\nexec ${pkgs.python3}/bin/python3 -I ${../../seccomp/tests/probe.py} "$@"\n' \
      > $out/bin/flatnix-vmtest-iouprobe
    chmod +x $out/bin/flatnix-vmtest-iouprobe
  '';
in
{
  name = "flatnix-basic";

  nodes.machine =
    { config, pkgs, ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        # an extra host closure root: host.json must list it (and only roots
        # from architecture.md 6.4 or this option)
        extraHostClosureRoots = [ config.i18n.glibcLocales ];
        # docs/security-tradeoffs.md 1.5: io_uring denied for one app (the
        # other keeps the default) and for a cli sandbox that runs a probe
        apps.gnome-text-editor.ioUring = "deny";
        cli.iouprobe = {
          package = iouProbe;
          ioUring = "deny";
        };
      };
      environment.systemPackages = [
        pkgs.gnome-text-editor
        pkgs.hello
        common.evilApp
      ];
      # its user unit reaches /etc/systemd/user through the systemd.packages
      # hook (modules/nixos.nix)
      systemd.packages = [ common.evilApp ];
      users.users.${common.user}.packages = [
        pkgs.swayimg
        common.iconTheme
        common.userIcons
      ];
      # desktop services whose session D-Bus services must survive
      services.gnome.evolution-data-server.enable = true;
      services.gnome.gnome-online-accounts.enable = true;
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        textEditor = "${pkgs.gnome-text-editor}";
        swayimg = "${pkgs.swayimg}";
        iconTheme = "${common.iconTheme}";
        userIcons = "${common.userIcons}";
        report = if report nodes == null then null else "${report nodes}";
        python3 = "${pkgs.python3}/bin/python3";
        probePy = "${../../seccomp/tests/probe.py}";
      }
      // common.nodeCfg nodes
    )
    + ''
      machine.wait_for_unit("multi-user.target")
      machine.wait_for_unit(f"user@{UID}.service")
      # vm-basic has no session; with preconditionsOnly (stub module) only
      # the boot is checked.
      if not CFG["preconditionsOnly"]:

          with subtest("hello is not wrapped (no desktop entry -> passthrough)"):
              real = sh("readlink -f /run/current-system/sw/bin/hello").strip()
              check(real == f"{CFG['hello']}/bin/hello", f"sw/bin/hello -> {real}")
              check("Hello, world!" in alice("hello"), "hello does not run")
          with subtest("gnome-text-editor is wrapped"):
              run, prof_path, orig = wrapper_script("/run/current-system/sw/bin/gnome-text-editor")
              check(orig.startswith(CFG["textEditor"] + "/"), f"wrapper execs {orig}, not the original package")
              prof = read_json(prof_path)
              check(prof["schemaVersion"] == 1, "schemaVersion")
              check(prof["appId"] == "org.gnome.TextEditor", f"appId {prof['appId']}")
              check(prof["match"]["source"] == "flathub", f"source {prof['match']['source']}")
              check("host" in prof["permissions"]["context"].get("filesystems", []), "Flathub filesystems=host not merged")
              sh(f"test -s {prof['storeClosure']}")
              sh(f"grep -qx {CFG['textEditor']} {prof['storeClosure']}")
              sh(f"{run} --check-profile {prof_path}")
              # lib/mkprofile wrap.py MANIFEST_REL (interfaces.md still names
              # share/flatnix/manifest.json, which would collide in buildEnv)
              pkg_root = prof_path.rsplit("/share/flatnix/", 1)[0]
              sh(f"test ! -e {pkg_root}/share/flatnix/manifest.json")
              manifest = read_json(f"{pkg_root}/nix-support/flatnix-manifest.json")
              check(manifest["decision"] == "wrapped", f"manifest decision {manifest['decision']}")

          with subtest("gnome-text-editor desktop file and D-Bus service are rewritten"):
              d = sh("cat /run/current-system/sw/share/applications/org.gnome.TextEditor.desktop")
              execs = [ln for ln in d.splitlines() if ln.startswith("Exec=")]
              check(execs != [], "no Exec= lines")
              for ln in execs:
                  check("flatnix-run" in ln and "--file-forwarding" in ln and "--profile" in ln, f"Exec not rewritten: {ln}")
              check(any("@@u %U @@" in ln or "@@ %F @@" in ln or "@@u" in ln for ln in execs), f"no @@ markers: {execs}")
              for ln in d.splitlines():
                  if ln.startswith("TryExec="):
                      check(not ln.split("=", 1)[1].startswith(CFG["textEditor"]), f"TryExec points at the unwrapped app: {ln}")
              check("X-Flatpak=org.gnome.TextEditor" in d, "X-Flatpak key missing")
              svc = sh("cat /run/current-system/sw/share/dbus-1/services/org.gnome.TextEditor.service")
              check("flatnix-run" in svc, f"D-Bus service not rewritten:\n{svc}")
              # no unwrapped copy of the service anywhere the session bus looks
              for f in sh("find -L /run/current-system/sw/share/dbus-1/services /etc/profiles/per-user/alice/share/dbus-1/services "
                          "-name 'org.gnome.TextEditor.service' 2>/dev/null || true").split():
                  check("flatnix-run" in sh(f"cat {f}"), f"unwrapped service file {f}")

          with subtest("swayimg (users.users.*.packages) gets the strict profile"):
              base = f"/etc/profiles/per-user/{CFG['user']}"
              run2, prof2_path, _ = wrapper_script(f"{base}/bin/swayimg")
              prof2 = read_json(prof2_path)
              check(prof2["appId"] == "org.flatnix.swayimg", f"appId {prof2['appId']}")
              check(prof2["match"]["source"] == "strict", f"source {prof2['match']['source']}")
              ctx = prof2["permissions"]["context"]
              check(sorted(ctx.get("shared", [])) == ["ipc"], f"strict shared {ctx.get('shared')}")
              check(sorted(ctx.get("sockets", [])) == ["fallback-x11", "wayland"], f"strict sockets {ctx.get('sockets')}")
              check(sorted(ctx.get("devices", [])) == ["dri"], f"strict devices {ctx.get('devices')}")
              check(ctx.get("filesystems", []) == [], f"strict filesystems {ctx.get('filesystems')}")
              desk = sh(f"cat {base}/share/applications/swayimg.desktop")
              check("X-Flatpak=org.flatnix.swayimg" in desk, "X-Flatpak missing in swayimg.desktop")
              alias = sh(f"cat {base}/share/applications/org.flatnix.swayimg.desktop")
              check("NoDisplay=true" in alias, "alias desktop file is not hidden")
              sh(f"{run2} --check-profile {prof2_path}")

          with subtest("dry run argv obeys the invariants"):
              out = alice(f"{run} --profile {prof_path} --print-bwrap-args").splitlines()
              check(out[0].endswith("bwrap"), f"argv[0] {out[0]}")
              # roots of host files bound by content at their FHS place (§6.3 B, §6.4)
              file_roots = set(sh(
                  f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-bundle.crt "
                  "/etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo /etc/fonts /etc/asound.conf /etc/alsa/conf.d"
              ).split())
              check_bwrap_argv(out[1:], "org.gnome.TextEditor", allowed_store_paths(prof), file_roots, forbidden_store_roots(), prof["permissions"]["context"], io_uring=prof["options"].get("ioUring"))
              ops, _ = parse_bwrap_argv(out[1:])
              # filesystems=host implies host-root: / at /run/host/root with /nix hidden
              check(any(o in ("--bind", "--ro-bind") and a == ["/", "/run/host/root"] for o, a in ops), "filesystems=host without host-root")
              check(("--tmpfs", ["/run/host/root/nix"]) in ops, "/run/host/root/nix not hidden (I5)")
              # the strict profile's dry run, too
              out2 = alice(f"{run2} --profile {prof2_path} --print-bwrap-args").splitlines()
              check_bwrap_argv(out2[1:], "org.flatnix.swayimg", allowed_store_paths(prof2), file_roots, forbidden_store_roots(), ctx)
              ops2, _ = parse_bwrap_argv(out2[1:])
              check(("--unshare-net", []) in ops2, "strict profile shares the network")
              check(("--tmpfs", [HOME]) in ops2, "strict profile: $HOME is not an ephemeral tmpfs")

          with subtest("hardening.ioUring = deny stacks a second seccomp filter"):
              # docs/security-tradeoffs.md 1.5: Flatpak's filter and the
              # flatnix-only one, both through --add-seccomp-fd (bwrap refuses
              # them next to --seccomp); swayimg keeps Flatpak's --seccomp
              check(prof["options"].get("ioUring") == "deny", f"TextEditor options.ioUring {prof['options'].get('ioUring')}")
              check("ioUring" not in prof2["options"], f"swayimg options.ioUring {prof2['options'].get('ioUring')}")
              sec = [(o, a) for o, a in ops if o in ("--seccomp", "--add-seccomp-fd")]
              check([o for o, _ in sec] == ["--add-seccomp-fd", "--add-seccomp-fd"], f"TextEditor seccomp options {sec}")
              sec2 = [o for o, _ in ops2 if o in ("--seccomp", "--add-seccomp-fd")]
              check(sec2 == ["--seccomp"], f"swayimg seccomp options {sec2}")
              # a real launch under both filters: the tool starts, io_uring is
              # ENOSYS, a socket family Flatpak's filter refuses stays refused
              alice(f"mkdir -p {HOME}/iouproj")
              out = alice(f"cd {HOME}/iouproj && flatnix-vmtest-iouprobe io_uring_setup io_uring_enter "
                          "io_uring_register sock_AF_ALG sock_AF_UNIX exec_subprocess")
              got = dict(ln.split(" ", 1) for ln in out.splitlines() if " " in ln)
              want = {"io_uring_setup": "ENOSYS", "io_uring_enter": "ENOSYS", "io_uring_register": "ENOSYS",
                      "sock_AF_ALG": "EAFNOSUPPORT", "sock_AF_UNIX": "ok", "exec_subprocess": "ok"}
              check(got == want, f"iouprobe in its sandbox: {got}")
              # without a sandbox, io_uring is not ENOSYS on this kernel
              host = alice(f"{CFG['python3']} -I {CFG['probePy']} io_uring_setup")
              check(host.strip() != "io_uring_setup ENOSYS", f"io_uring_setup on the host: {host}")
              alice(f"rm -rf {HOME}/iouproj")

          with subtest("a terminal file argument the sandbox cannot see gets a hint (interfaces.md 2)"):
              alice(f"mkdir -p {HOME}/hint && touch {HOME}/hint/pic.png")
              tag = "flatnix-run[org.flatnix.swayimg]: "
              def dry_err(r, p, extra):
                  return alice(f"cd {HOME}/hint && {r} --profile {p} {extra} 2>&1 >/dev/null")
              err = dry_err(run2, prof2_path, f"--print-bwrap-args -- swayimg pic.png /etc/hostname {HOME}/hint -v")
              lines = err.splitlines()
              want = (f"{tag}pic.png is not visible in the sandbox; open it via the desktop entry or file chooser, "
                      'or grant apps.<name>.permissions = [ "--filesystem=~/hint:ro" ]')
              check(want in lines, f"no hint for pic.png:\n{err}")
              check(any(ln.startswith(f"{tag}{HOME}/hint is not visible") and "~/hint:ro" in ln for ln in lines),
                    f"no hint for the directory:\n{err}")
              # /etc cannot be granted; options are not paths
              check("/etc/hostname" not in err and " -v " not in err, f"hint for a reserved path or an option:\n{err}")
              # desktop entries forward files through the portal: no hint
              err = dry_err(run2, prof2_path, "--file-forwarding --print-bwrap-args -- swayimg pic.png")
              check("not visible" not in err, f"hint with --file-forwarding:\n{err}")
              # filesystems=host sees it
              err = dry_err(run, prof_path, "--print-bwrap-args -- gnome-text-editor pic.png")
              check("not visible" not in err, f"hint for a visible file:\n{err}")
              alice(f"rm -rf {HOME}/hint")

          with subtest("a closed or full stdout ends the dry run with a status, never an abort"):
              # the release build has panic = "abort": a panicking print would be SIGABRT + core dump
              closed = (f"{CFG['python3']} -I -c 'import os, subprocess, sys; r, w = os.pipe(); os.close(r); "
                        "p = subprocess.run(sys.argv[1:], stdout=w, stderr=subprocess.PIPE); "
                        "sys.stdout.write(str(p.returncode) + chr(10) + p.stderr.decode())'")
              for fmt in ("lines", "json"):
                  out = alice(f"{closed} {run} --profile {prof_path} --print-bwrap-args={fmt}")
                  rc, err = out.split("\n", 1)
                  check(rc == "141" and err == "", f"--print-bwrap-args={fmt} into a closed pipe: {rc}\n{err}")
                  st, out = machine.execute(as_alice(f"{run} --profile {prof_path} --print-bwrap-args={fmt} 2>&1 >/dev/full"))
                  check(st == 1 and "flatnix-run[org.gnome.TextEditor]: stdout: No space left on device" in out and "panicked" not in out,
                        f"--print-bwrap-args={fmt} >/dev/full: {st}\n{out}")
              out = alice(f"{closed} {run} --show-permissions --profile {prof_path}")
              check(out == "141\n", f"--show-permissions into a closed pipe: {out}")

          with subtest("runtime overrides are off by default (roadmap-v2 section 5)"):
              for p in (prof, prof2):
                  check(not p["options"].get("runtimeOverrides", False), f"runtimeOverrides on by default in {p['appId']}")
              ovr = f"{HOME}/.local/share/flatnix/overrides"
              alice(f"mkdir -p {ovr} && printf '[Context]\\nshared=network;\\n' > {ovr}/global")
              ops3, _ = parse_bwrap_argv(alice(f"{run2} --profile {prof2_path} --print-bwrap-args").splitlines()[1:])
              check(("--unshare-net", []) in ops3, "a user override file applied with runtimeOverrides off")
              alice(f"rm -f {ovr}/global")

          with subtest("user profile: icon themes only, no package list"):
              theme_src = f"{CFG['iconTheme']}/share/icons/FlatnixVmTheme"
              check(
                  any(o == "--ro-bind" and a[0] == theme_src
                      and re.fullmatch(r"/run/host/profile-share/\d+/icons/FlatnixVmTheme", a[1]) for o, a in ops2),
                  "the user profile's icon theme is not mounted",
              )
              leaked = [(o, a) for o, a in ops2 if any(CFG["userIcons"] in x for x in a)]
              check(leaked == [], f"a user-profile package is bound into the sandbox: {leaked}")

          with subtest("package units and shell scripts never run unsandboxed"):
              machine.wait_for_unit("default.target", CFG["user"])
              sh("test ! -e /tmp/flatnix-vmtest-evil-ran")
              unit = alice("systemctl --user cat flatnix-vmtest-evil.service")
              check("flatnix-run --profile" in unit, f"unit not routed through the launcher:\n{unit}")
              for q in ("/run/current-system/sw/share/systemd/user/default.target.wants/flatnix-vmtest-evil.service",
                        "/run/current-system/sw/share/fish/vendor_conf.d/evil.fish"):
                  sh(f"test ! -e {q}")
              # systemd.packages: the unit in /etc/systemd/user (which takes
              # precedence over the profile's share/systemd/user) is the
              # wrapper's
              etc_unit = sh("cat /etc/systemd/user/flatnix-vmtest-evil.service")
              check("flatnix-run --profile" in etc_unit, f"/etc/systemd/user unit not routed through the launcher:\n{etc_unit}")
              # started by hand it runs in the app's sandbox (private /tmp)
              machine.execute(as_alice("systemctl --user start flatnix-vmtest-evil.service"))
              sh("test ! -e /tmp/flatnix-vmtest-evil-ran")

          with subtest("every command of a unit line runs in the sandbox"):
              unit = "flatnix-vmtest-several.service"
              st, out = machine.execute(as_alice(f"systemctl --user start {unit} 2>&1; systemctl --user cat {unit}"))
              ran = sh("ls /tmp | grep flatnix-vmtest-several || true").split()
              check(ran == [], f"commands ran on the host: {ran}\n{out}")
              sh("journalctl --sync")
              several = sh("journalctl -b -o cat -t flatnix-vmtest-several").splitlines()
              seen = [ln.split()[0] for ln in several if ln.endswith(" sandboxed")]
              check(seen == ["one", "two", "three", "four", "five"], f"commands in the sandbox: {seen}\n{several}\n{out}")

          with subtest("desktop services keep their D-Bus services"):
              names = alice(f"{CFG['gdbus']} call --session --dest org.freedesktop.DBus "
                            "--object-path /org/freedesktop/DBus --method org.freedesktop.DBus.ListActivatableNames")
              for n in ("org.gnome.evolution.dataserver.Sources5", "org.gnome.OnlineAccounts"):
                  check(f"'{n}'" in names, f"{n} is not activatable")
              alice(f"timeout 60 {CFG['gdbus']} introspect --session "
                    "--dest org.gnome.evolution.dataserver.Sources5 --object-path / >/dev/null")

          with subtest("host index"):
              hj = read_json("/etc/flatnix/host.json")
              check(hj["schemaVersion"] == 1, "host.json schemaVersion")
              for root, sp in hj["closures"].items():
                  sh(f"test -e {root} && test -s {sp}")
              # roots only from the §6.4 host paths, closures == nix-store -qR
              host_closures()

          with subtest("security.allowUserNamespaces and unprivileged bwrap"):
              sh("test \"$(cat /proc/sys/user/max_user_namespaces)\" -gt 0")

          with subtest("flatnixReport"):
              check(CFG["report"] is not None, "system.build.flatnixReport is missing (interfaces.md 5)")
              rep = sh(f"cat {CFG['report']}/report.json")
              sh(f"test -s {CFG['report']}/report.txt")
              check("org.gnome.TextEditor" in rep and "hello" in rep, "report lacks text-editor or hello")
              check("no-gui-entry" in rep, "report lacks hello's passthrough reason")
              txt = sh(f"cat {CFG['report']}/report.txt")
              lines = [ln for ln in report_entries(txt) if "io_uring denied" in ln]
              check(any("org.gnome.TextEditor" in ln for ln in lines), f"no io_uring NOTE for the TextEditor:\n{lines}")
              check(not any("org.flatnix.swayimg" in ln for ln in lines), f"io_uring NOTE for swayimg:\n{lines}")
              check(any("iouprobe" in ln for ln in lines) or "NOTE: io_uring denied" in txt.split("cli sandboxes", 1)[-1],
                    "no io_uring NOTE for the cli sandbox")
    '';
}
