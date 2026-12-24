# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-fhs-env: FHS mode (architecture.md 5.10). buildFHSEnv packages exec their
# own bubblewrap, which cannot run inside flatnix (no user namespaces);
# flatnix builds their FHS root inside its single sandbox instead; each
# launcher runs flatnix's init script (builds the root's ld.so.cache) and
# then that launcher's own /init (sources the root's /etc/profile, execs its
# runScript). Everything runs offline.
#
#   * flatnix-vmtest-fhs: a steam-run-style multi-arch buildFHSEnv
#     (`runScript` runs its arguments; 32-bit zlib in /usr/lib32, a 32-bit
#     test program without RPATH whose interpreter is /lib/ld-linux.so.2,
#     the VM test app's checker) with a desktop entry, so the module wraps
#     it from systemPackages like a GUI app (as it would Steam);
#   * flatnix-vmtest-fhs-nomulti: the same root with `--disallow=multiarch`;
#   * flatnix-vmtest-fhs-two: two launchers (bubblewrap scripts) that share
#     one FHS root but have different runScripts; its desktop entry names
#     the first by its absolute path ($out/bin/<name>);
#   * flatnix-vmtest-fhs-wrapprog and flatnix-vmtest-fhs-wrapbin: a
#     buildFHSEnv whose launcher is wrapped again with wrapProgram (the
#     shell wrapper of makeWrapper, as appimageTools packages that set or
#     unset variables do) or makeBinaryWrapper: bin/<name> execs
#     bin/.<name>-wrapped, a link to the bubblewrap script;
#   * steam-run (nixpkgs' steam-run-free, the FHS root of Steam without
#     Steam), forced with extraPackagesToWrap since it has no desktop entry.
#
# Checks: the profile (fhs section, multiarch layer, each launcher runs a
# script (source the init, then its own /init),
# the package's bubblewrap script, bubblewrap and container-init outside the
# closure; the manifest and the report flag every dropped bubblewrap option
# and the multiarch grant); the dry run obeys the invariants (with FHS mode's two
# exceptions) and has no host /etc (/.host-etc) and no host directory
# binds; the 32-bit program finds libc and libz through the in-sandbox
# ld.so.cache and its i386 syscalls pass the multiarch filter; the checker
# passes the common sandbox checks from inside the FHS root; without
# multiarch the 32-bit program dies of SIGSYS while the 64-bit side works,
# and the launcher names the multiarch grant and keeps its log of that start;
# steam-run runs the 32-bit program from the app's data directory; each of
# the two launchers runs its own runScript inside the sandbox, also when the
# desktop entry names it by its absolute path; a wrapper (shell or binary)
# around a launcher reaches that launcher's init through the path of the
# bubblewrap script, with the wrapper's variables set.
#
# Not covered (needs the network or real hardware): Steam itself (its
# bootstrapper downloads the client), see tests/vm/README.md.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  # 32-bit, no RPATH, interpreter /lib/ld-linux.so.2: it runs only where an
  # FHS root and its ld.so.cache provide ld-linux, libc and libz.
  hello32 = pkgs.pkgsi686Linux.stdenv.mkDerivation {
    name = "flatnix-vmtest-hello32";
    src = ./hello32.c;
    dontUnpack = true;
    buildInputs = [ pkgs.pkgsi686Linux.zlib ];
    nativeBuildInputs = [
      pkgs.buildPackages.patchelf
      pkgs.buildPackages.removeReferencesTo
    ];
    buildPhase = "$CC -O2 -o hello32 $src -lz";
    installPhase = "install -Dm755 hello32 $out/bin/flatnix-vmtest-hello32";
    dontPatchELF = true;
    postFixup = ''
      patchelf --set-interpreter /lib/ld-linux.so.2 --remove-rpath $out/bin/flatnix-vmtest-hello32
      remove-references-to -t ${pkgs.pkgsi686Linux.stdenv.cc.libc} -t ${pkgs.pkgsi686Linux.zlib} \
        -t ${pkgs.pkgsi686Linux.stdenv.cc.cc.lib} -t $out $out/bin/flatnix-vmtest-hello32
    '';
    allowedReferences = [ ];
  };

  fhsApp = common.mkTestApp {
    pname = "flatnix-vmtest-fhsapp";
    desktopId = "flatnix-vmtest-fhsapp";
  };

  mkEnv =
    name:
    pkgs.buildFHSEnv {
      inherit name;
      multiArch = true;
      targetPkgs = _: [
        hello32
        fhsApp
      ];
      multiPkgs = p: [ p.zlib ];
      # as steam-run: run the arguments inside the FHS root
      runScript = pkgs.writeShellScript "${name}-run" ''exec "$@"'';
      # a package-chosen sandbox option flatnix must not apply (CHECK)
      extraBwrapArgs = [ "--bind /srv /srv" ];
      extraInstallCommands = ''
        mkdir -p $out/share/applications
        printf '[Desktop Entry]\nType=Application\nName=${name}\nExec=${name} %%F\n' \
          > $out/share/applications/${name}.desktop
      '';
    };
  fhsEnv = mkEnv "flatnix-vmtest-fhs";
  noMultiEnv = mkEnv "flatnix-vmtest-fhs-nomulti";

  # Two launchers of one FHS root (same name and packages: one rootfs) with
  # different runScripts; -a links -b's launcher into its bin/.
  mkTwo =
    x: extra:
    pkgs.buildFHSEnv {
      name = "flatnix-vmtest-fhs-two";
      executableName = "flatnix-vmtest-fhs-two-${x}";
      targetPkgs = _: [ fhsApp ];
      runScript = pkgs.writeShellScript "flatnix-vmtest-fhs-two-run-${x}" ''
        echo "runscript=${x}"
        exec "$@"
      '';
      extraInstallCommands = extra;
    };
  twoB = mkTwo "b" "";
  twoEnv = mkTwo "a" ''
    ln -s ${twoB}/bin/flatnix-vmtest-fhs-two-b $out/bin/flatnix-vmtest-fhs-two-b
    mkdir -p $out/share/applications
    # the launcher by its absolute path, as nixpkgs packages write it
    printf '[Desktop Entry]\nType=Application\nName=two\nExec=%s %%F\n' \
      "$out/bin/flatnix-vmtest-fhs-two-a" > $out/share/applications/flatnix-vmtest-fhs-two.desktop
  '';

  # wrapProgram over the launcher: bin/<name> (the wrapper) execs
  # bin/.<name>-wrapped, the link to the bubblewrap script
  mkWrapped =
    name: wrapper:
    pkgs.buildFHSEnv {
      inherit name;
      targetPkgs = _: [ fhsApp ];
      runScript = pkgs.writeShellScript "${name}-run" ''
        echo "runscript=${name} wrapped=''${FLATNIX_VMTEST_WRAPPED-unset}"
        exec "$@"
      '';
      nativeBuildInputs = [ wrapper ];
      extraInstallCommands = ''
        wrapProgram $out/bin/${name} --set FLATNIX_VMTEST_WRAPPED yes
        mkdir -p $out/share/applications
        printf '[Desktop Entry]\nType=Application\nName=${name}\nExec=${name} %%F\n' \
          > $out/share/applications/${name}.desktop
      '';
    };
  wrapProg = mkWrapped "flatnix-vmtest-fhs-wrapprog" pkgs.makeWrapper;
  wrapBin = mkWrapped "flatnix-vmtest-fhs-wrapbin" pkgs.makeBinaryWrapper;
