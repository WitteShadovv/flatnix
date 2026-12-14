# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-userns: `apps.<name>.allowUserNamespaces` (README "Firefox-based
# browsers"). firefox from the binary cache, wrapped by flatnix with the
# Flathub profile of org.mozilla.firefox (features=devel) and
# `apps.firefox.allowUserNamespaces = true`, run headless
# (`firefox --headless`, MOZ_SANDBOX_LOGGING=1) in the headless sway
# session:
#
#   * profile: options.userNamespaces, the manifest marks the group
#     (userNamespaces, gecko); a non-opted app (the strict test app) has
#     neither;
#   * dry runs: the opted-in argv has `--unshare-user` without
#     `--disable-userns` and the `devel-userns` filter, and is otherwise the
#     same argv as the same profile without the option (control profile:
#     the same JSON without options.userNamespaces), which has
#     `--unshare-user --disable-userns` and `devel`; both obey I3-I6
#     (check_bwrap_argv, with the I4 exception for the opted-in one); the
#     non-opted strict app has `--unshare-user --disable-userns`;
#   * WITH the option: every content process ("Web Content", ...) has its own user,
#     network and IPC namespaces (other /proc/<pid>/ns inodes than the main
#     process), a root directory other than the main process's (Gecko's
#     chroot), seccomp mode 2 with more filters than the main process
#     (Gecko's own seccomp-bpf on top of flatnix's), and no /.flatpak-info
#     under its root (the documented effect of the chroot); the main process
#     keeps flatnix's /.flatpak-info and only flatnix's filter;
#   * WITHOUT the option (control: the same firefox with the control
#     profile): the content processes share the main process's user,
#     network and IPC namespaces and root (as before the option existed),
#     still with Gecko's seccomp-bpf on top of flatnix's.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

