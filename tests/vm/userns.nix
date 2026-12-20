# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-userns: `apps.<name>.allowUserNamespaces` (docs/apps.md,
# "Firefox-based browsers"). firefox from the binary cache, wrapped by
# flatnix with the Flathub profile of org.mozilla.firefox (features=devel)
# and `apps.firefox.allowUserNamespaces = true`, run headless
# (`firefox --headless`, MOZ_SANDBOX_LOGGING=1) in the headless sway
# session:
#
#   * profile: options.userNamespaces, the manifest marks the group
#     (userNamespaces, gecko); a non-opted app (the strict test app) has
#     neither;
#   * dry runs: the opted-in argv has `--unshare-user` without
#     `--disable-userns` and the `devel-nsnomount` filter (namespaces and
#     chroot, no mount syscalls), and is otherwise the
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
#   * what an opted-in app can do itself (the strict test app's profile with
#     options.userNamespaces, its own python in the sandbox): create user,
#     mount and pid namespaces and chroot, but not mount (tmpfs), umount2
#     or pivot_root in them (`nsnomount` filter); in its own user and
#     network namespace NETLINK_ROUTE works, but NETLINK_NETFILTER,
#     IPT_SO_SET_REPLACE and io_uring are refused; the strict app itself
#     cannot create a user namespace at all.
#   * the PipeWire socket (nix-userns:pipewire layer): PipeWire runs in
#     alice's session; three generic test apps get their own entries in the
#     test's database (Flathub-style profiles that grant PipeWire's
#     sockets, `apps.<name>.appId`). With allowUserNamespaces the grants
#     (`xdg-run/pipewire-0:ro`, `xdg-run/pipewire-0-manager`) are withheld:
#     the profile has `!xdg-run/pipewire-0` and the layer, the manifest
#     lists the sockets, and inside there is no $XDG_RUNTIME_DIR/pipewire-0
#     and `pw-cli` reaches nothing. Without the option (control) the socket
#     is there and `pw-cli info 0` works. With the option and the socket
#     granted again in apps.<name>.permissions (read-only) it is there
#     again and `pw-cli info 0` works through the read-only bind.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;
  # A generic GUI app whose one bin/ entry runs its arguments as a
  # command, with pw-cli on PATH; one copy per pname (own profile)
  mkPwApp =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/share/applications
      cat > $out/bin/${pname} <<EOF
      #!${pkgs.bash}/bin/bash
      export PATH=${
        lib.makeBinPath [
          pkgs.bash
          pkgs.coreutils
          pkgs.pipewire
        ]
      }
      exec "\$@"
      EOF
      chmod 0755 $out/bin/${pname}
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Terminal=false
      Categories=AudioVideo;
      EOF
    '';
  # Flathub-style profiles that grant PipeWire's sockets, as entries of
  # the test's database (so that the test does not follow Flathub's data):
  # read-only, as for many Flathub apps, plus the manager socket for the
  # opted-in app
  pwApps = {
    on = {
      pkg = mkPwApp "flatnix-vmtest-pw-on";
      appId = "io.example.PwUsernsOn";
      filesystems = [
        "xdg-run/pipewire-0:ro"
        "xdg-run/pipewire-0-manager"
      ];
    };
    off = {
      pkg = mkPwApp "flatnix-vmtest-pw-off";
      appId = "io.example.PwUsernsOff";
      filesystems = [ "xdg-run/pipewire-0" ];
    };
    regrant = {
      pkg = mkPwApp "flatnix-vmtest-pw-regrant";
      appId = "io.example.PwUsernsRegrant";
      filesystems = [ "xdg-run/pipewire-0" ];
    };
  };
  baseDb = pkgs.callPackage ../../db { };
  pwEntries = lib.mapAttrs' (
    _: a:
    lib.nameValuePair a.appId {
      arches = [
        "x86_64"
        "aarch64"
      ];
      context = {
        devices = [ "dri" ];
        inherit (a) filesystems;
        shared = [ "ipc" ];
        sockets = [ "wayland" ];
      };
    }
  ) pwApps;
  # the flake's database with those entries added
  testDb =
    pkgs.runCommand "flatnix-vmtest-db-pipewire"
      {
        nativeBuildInputs = [ pkgs.jq ];
        extra = builtins.toJSON pwEntries;
        passAsFile = [ "extra" ];
        passthru = {
          inherit (baseDb) meta';
          permissions = baseDb.permissions // pwEntries;
        };
      }
      ''
        mkdir -p $out/share/flatnix
        for f in ${baseDb}/share/flatnix/*.json; do
          [ "$(basename "$f")" = flathub-permissions.json ] || cp "$f" $out/share/flatnix/
        done
        jq --slurpfile extra "$extraPath" '. + $extra[0]' \
          ${baseDb}/share/flatnix/flathub-permissions.json \
          > $out/share/flatnix/flathub-permissions.json
      '';
in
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
        database = testDb;
        apps = {
          firefox = {
            allowUserNamespaces = true;
            environment.MOZ_SANDBOX_LOGGING = "1";
          };
          flatnix-vmtest-pw-on = {
            inherit (pwApps.on) appId;
            allowUserNamespaces = true;
          };
          flatnix-vmtest-pw-off = { inherit (pwApps.off) appId; };
          flatnix-vmtest-pw-regrant = {
            inherit (pwApps.regrant) appId;
            allowUserNamespaces = true;
            permissions = [ "--filesystem=xdg-run/pipewire-0:ro" ];
          };
        };
      };
      environment.systemPackages = [
        pkgs.firefox
        common.strictApp
      ]
      ++ map (a: a.pkg) (lib.attrValues pwApps);
      services.pipewire.enable = true;
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      import textwrap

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
      # the content processes that render the page (URL): the readiness
      # wait requires one, so the namespace checks always cover it
      PAGE = ("Web Content", "Isolated Web Co", "file:// Content")
      STRICT_USERNS_PROF = "/tmp/vmtest-strict-userns.profile.json"
      # run inside a sandbox: what the process can do in a new user+mount
      # namespace of its own (mount, umount2 and pivot_root with real or
      # NULL arguments: EPERM from seccomp, else the kernel's answer)
      NSPROBE = r"""
      import ctypes, errno, json, os, platform, socket
      libc = ctypes.CDLL(None, use_errno=True)
      libc.syscall.restype = ctypes.c_long
      PIVOT = {"x86_64": 155, "aarch64": 41}[platform.machine()]
      NEWUSER, NEWNS, NEWPID, NEWNET = 0x10000000, 0x00020000, 0x20000000, 0x40000000
      def en(rc):
          return "ok" if rc == 0 else errno.errorcode.get(ctypes.get_errno(), "?")
      def child(fn):
          r, w = os.pipe()
          pid = os.fork()
          if pid == 0:
              os.close(r)
              try:
                  out = fn()
              except Exception as e:
                  out = "EXC:" + repr(e)
              os.write(w, out.encode())
              os._exit(0)
          os.close(w)
          out = os.read(r, 512).decode()
          os.close(r)
          os.waitpid(pid, 0)
          return out
      def in_ns(op):
          def f():
              uid, gid = os.getuid(), os.getgid()
              ctypes.set_errno(0)
              if libc.unshare(NEWUSER | NEWNS) != 0:
                  return "unshare_" + en(-1)
              for k, v in (("setgroups", "deny"), ("uid_map", f"0 {uid} 1"), ("gid_map", f"0 {gid} 1")):
                  with open(f"/proc/self/{k}", "w") as fh:
                      fh.write(v)
              ctypes.set_errno(0)
              return en(op())
          return f
      def in_netns(op):
          # in a new user+network namespace, where the process holds
          # CAP_NET_ADMIN: "ok" or the errno of op
          def f():
              ctypes.set_errno(0)
              if libc.unshare(NEWUSER | NEWNET) != 0:
                  return "unshare_" + en(-1)
              try:
                  op()
                  return "ok"
              except OSError as e:
                  return errno.errorcode.get(e.errno, "?")
          return f
      def ipt_replace():
          # IPT_SO_SET_REPLACE with a value too short to change anything
          with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
              s.setsockopt(0, 64, b"\0" * 8)
      print(json.dumps({
          "mount_tmpfs": child(in_ns(lambda: libc.mount(b"none", b"/tmp", b"tmpfs", 0, None))),
          "umount2_proc": child(in_ns(lambda: libc.umount2(b"/proc", 2))),
          "pivot_root": child(in_ns(lambda: libc.syscall(ctypes.c_long(PIVOT), ctypes.c_long(0), ctypes.c_long(0)))),
          "chroot": child(in_ns(lambda: libc.chroot(b"/"))),
          "unshare_user_pid": child(lambda: (ctypes.set_errno(0), en(libc.unshare(NEWUSER | NEWPID)))[1]),
          "nl_netfilter": child(in_netns(lambda: socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 12).close())),
          "ipt_replace": child(in_netns(ipt_replace)),
          "nl_route": child(in_netns(lambda: socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 0).close())),
          # io_uring_setup(1, NULL): EFAULT when permitted
          "io_uring_setup": child(lambda: (ctypes.set_errno(0), en(libc.syscall(ctypes.c_long(425), ctypes.c_long(1), ctypes.c_long(0))))[1]),
      }))
      """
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
              machine.sleep(1)  # sleep-ok: the poll interval (three stable polls in a row, below)
              ps = procs()
              mains = [x for x in ps if x["kind"] == "main" and x["app"] == APP_ID]
              main = min(mains, key=lambda x: x["pid"]) if mains else None
              tabs = [x for x in ps if x["comm"] in CONTENT]
              # Gecko enables its sandbox (and chroots) shortly after a
              # content process starts, and starts more of them for a
              # while: wait for three polls in a row in which every
              # content process has its filter
              ready = main is not None and any(t["comm"] in PAGE for t in tabs) and all(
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
          check(any(t["comm"] in PAGE for t in tabs), f"{tag}: no content process for the page ({', '.join(PAGE)})")
          if main is None:
              raise AssertionError(f"{tag}: no firefox main process with /.flatpak-info of {APP_ID}")
          return ps, main, tabs, jlog


      def stop(unit: str, tag: str) -> None:
          alice(f"systemctl --user stop {unit}")
          left = wait_gone(procs)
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
              srun, sprof_path, _sorig = wrapper_script("/run/current-system/sw/bin/flatnix-vmtest-strict-check")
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
              # GUI apps get `nsnomount` (no mount syscalls), not the cli
              # sandbox's `userns`
              want_on = ("nsnomount" if filt == "base" else filt + "-nsnomount") + ".bpf"
              check(f"/{want_on}" in on_err, f"opted-in filter is not {want_on}:\n{on_err}")
              check("-userns.bpf" not in on_err and "/userns.bpf" not in on_err, f"opted-in GUI app uses the cli userns filter:\n{on_err}")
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

          with subtest("an opted-in app: namespaces and chroot, no mount syscalls"):
              # the strict app's profile with the option: a generic app,
              # nothing Gecko-specific; its own python (in its closure)
              # runs NSPROBE in the sandbox
              sorig_text = sh(f"cat {_sorig}")
              pym = re.search(r"exec (\S+/bin/python3)", sorig_text)
              check(pym is not None, f"no python in {_sorig}:\n{sorig_text}")
              spy = pym.group(1) if pym else "python3"
              sopt = dict(sprof, options=dict(sprof["options"], userNamespaces=True))
              machine.succeed(f"printf '%s\\n' {shlex.quote(json.dumps(sopt))} > {STRICT_USERNS_PROF} && chmod 644 {STRICT_USERNS_PROF}")
              code = shlex.quote(textwrap.dedent(NSPROBE))
              _a, uerr = dry_run(srun, STRICT_USERNS_PROF, "strict-userns")
              check("/nsnomount.bpf" in uerr, f"opted-in strict app filter:\n{uerr}")
              on_res = json.loads(alice_run(f"{srun} --profile {STRICT_USERNS_PROF} -- {spy} -I -c {code}", "/tmp/nsprobe-on.err").strip().splitlines()[-1])
              off_res = json.loads(alice_run(f"{srun} --profile {sprof_path} -- {spy} -I -c {code}", "/tmp/nsprobe-off.err").strip().splitlines()[-1])
              machine.log(f"opted-in strict app: {on_res}\nstrict app: {off_res}")
              check(on_res["chroot"] == "ok", f"opted-in: chroot in its own namespaces: {on_res}")
              check(on_res["unshare_user_pid"] == "ok", f"opted-in: user+pid namespace: {on_res}")
              for k in ("mount_tmpfs", "umount2_proc", "pivot_root"):
                  check(on_res[k] == "EPERM", f"opted-in: {k} in its own namespaces is not EPERM: {on_res}")
              # netfilter configuration is refused in its own network
              # namespace; NETLINK_ROUTE (loopback set-up) is not
              check(on_res["nl_netfilter"] == "EAFNOSUPPORT", f"opted-in: NETLINK_NETFILTER in its own namespaces: {on_res}")
              check(on_res["ipt_replace"] == "EPERM", f"opted-in: IPT_SO_SET_REPLACE in its own namespaces: {on_res}")
              check(on_res["nl_route"] == "ok", f"opted-in: NETLINK_ROUTE in its own namespaces: {on_res}")
              # io_uring is refused (seccomp does not see requests made
              # through a ring); the strict app's Flatpak filter permits it
              check(on_res["io_uring_setup"] == "ENOSYS", f"opted-in: io_uring_setup: {on_res}")
              check(off_res["io_uring_setup"] == "EFAULT", f"strict app: io_uring_setup: {off_res}")
              for k in ("mount_tmpfs", "umount2_proc", "pivot_root", "chroot", "nl_netfilter", "ipt_replace", "nl_route"):
                  check(off_res[k] == "unshare_EPERM", f"strict app: {k}: a user namespace was created: {off_res}")
              check(off_res["unshare_user_pid"] == "EPERM", f"strict app: user+pid namespace: {off_res}")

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
                  # docs/apps.md, "Firefox-based browsers": a chrooted
                  # process has no /.flatpak-info under its /proc/<pid>/root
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

          with subtest("PipeWire socket: withheld with the option, granted again by the user"):
              PW_SCRIPT = (
                  'test -S "$XDG_RUNTIME_DIR/pipewire-0" && echo PW0=yes; '
                  'test -e "$XDG_RUNTIME_DIR/pipewire-0-manager" && echo PWM=yes; '
                  "timeout 20 pw-cli info 0; echo PW_RC=$?"
              )
              machine.wait_until_succeeds(as_alice('test -S "$XDG_RUNTIME_DIR/pipewire-0"'), timeout=60)
              host_pw = alice_run(f"{PW_SCRIPT}", "/tmp/pw-host.err")
              check("PipeWire:Interface:Core" in host_pw, f"host: pw-cli info 0 failed:\n{host_pw}")
              pw = {}
              for tag, app_id in (("on", "${pwApps.on.appId}"), ("off", "${pwApps.off.appId}"), ("regrant", "${pwApps.regrant.appId}")):
                  pbin = f"/run/current-system/sw/bin/flatnix-vmtest-pw-{tag}"
                  _r, ppath, _o = wrapper_script(pbin)
                  pprof = read_json(ppath)
                  pgrp = next(g for g in read_json(store_root(ppath) + "/nix-support/flatnix-manifest.json")["groups"] if g["appId"] == app_id)
                  out = alice_run(f"{pbin} bash -c {shlex.quote(PW_SCRIPT)}", f"/tmp/pw-{tag}.err")
                  machine.log(f"pw-{tag}: {pprof['appId']} layers={pprof['match']['layers']} "
                              f"filesystems={pprof['permissions']['context'].get('filesystems')} "
                              f"withheld={pgrp.get('userNamespacesWithheld')}\n{out}")
                  check(pprof["appId"] == app_id and pprof["match"]["layers"][0] == f"flathub:{app_id}", f"pw-{tag}: {pprof['appId']} {pprof['match']['layers']}")
                  pw[tag] = (pprof, pgrp, out)
              # the control: the Flathub grant as it is, and PipeWire reachable
              prof_off, grp_off, out_off = pw["off"]
              fs_off = prof_off["permissions"]["context"].get("filesystems", [])
              check("xdg-run/pipewire-0" in fs_off, f"control: Flathub profile lost its grant: {fs_off}")
              check("nix-userns:pipewire" not in prof_off["match"]["layers"] and "userNamespacesWithheld" not in grp_off,
                    f"control: {prof_off['match']['layers']} {grp_off}")
              check("PW0=yes" in out_off and "PipeWire:Interface:Core" in out_off, f"control: no PipeWire inside:\n{out_off}")
              # with the option: withheld (Flathub grants it read-only)
              prof_on, grp_on, out_on = pw["on"]
              fs_on = prof_on["permissions"]["context"].get("filesystems", [])
              check(prof_on["options"].get("userNamespaces") is True, f"opted-in: options {prof_on['options']}")
              check(prof_on["match"]["layers"][1:2] == ["nix-userns:pipewire"], f"opted-in: layers {prof_on['match']['layers']}")
              check("!xdg-run/pipewire-0" in fs_on and "xdg-run/pipewire-0:ro" not in fs_on, f"opted-in: filesystems {fs_on}")
              check("!xdg-run/pipewire-0-manager" in fs_on and "xdg-run/pipewire-0-manager" not in fs_on, f"opted-in: filesystems {fs_on}")
              check(grp_on.get("userNamespacesWithheld") == ["xdg-run/pipewire-0", "xdg-run/pipewire-0-manager"], f"opted-in: manifest {grp_on}")
              check(not any(f.startswith("xdg-run/pipewire-0") for f in grp_on.get("userNamespacesIdentity", [])), f"opted-in: identity grants {grp_on}")
              check(any(d.get("value") == "xdg-run/pipewire-0" and "allowUserNamespaces" in d.get("reason", "") for d in prof_on["match"]["dropped"]),
                    f"opted-in: dropped {prof_on['match']['dropped']}")
              check("PW0=yes" not in out_on and "PWM=yes" not in out_on, f"opted-in: PipeWire socket inside:\n{out_on}")
              check("PipeWire:Interface:Core" not in out_on, f"opted-in: reached PipeWire:\n{out_on}")
              # with the option and the user's read-only grant: back, and a
              # read-only bind does not stop connect()
              prof_rg, grp_rg, out_rg = pw["regrant"]
              fs_rg = prof_rg["permissions"]["context"].get("filesystems", [])
              check(prof_rg["match"]["layers"][1:3] == ["nix-userns:pipewire", "module:apps.flatnix-vmtest-pw-regrant"],
                    f"re-grant: layers {prof_rg['match']['layers']}")
              check("xdg-run/pipewire-0:ro" in fs_rg, f"re-grant: filesystems {fs_rg}")
              check("userNamespacesWithheld" not in grp_rg and "xdg-run/pipewire-0:ro" in grp_rg.get("userNamespacesIdentity", []),
                    f"re-grant: manifest {grp_rg}")
              check("PW0=yes" in out_rg and "PipeWire:Interface:Core" in out_rg, f"re-grant: no PipeWire inside:\n{out_rg}")
              check("PWM=yes" not in out_off + out_rg, "pipewire-0-manager visible without a grant")

          if failures:
              raise Exception("vm-userns failures:\n  " + "\n  ".join(failures))
    '';
}