in
{
  name = "flatnix-fhs-env";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        apps.flatnix-vmtest-fhs-nomulti.permissions = [ "--disallow=multiarch" ];
        apps.flatnix-vmtest-fhs-nomulti.envPassthrough = common.probeEnv;
        # no desktop entry and in the built-in excludes: wrapped on request
        extraPackagesToWrap = [ pkgs.steam-run-free ];
      };
      environment.systemPackages = [
        fhsEnv
        noMultiEnv
        twoEnv
        wrapProg
        wrapBin
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        report =
          let
            r = nodes.machine.system.build.flatnixReport or null;
          in
          if r == null then null else "${r}";
      }
      // common.nodeCfg nodes
    )
    + ''
      FHS = "/run/current-system/sw/bin/flatnix-vmtest-fhs"
      NOMULTI = "/run/current-system/sw/bin/flatnix-vmtest-fhs-nomulti"
      SRUN = "/run/current-system/sw/bin/steam-run"
      TWO = "/run/current-system/sw/bin/flatnix-vmtest-fhs-two-"
      WRAPPED = {
          "wrapprog": ("/run/current-system/sw/bin/flatnix-vmtest-fhs-wrapprog", "${wrapProg}"),
          "wrapbin": ("/run/current-system/sw/bin/flatnix-vmtest-fhs-wrapbin", "${wrapBin}"),
      }
      HELLO32 = "${hello32}/bin/flatnix-vmtest-hello32"
      SIGSYS = 31


      def hello(out: str) -> dict:
          lines = [ln for ln in out.splitlines() if ln.startswith("{")]
          check(lines != [], f"no output from the 32-bit program:\n{out}")
          return json.loads(lines[-1])


      def file_roots() -> set:
          return set(sh(
              f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-bundle.crt "
              "/etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo /etc/fonts /etc/asound.conf /etc/alsa/conf.d"
          ).split())


      MULTI_CHECK = "CHECK: FHS multi-arch root. The multiarch seccomp filter is on"
      DROP_CHECK = "CHECK: FHS mode. The package's own bubblewrap options are not applied"


      def manifest(prof_path: str) -> dict:
          return read_json(prof_path.split("/share/flatnix/")[0] + "/nix-support/flatnix-manifest.json")


      def report_line(app_id: str) -> str:
          lines = [ln for ln in report_entries(sh(f"cat {CFG['report']}/report.txt")) if ln.split()[:1] == [app_id]]
          check(len(lines) == 1, f"report lines for {app_id}: {lines}")
          return lines[0]


      def launcher_init(orig: str, fhs: dict, closure: list) -> str:
          """The launcher's own /init whose commands its script runs after
          sourcing flatnix's init."""
          text = sh(f"cat {orig}").splitlines()
          pinit = [ln.split(": ", 1)[1] for ln in text if ln.startswith("# /init: ")]
          check(len(pinit) == 1 and f"source {fhs['init']}" in text, f"{orig}: {text}")
          check(store_root(orig) in closure and pinit[0] in closure, f"{orig} or {pinit} outside the closure")
          return pinit[0]


      def fhs_profile(bin_path: str) -> tuple:
          run, prof_path, orig = wrapper_script(bin_path)
          prof = read_json(prof_path)
          fhs = prof["fhs"]
          machine.log(f"{bin_path}: fhs {json.dumps(fhs, indent=1)}")
          check(fhs.get("rootfs", "").endswith("-fhsenv-rootfs"), f"no FHS root: {fhs}")
          check(orig in prof["command"]["binaries"].values(), f"wrapper runs {orig}, not a launcher init")
          closure = sh(f"cat {prof['storeClosure']}").split()
          check(fhs["rootfs"] in closure and store_root(fhs["init"]) in closure, "root or init outside the closure")
          # source <init>, then the launcher's own /init (sources the root's profile)
          pinit = launcher_init(orig, fhs, closure)
          check("source /etc/profile" in sh(f"cat {pinit}"), f"{pinit} is not a buildFHSEnv /init")
          for name in closure:
              base = name.split("-", 1)[1]
              check(
                  not base.startswith("bubblewrap-") and not base.endswith("-bwrap") and base != "container-init",
                  f"{name} in the closure: the package's own bubblewrap never runs in FHS mode",
              )
          # 64- and 32-bit glibc for multi-arch roots
          check(len(fhs.get("glibcEtc", [])) == (2 if fhs["multiArch"] else 1), f"glibc/etc: {fhs.get('glibcEtc')}")
          sh(f"{run} --check-profile {prof_path}")
          return run, prof_path, prof


      def dry_run(run: str, prof_path: str, prof: dict) -> list:
          argv = alice(f"{run} --profile {prof_path} --print-bwrap-args").splitlines()
          check_bwrap_argv(
              argv[1:], prof["appId"], allowed_store_paths(prof), file_roots(),
              forbidden_store_roots(), prof["permissions"]["context"], prof["fhs"],
          )
          ops, _ = parse_bwrap_argv(argv[1:])
          rootfs = prof["fhs"]["rootfs"]
          for o, a in ops:
              joined = " ".join(a)
              # nixpkgs' FHS bwrap binds the host /etc at /.host-etc, links
              # /etc/static, /etc/nix, /etc/shadow, ... and binds every host
              # top-level directory: none of it in FHS mode
              check("/.host-etc" not in joined, f"{o} {joined}")
              if o in ("--bind", "--ro-bind", "--dev-bind") and a[1].startswith("/etc/"):
                  src = a[0]
                  check(
                      src.startswith(rootfs + "/etc/") or src.startswith("/nix/store/")
                      or src in ("/etc/machine-id", "/etc/resolv.conf", "/etc/hosts", "/etc/host.conf", "/etc/gai.conf"),
                      f"host /etc entry in the sandbox: {o} {joined}",
                  )
              if o == "--symlink" and a[1].startswith("/etc/"):
                  check(not a[0].startswith(("/.host-etc", "/etc/static")), f"--symlink {joined}")
              if o in ("--bind", "--ro-bind"):
                  check(a[0] not in ("/home", "/srv", "/mnt", "/opt", "/root", "/var"), f"host directory bound: {o} {joined}")
          names = {a[1] for o, a in ops if o in ("--ro-bind", "--symlink") and len(a) == 2}
          want = {"/usr", "/lib", "/lib64", "/bin"} | ({"/lib32"} if prof["fhs"]["multiArch"] else set())
          check(want <= names, f"FHS root entries missing: {sorted(names)}")
          check(("--ro-bind", [f"{rootfs}/etc/profile", "/etc/profile"]) in ops or
                any(o == "--symlink" and a[1] == "/etc/profile" for o, a in ops), "no /etc/profile from the root")
          check(not any(a and a[-1] == "/etc/passwd" and o != "--ro-bind-data" for o, a in ops), "/etc/passwd from the root")
          check(("--tmpfs", ["/run/flatnix/fhs"]) in ops, "no writable /run/flatnix/fhs")
          return ops


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("FHS profile: root, init, multiarch, no nested bubblewrap"):
              run, prof_path, prof = fhs_profile(FHS)
              check(prof["command"]["default"] == [wrapper_script(FHS)[2]], f"default {prof['command']['default']}")
              APP = prof["appId"]
              check(APP == "org.flatnix.flatnix-vmtest-fhs", f"app id {APP}")
              check("nix-fhs:multiarch" in prof["match"]["layers"], f"layers {prof['match']['layers']}")
              check("multiarch" in prof["permissions"]["context"]["features"], "no multiarch feature")
              check(prof["fhs"]["multiArch"] is True, "multiArch")
              dropped = prof["fhs"].get("dropped", [])
              check(any("--bind /srv /srv" in d and "not applied" in d for d in dropped), f"dropped {dropped}")
              man = manifest(prof_path)
              g = man["groups"][0]
              check(man["decision"] == "wrapped" and g["fhs"]["check"] is True, f"manifest {man}")
              # the root's metadata turned the multiarch filter on, which also
              # stops socket-family filtering: the report says so
              check(g["fhs"]["multiarchFilter"] is True, f"manifest {g['fhs']}")
              line = report_line(APP)
              check(MULTI_CHECK in line and DROP_CHECK in line, f"report: {line}")

          with subtest("FHS dry run: invariants, no host /etc, no host directories"):
              ops = dry_run(run, prof_path, prof)
              check(("--remount-ro", [prof["fhs"]["glibcEtc"][0]]) in ops, "glibc/etc not read-only")
              check(not any(o == "--bind" and a[1] == "/srv" for o, a in ops), "package extraBwrapArgs applied")

          with subtest("32-bit program through the FHS root's ld.so.cache"):
              out = alice_run(f"{FHS} /usr/bin/flatnix-vmtest-hello32", "/tmp/fhs-hello.err")
              h = hello(out)
              machine.log(f"hello32: {h}")
              check(h["ptr"] == 4, f"not a 32-bit process: {h}")
              check(h["zlib"].startswith("1."), f"zlib {h}")
              # inside the sandbox: its own pid namespace, identity, seccomp
              st = alice_run(
                  f"{FHS} sh -c 'cat /.flatpak-info; grep -E \"^(Seccomp|NoNewPrivs|CapEff):\" /proc/self/status;"
                  " echo pid=$$; ls -l /etc/ld.so.cache /run/flatnix/fhs/ld.so.cache;"
                  " readlink /lib64/ld-linux.so.2; test ! -e /.host-etc && echo no-host-etc;"
                  " test ! -e /etc/static && echo no-etc-static'",
                  "/tmp/fhs-st.err",
              )
              machine.log(st)
              check(f"name={APP}" in st, "/.flatpak-info of another app")
              check("Seccomp:\t2" in st and "NoNewPrivs:\t1" in st, "no seccomp / NoNewPrivs")
              check("CapEff:\t0000000000000000" in st, "capabilities")
              check("no-host-etc" in st and "no-etc-static" in st, "host /etc visible")
              check("/etc/ld.so.cache -> /run/flatnix/fhs/ld.so.cache" in st, "ld.so.cache link")
              # both architectures in the cache (64-bit ldconfig -p reads both)
              cache = alice_run(f"{FHS} sh -c 'ldconfig -p -C /run/flatnix/fhs/ld.so.cache | grep libz.so.1'", "/tmp/fhs-cache.err")
              machine.log(cache)
              check("x86-64" in cache and "lib32/libz.so.1" in cache, f"libz entries:\n{cache}")

          with subtest("checker inside the FHS root: common sandbox checks"):
              res = run_checker(f"{FHS} /usr/bin/flatnix-vmtest-fhsapp-check")
              check_common_sandbox(res, None, APP, prof)
              check(res["interfaces"] == ["lo"], f"strict profile shares the network: {res['interfaces']}")

          with subtest("without multiarch: i386 dies of SIGSYS, 64-bit works"):
              nrun, nprof_path, nprof = fhs_profile(NOMULTI)
              check("multiarch" not in nprof["permissions"]["context"]["features"], "multiarch not removed")
              check("nix-fhs:multiarch" in nprof["match"]["layers"], "layer missing")
              # removed by the user: no multiarch CHECK
              check(manifest(nprof_path)["groups"][0]["fhs"]["multiarchFilter"] is False, "multiarchFilter")
              check(MULTI_CHECK not in report_line(nprof["appId"]), "multiarch CHECK after --disallow=multiarch")
              dry_run(nrun, nprof_path, nprof)
              st, out = machine.execute(as_alice(f"{NOMULTI} /usr/bin/flatnix-vmtest-hello32 2>/tmp/nomulti.err"))
              machine.log(f"nomulti hello32: exit {st} {out} {sh('cat /tmp/nomulti.err')}")
              check(st == 128 + SIGSYS, f"32-bit program without the multiarch filter: exit {st}")
              # the 64-bit ldconfig built the cache when the 32-bit one could not run
              out = alice_run(f"{NOMULTI} sh -c 'test -s /run/flatnix/fhs/ld.so.cache && echo cache-ok'", "/tmp/nomulti2.err")
              check("cache-ok" in out, "no ld.so.cache without multiarch")
              probe = run_probe(f"{NOMULTI} /usr/bin/flatnix-vmtest-fhsapp-probe")
              check_syscalls(probe, [])
              for n in ("user", "pid", "mnt"):
                  check(probe["namespaces"][n].get("unshared") is True, f"namespace {n}")

          with subtest("failed start: SIGSYS names multiarch, the launcher log is kept"):
              # the hello32 start of the subtest above died of SIGSYS
              err = sh("cat /tmp/nomulti.err")
              advice = [ln for ln in err.splitlines() if "Likely cause:" in ln]
              check(len(advice) == 1, f"no advice line:\n{err}")
              check("SIGSYS" in advice[0] and "seccomp" in advice[0], f"advice: {advice[0]}")
              check('[ "--allow=multiarch" ]' in advice[0], f"advice names no setting: {advice[0]}")
              uid = sh("id -u alice").strip()
              log_dir = f"/run/user/{uid}/.flatnix/last-failure"
              flog = f"{log_dir}/{nprof['appId']}.log"
              check(f"launcher log of this start: {flog}" in err, f"log path not printed:\n{err}")
              check(sh(f"stat -c '%a %U' {flog}").split() == ["600", "alice"], "log mode")
              check(sh(f"stat -c '%a %U' {log_dir}").split() == ["700", "alice"], "log directory mode")
              text = sh(f"cat {flog}")
              machine.log(text)
              check(f"status {128 + SIGSYS}" in text and "--allow=multiarch" in text, f"log head:\n{text}")
              # debug lines are kept although FLATNIX_DEBUG was not set
              check(": debug: [" in text and "seccomp filter" in text, f"no debug lines in the log:\n{text}")
              check(": debug: [" not in err, f"debug lines on stderr without FLATNIX_DEBUG:\n{err}")
              # a start that works prints nothing and leaves the log alone
              before = sh(f"stat -c %i.%Y.%s {flog}")
              st, out = machine.execute(as_alice(f"{NOMULTI} true 2>/tmp/nomulti-ok.err"))
              check(st == 0, f"64-bit start: exit {st}")
              ok_err = sh("cat /tmp/nomulti-ok.err")
              check("Likely cause" not in ok_err and "launcher log" not in ok_err, f"advice after a good start:\n{ok_err}")
              check(sh(f"stat -c %i.%Y.%s {flog}") == before, "a good start rewrote the log")
              # the sandbox cannot see the log directory
              st, _ = machine.execute(as_alice(f"{NOMULTI} sh -c 'test ! -e /run/user/{uid}/.flatnix'"))
              check(st == 0, "the sandbox sees $XDG_RUNTIME_DIR/.flatnix")

          with subtest("two launchers of one root: each runs its own runScript"):
              trun, tprof_path, tprof = fhs_profile(TWO + "a")
              _, bprof_path, _ = fhs_profile(TWO + "b")
              check(bprof_path == tprof_path, f"two profiles: {tprof_path} {bprof_path}")
              inits = {x: wrapper_script(TWO + x)[2] for x in ("a", "b")}
              check(inits["a"] != inits["b"], f"both launchers run {inits['a']}")
              check(set(inits.values()) <= set(tprof["command"]["binaries"].values()), f"binaries {tprof['command']['binaries']}")
              closure = sh(f"cat {tprof['storeClosure']}").split()
              pinits = {x: launcher_init(inits[x], tprof["fhs"], closure) for x in inits}
              check(pinits["a"] != pinits["b"], f"one /init for both: {pinits}")
              dry_run(trun, tprof_path, tprof)
              TAPP = tprof["appId"]
              for x, other in (("a", "b"), ("b", "a")):
                  out = alice_run(
                      f"{TWO}{x} sh -c 'echo in-sandbox; grep -E \"^(Seccomp|NoNewPrivs):\" /proc/self/status;"
                      " cat /.flatpak-info; test -x /usr/bin/flatnix-vmtest-fhsapp-check && echo fhs-root'",
                      f"/tmp/fhs-two-{x}.err",
                  )
                  machine.log(f"launcher {x}: {out}")
                  lines = out.splitlines()
                  check(lines[:2] == [f"runscript={x}", "in-sandbox"], f"launcher {x} ran: {lines[:2]}")
                  check(f"runscript={other}" not in out, f"launcher {x} ran {other}'s runScript")
                  check("Seccomp:\t2" in out and "NoNewPrivs:\t1" in out, f"launcher {x}: not in the sandbox")
                  check(f"name={TAPP}" in out and "fhs-root" in out, f"launcher {x}: app or root")

          with subtest("launcher named by its absolute path: desktop Exec and default command"):
              # the desktop entry names $out/bin/flatnix-vmtest-fhs-two-a, the
              # package's bubblewrap script, which is not in the sandbox
              check(tprof["command"]["default"] == [inits["a"]], f"default {tprof['command']['default']}")
              desk = sh("cat /run/current-system/sw/share/applications/flatnix-vmtest-fhs-two.desktop")
              ex = [ln.split("=", 1)[1] for ln in desk.splitlines() if ln.startswith("Exec=")]
              check(len(ex) == 1 and f" -- {inits['a']} " in ex[0], f"desktop Exec {ex}")
              out = alice_run(ex[0].replace(" @@ %F @@", ""), "/tmp/fhs-two-desktop.err")
              check(out.splitlines()[:1] == ["runscript=a"], f"desktop Exec ran: {out}")
              out = alice_run(f"{trun} --profile {tprof_path}", "/tmp/fhs-two-default.err")
              check(out.splitlines()[:1] == ["runscript=a"], f"default command ran: {out}")

          with subtest("a wrapper around a launcher reaches the launcher's init"):
              # bin/<name> is the package's makeWrapper (shell) or
              # makeBinaryWrapper (ELF) program; it execs
              # bin/.<name>-wrapped, a link to the bubblewrap script, which is
              # not in the sandbox: the profile maps that script's path to the
              # launcher's init (fhs.launcherInits) and the launcher links it
              for kind, (bin_path, pkg) in WRAPPED.items():
                  # first the start itself (status 127 when the link is missing)
                  st, out = machine.execute(as_alice(
                      f"{bin_path} sh -c 'echo in-sandbox; grep -E \"^(Seccomp|NoNewPrivs):\" /proc/self/status;"
                      f" test -x /usr/bin/flatnix-vmtest-fhsapp-check && echo fhs-root' 2>/tmp/fhs-{kind}.err"
                  ))
                  machine.log(f"{kind}: exit {st}\n{out}\n{sh(f'cat /tmp/fhs-{kind}.err')}")
                  lines = out.splitlines()
                  check(
                      st == 0 and lines[:2] == [f"runscript=flatnix-vmtest-fhs-{kind} wrapped=yes", "in-sandbox"],
                      f"{kind}: exit {st}: {out}\n{sh(f'cat /tmp/fhs-{kind}.err')}",
                  )
                  check("Seccomp:\t2" in out and "NoNewPrivs:\t1" in out and "fhs-root" in out, f"{kind}: {out}")
                  wrun, wprof_path, orig = wrapper_script(bin_path)
                  wprof = read_json(wprof_path)
                  check(orig == f"{pkg}/bin/flatnix-vmtest-fhs-{kind}", f"{kind}: runs {orig}")
                  closure = sh(f"cat {wprof['storeClosure']}").split()
                  inits = wprof["fhs"].get("launcherInits", {})
                  machine.log(f"{kind}: launcherInits {json.dumps(inits, indent=1)}")
                  script = sh(f"readlink -f {pkg}/bin/.flatnix-vmtest-fhs-{kind}-wrapped").strip()
                  check(script.endswith("-bwrap") and store_root(script) not in closure, f"{kind}: {script}")
                  check(list(inits) == [script], f"{kind}: launcherInits {inits}")
                  launcher_init(inits[script], wprof["fhs"], closure)
                  check(inits[script] in wprof["command"]["binaries"].values(), f"{kind}: binaries")
                  sh(f"{wrun} --check-profile {wprof_path}")
                  ops = dry_run(wrun, wprof_path, wprof)
                  check(("--symlink", [inits[script], script]) in ops, f"{kind}: no link at {script}")

          with subtest("steam-run (nixpkgs) runs a 32-bit program from the app's data"):
              srun, sprof_path, sprof = fhs_profile(SRUN)
              SAPP = sprof["appId"]
              check(SAPP == "org.flatnix.steam-run", f"app id {SAPP}")
              check("multiarch" in sprof["permissions"]["context"]["features"], "no multiarch feature")
              # Steam's two bwrap options are dropped and reported like any
              # other: flatnix keeps no per-tool list of "known" options
              sdropped = sprof["fhs"].get("dropped", [])
              check(len(sdropped) == 2 and all("not applied" in d for d in sdropped), f"dropped {sdropped}")
              sfhs = manifest(sprof_path)["groups"][0]["fhs"]
              check(sfhs["check"] is True and sfhs["multiarchFilter"] is True, f"manifest {sfhs}")
              line = report_line(SAPP)
              check(DROP_CHECK in line and "/tmp/dumps" in line and MULTI_CHECK in line, f"report: {line}")
              dry_run(srun, sprof_path, sprof)
              d = f"{HOME}/.var/app/{SAPP}"
              alice(f"mkdir -p {d} && cp {HELLO32} {d}/hello32 && chmod 755 {d}/hello32")
              h = hello(alice_run(f"{SRUN} {d}/hello32", "/tmp/srun.err"))
              machine.log(f"steam-run hello32: {h}")
              check(h["ptr"] == 4 and h["zlib"].startswith("1."), f"steam-run: {h}")
              # the host program cannot run outside the FHS root
              st, _ = machine.execute(as_alice(f"{d}/hello32"))
              check(st != 0, "the 32-bit test program runs on the host (test is meaningless)")
    '';
}