{
  name = "flatnix-userns";

  nodes.machine =
    { lib, ... }:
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
          allowUserNamespaces = true;
          environment.MOZ_SANDBOX_LOGGING = "1";
        };
      };
      environment.systemPackages = [
        pkgs.firefox
        common.strictApp
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      PY = CFG["python"]
      INSPECT = "${./geckoinspect.py}"
      APP_ID = "org.mozilla.firefox"
      BIN = "/run/current-system/sw/bin/firefox"
      CONTROL_PROF = "/tmp/vmtest-firefox-control.profile.json"
      CONTROL_BIN = "/tmp/vmtest-firefox-control"
      URL = "data:text/html,<title>flatnix</title><p>flatnix userns test</p>"
      # Gecko's names (prctl PR_SET_NAME, /proc/<pid>/comm) of its content
      # processes; the fork server's children keep its command line
      CONTENT = ("Web Content", "Isolated Web Co", "WebExtensions", "Privileged Cont", "file:// Content")
      failures: list[str] = []


      def soft(cond: bool, msg: str) -> None:
          if not cond:
              machine.log(f"FAIL: {msg}")
              failures.append(msg)


      def procs() -> list[dict]:
          return json.loads(sh(f"{PY} -I {INSPECT} /lib/firefox/firefox"))


      def table(ps: list[dict]) -> str:
          return "\n".join(
              "  {pid:>6} ppid={ppid:<6} {comm:<16} {kind:<10} seccomp={seccomp} filters={filters} nnp={noNewPrivs} "
              "user={u} pid={p} net={n} ipc={i} root={root} ({rootLink}) flatpakInfo={flatpakInfo} app={app}".format(
                  u=(x["ns"]["user"] or "")[-11:-1], p=(x["ns"]["pid"] or "")[-11:-1],
                  n=(x["ns"]["net"] or "")[-11:-1], i=(x["ns"]["ipc"] or "")[-11:-1], **x
              )
              for x in ps
          )


      def file_roots() -> set[str]:
          return set(sh(
              f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-bundle.crt "
              "/etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo /etc/fonts /etc/asound.conf /etc/alsa/conf.d"
          ).split())


      def dry_run(run: str, prof_path: str, tag: str) -> tuple[list[str], str]:
          out = alice_run(f"FLATNIX_DEBUG=1 {run} --profile {prof_path} --print-bwrap-args", f"/tmp/{tag}.err")
          err = sh(f"cat /tmp/{tag}.err")
          lines = out.splitlines()
          check(bool(lines) and lines[0].endswith("bwrap"), f"{tag}: argv[0] {lines[:1]}")
          return lines[1:], err


      def normalised(argv: list[str]) -> list[str]:
          # instance ids, fd numbers and other run-dependent numbers
          return [re.sub(r"[0-9]+", "N", a) for a in argv]


      def run_browser(bin_path: str, unit: str, tag: str) -> tuple[list[dict], dict, list[dict], str]:
          alice(f"rm -rf {HOME}/.var/app/{APP_ID}")
          alice(
              f"systemd-run --user --unit={unit} --property=Type=exec "
              f"{bin_path} --headless --new-instance '{URL}'"
          )
          tabs: list[dict] = []
          ps: list[dict] = []
          main = None
          stable = 0
          for _ in range(120):
              machine.sleep(1)
              ps = procs()
              mains = [x for x in ps if x["kind"] == "main" and x["app"] == APP_ID]
              main = min(mains, key=lambda x: x["pid"]) if mains else None
              tabs = [x for x in ps if x["comm"] in CONTENT]
              # Gecko enables its sandbox (and chroots) shortly after a
              # content process starts, and starts more of them for a
              # while: wait for three polls in a row in which every
              # content process has its filter
              ready = main is not None and tabs != [] and all(
                  int(t["filters"] or 0) > int(main["filters"] or 0) for t in tabs
              )
              stable = stable + 1 if ready else 0
              if stable >= 3:
                  break
          active = machine.execute(as_alice(f"systemctl --user is-active {unit}"))[1].strip()
          # MOZ_SANDBOX_LOGGING: Gecko's own account (without the BPF dumps)
          jlog = machine.execute(
              f"journalctl --no-pager -o cat _SYSTEMD_USER_UNIT={unit}.service | grep -E 'Sandbox|sandbox|namespace|chroot' "
              "| grep -v -E 'Sandbox: (policy for|rewriting|new policy|removing redundant|fixing)' | head -n 60"
          )[1]
          machine.log(f"{tag}: unit {active}\n{jlog}\n{tag}: processes\n{table(ps)}")
          check(tabs != [], f"{tag}: no web content process")
          if main is None:
              raise AssertionError(f"{tag}: no firefox main process with /.flatpak-info of {APP_ID}")
          return ps, main, tabs, jlog


      def stop(unit: str, tag: str) -> None:
          alice(f"systemctl --user stop {unit}")
          machine.sleep(3)
          left = procs()
          soft(left == [], f"{tag}: processes left after stop:\n{table(left)}")


      with subtest("session preconditions (sway, portals, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("profiles"):
              run, prof_path, _orig = wrapper_script(BIN)
              prof = read_json(prof_path)
              check(prof["appId"] == APP_ID, f"app id {prof['appId']}")
              check(prof["options"].get("userNamespaces") is True, f"options {prof['options']}")
              features = prof["permissions"]["context"].get("features", [])
              machine.log(f"firefox: features {features} layers {prof['match']['layers']}")
              manifest = read_json(store_root(prof_path) + "/nix-support/flatnix-manifest.json")
              grp = next(g for g in manifest["groups"] if g["appId"] == APP_ID)
              check(grp.get("userNamespaces") is True and grp.get("gecko") is True, f"manifest group {grp}")
              # the control: the same profile without the option
              ctl = dict(prof, options={k: v for k, v in prof["options"].items() if k != "userNamespaces"})
              machine.succeed(f"printf '%s\\n' {shlex.quote(json.dumps(ctl))} > {CONTROL_PROF} && chmod 644 {CONTROL_PROF}")
              machine.succeed(f"sed 's|{prof_path}|{CONTROL_PROF}|g' $(readlink -f {BIN}) > {CONTROL_BIN} && chmod 755 {CONTROL_BIN}")
              check(CONTROL_PROF in sh(f"cat {CONTROL_BIN}"), "control wrapper does not use the control profile")
              srun, sprof_path, _ = wrapper_script("/run/current-system/sw/bin/flatnix-vmtest-strict-check")
              sprof = read_json(sprof_path)
              check("userNamespaces" not in sprof["options"], f"strict app options {sprof['options']}")
              smanifest = read_json(store_root(sprof_path) + "/nix-support/flatnix-manifest.json")
              check(all("userNamespaces" not in g for g in smanifest["groups"]), "strict app marked userNamespaces")

          with subtest("dry runs: --disable-userns and the seccomp variant"):
              roots = file_roots()
              filt = "-".join([f for f in ("devel", "multiarch", "bluetooth", "canbus") if f in features] or ["base"])
              on, on_err = dry_run(run, prof_path, "on")
              off, off_err = dry_run(run, CONTROL_PROF, "off")
              on_names = [o for o, _ in parse_bwrap_argv(on)[0]]
              off_names = [o for o, _ in parse_bwrap_argv(off)[0]]
              machine.log(f"on: {[ln for ln in on_err.splitlines() if 'seccomp' in ln]}\noff: {[ln for ln in off_err.splitlines() if 'seccomp' in ln]}")
              check("--unshare-user" in on_names and "--disable-userns" not in on_names and "--assert-userns-disabled" not in on_names,
                    f"opted-in argv: {[n for n in on_names if 'user' in n]}")
              want_on = ("userns" if filt == "base" else filt + "-userns") + ".bpf"
              check(f"/{want_on}" in on_err, f"opted-in filter is not {want_on}:\n{on_err}")
              check("--unshare-user" in off_names and "--disable-userns" in off_names, f"control argv: {[n for n in off_names if 'user' in n]}")
              check(f"/{filt}.bpf" in off_err, f"control filter is not {filt}.bpf:\n{off_err}")
              # everything else of the sandbox is unchanged
              off_wo = list(off)
              off_wo.remove("--disable-userns")
              check(normalised(on) == normalised(off_wo),
                    "the opted-in argv differs from the control beyond --disable-userns:\n"
                    + "\n".join(f"  {a!r} != {b!r}" for a, b in zip(normalised(on), normalised(off_wo)) if a != b))
              allowed = allowed_store_paths(prof)
              ctx = prof["permissions"]["context"]
              check_bwrap_argv(off, APP_ID, allowed, roots, forbidden_store_roots(), ctx)
              # I3-I6 with the documented I4 exception
              on_i4 = list(on)
              on_i4.insert(on_i4.index("--unshare-user") + 1, "--disable-userns")
              check_bwrap_argv(on_i4, APP_ID, allowed, roots, forbidden_store_roots(), ctx)
              # an app without the option: as before
              sargv, serr = dry_run(srun, sprof_path, "strict")
              check_bwrap_argv(sargv, sprof["appId"], allowed_store_paths(sprof), roots, forbidden_store_roots(), sprof["permissions"]["context"])
              check("/base.bpf" in serr, f"strict app filter:\n{serr}")

          with subtest("with allowUserNamespaces: Gecko's namespaces and chroot"):
              ps, main, tabs, jlog = run_browser(BIN, "vmtest-ff-on", "on")
              check(main["seccomp"] == "2" and main["flatpakInfo"], f"main process {main}")
              machine.log(f"on: main Seccomp_filters {main['filters']}")
              for t in tabs:
                  tid = f"on: content process {t['pid']} ({t['comm']})"
                  soft(t["seccomp"] == "2" and t["noNewPrivs"] == "1", f"{tid}: Seccomp {t['seccomp']} NoNewPrivs {t['noNewPrivs']}")
                  soft(int(t["filters"] or 0) > int(main["filters"] or 0), f"{tid}: Seccomp_filters {t['filters']} not above the main process's {main['filters']} (Gecko's seccomp-bpf missing)")
                  for n in ("user", "net", "ipc"):
                      soft(t["ns"][n] != main["ns"][n], f"{tid}: in the main process's {n} namespace")
                  machine.log(f"{tid}: pid namespace {'own' if t['ns']['pid'] != main['ns']['pid'] else 'shared'}, NSpid {t['nspid']} (main {main['nspid']})")
                  soft(t["root"] is not None and t["root"] != main["root"], f"{tid}: root {t['root']} ({t['rootLink']}) is the main process's (no chroot)")
                  # README "Firefox-based browsers": a chrooted process has no
                  # /.flatpak-info under its /proc/<pid>/root
                  soft(not t["flatpakInfo"], f"{tid}: /.flatpak-info visible under its root")
              stop("vmtest-ff-on", "on")

          with subtest("control without the option: no namespaces of its own, still seccomp"):
              ps, main, tabs, jlog = run_browser(CONTROL_BIN, "vmtest-ff-off", "off")
              check(main["seccomp"] == "2" and main["flatpakInfo"], f"main process {main}")
              for t in tabs:
                  tid = f"off: content process {t['pid']} ({t['comm']})"
                  soft(t["seccomp"] == "2" and t["noNewPrivs"] == "1", f"{tid}: Seccomp {t['seccomp']} NoNewPrivs {t['noNewPrivs']}")
                  soft(int(t["filters"] or 0) > int(main["filters"] or 0), f"{tid}: Seccomp_filters {t['filters']} not above the main process's {main['filters']}")
                  for n in ("user", "net", "ipc"):
                      soft(t["ns"][n] == main["ns"][n], f"{tid}: own {n} namespace without the option")
                  soft(t["root"] == main["root"], f"{tid}: chrooted without the option")
                  soft(t["flatpakInfo"], f"{tid}: no /.flatpak-info")
              stop("vmtest-ff-off", "off")

          if failures:
              raise Exception("vm-userns failures:\n  " + "\n  ".join(failures))
    '';
}
