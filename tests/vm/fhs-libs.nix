# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-fhs-libs: 64-bit libraries of an FHS root (architecture.md 5.10,
# 6.14) found through its ld.so.cache with dlopen() and with
# dlmopen(LM_ID_NEWLM), as Steam's 64-bit client loads steamui.so, whose
# dependency libXtst.so.6 is a 64-bit-only package of Steam's root
# (targetPkgs). Offline, x86_64 only.
#
#   * flatnix-vmtest-fhslibs: a multi-arch buildFHSEnv with libxtst in
#     targetPkgs (64-bit only) and a 64-bit test program (dlprobe.c,
#     interpreter /lib64/ld-linux-x86-64.so.2, no RPATH, no store
#     references), runScript `exec "$@"`, a desktop entry;
#   * flatnix-vmtest-fhslibs-single: the same without multiArch (the 64-bit
#     ldconfig builds the cache);
#   * Steam (`programs.steam`, unfree, as vm-steam-fhs) with the same test
#     program and a diagnostics script in programs.steam.extraPackages,
#     `apps.steam.spawn = "all"`, `apps.steam.x11 = "flatpak"`.
#
# For each root the diagnostics script (dlopen/dlmopen of libXtst.so.6,
# `ldconfig -p`, /etc/ld.so.cache, /etc/ld.so.conf, the loader's own
# <glibc>/etc, LD_DEBUG=libs) runs once in the plain buildFHSEnv (nixpkgs'
# own bubblewrap, outside flatnix; for Steam its `steam-run` with the same
# packages), once inside the flatnix sandbox after the launcher's init and,
# for Steam, in two Spawn relaunches from inside its sandbox (plain, and
# EMPTY_APP|SHARE_PIDS as `steam-runtime-launch-client --app-path=
# --share-pids`). Each must find libXtst.so.6 with both calls.
#
# Then a pressure-vessel-shaped relaunch (usr-fd, EMPTY_APP|SHARE_PIDS)
# from Steam's sandbox, as Steam's steamrt64 client re-execs into the
# SteamRT runtime: /usr is a runtime tree with a library only in
# usr/lib/x86_64-linux-gnu and its own etc/ld.so.cache (ldconfig -r), and
# its /lib64/ld-linux-x86-64.so.2 is the FHS root's Nix glibc loader (as
# pressure-vessel takes glibc over from the graphics provider, the FHS
# root at /run/parent). That loader reads <glibc>/etc/ld.so.cache, which
# must lead to the running /etc/ld.so.cache: once a plain file in the
# tree, once pressure-vessel's Flatpak-mode chain (etc/ld.so.cache ->
# $XDG_RUNTIME_DIR/pressure-vessel/ldso/ld.so.cache -> runtime-ld.so.cache
# -> /etc/runtime-ld.so.cache). The probe must find the library with
# dlopen and dlmopen, and every <glibc>/etc (64- and 32-bit) must hold
# the two links and be read-only.
#
# Then two runtimes behind one cache path, as Steam's client container and
# its games: relaunch A (runtime a, the client) regenerates its cache in
# $XDG_RUNTIME_DIR/pressure-vessel/ldso (ld.so.conf and ld.so.cache, as
# pv-adverb does) and keeps running; the caller resets that directory
# before each game; game 1 (runtime b, another library) regenerates its
# own and keeps running while game 2 (runtime a again, as soldier then
# sniper) does the same. Later programs in A and in game 1 must still find
# their library through their own cache, and the caller's shared directory
# must still hold only pressure-vessel's links (before the fix the games'
# cache replaced the client's and the client's steam-runtime-launch-client
# failed to start: only the first game of a Steam session ran).
#
# Not covered (needs the network): the Steam client after its update
# (steamrt64/steam loading steamrt64/steamui.so), see tests/vm/README.md.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;

  # Steam is unfree; only it gets the exception, in its own instance.
  pkgsSteam = import pkgs.path {
    inherit (pkgs.stdenv.hostPlatform) system;
    config.allowUnfreePredicate =
      p:
      builtins.elem (lib.getName p) [
        "steam"
        "steam-unwrapped"
        "steam-run"
      ];
  };

  # 64-bit, no RPATH, interpreter /lib64/ld-linux-x86-64.so.2: it finds
  # libc, libdl and the library it loads only through an FHS root.
  dlprobe = pkgs.stdenv.mkDerivation {
    name = "flatnix-vmtest-dlprobe";
    src = ./dlprobe.c;
    dontUnpack = true;
    nativeBuildInputs = [
      pkgs.buildPackages.patchelf
      pkgs.buildPackages.removeReferencesTo
    ];
    buildPhase = "$CC -O2 -o dlprobe $src";
    installPhase = "install -Dm755 dlprobe $out/bin/flatnix-vmtest-dlprobe";
    dontPatchELF = true;
    postFixup = ''
      patchelf --set-interpreter /lib64/ld-linux-x86-64.so.2 --remove-rpath $out/bin/flatnix-vmtest-dlprobe
      remove-references-to -t ${pkgs.stdenv.cc.libc} -t ${pkgs.stdenv.cc.cc.lib} -t $out \
        $out/bin/flatnix-vmtest-dlprobe
    '';
    allowedReferences = [ ];
  };

  # Runs inside the FHS root (its bash, coreutils, grep and ldconfig).
  diag = pkgs.writeShellScriptBin "flatnix-vmtest-libdiag" ''
    lib=''${1:-libXtst.so.6}
    PATH=/usr/bin:/bin:/usr/sbin:/sbin:$PATH
    echo "== probe"
    flatnix-vmtest-dlprobe "$lib"
    echo "probe-exit=$?"
    echo "== /etc/ld.so.cache"
    ls -l /etc/ld.so.cache /run/flatnix/fhs 2>&1
    ls -lL /etc/ld.so.cache 2>&1
    echo "== /etc/ld.so.conf"
    cat /etc/ld.so.conf 2>&1
    echo "== ldconfig -p"
    ldconfig -p 2>&1 | head -n 1
    ldconfig -p 2>&1 | grep -iE 'xtst|libz\.so\.1|libc\.so\.6'
    echo "== ldconfig (which)"
    ls -l "$(command -v ldconfig)" /bin/ldconfig /sbin/ldconfig 2>&1
    head -c 400 "$(command -v ldconfig)" 2>/dev/null | grep -a ldconfig
    echo "== loader"
    for l in /lib64/ld-linux-x86-64.so.2 /lib/ld-linux.so.2; do
      r=$(readlink -f "$l")
      echo "$l -> $r"
      for c in $(grep -aoE '/nix/store/[a-z0-9]{32}-[^/[:space:]]+/etc/ld\.so\.cache' "$r" | sort -u); do
        echo "cache path compiled in: $c"
        ls -la "$(dirname "$c")" 2>&1
        ls -lL "$c" 2>&1
      done
    done
    echo "== mounts"
    grep -E '/etc |/run/flatnix/fhs ' /proc/self/mountinfo
    echo "== $lib in the root"
    ls -l /usr/lib64/"$lib" /usr/lib/"$lib" /lib64/"$lib" /usr/lib32/"$lib" 2>&1
    readlink -f /usr/lib64/"$lib"
    test -r "$(readlink -f /usr/lib64/"$lib")" && echo "target-readable"
    echo "== LD_DEBUG=libs"
    LD_DEBUG=libs flatnix-vmtest-dlprobe "$lib" 2>&1 | grep -vE '^\{' | head -n 60
    exit 0
  '';

  testPkgs = [
    dlprobe
    diag
  ];

  # Spawn client (relaunches from inside Steam's sandbox, as Steam's
  # steam-runtime-launch-client and pressure-vessel do)
  tools = common.mkTestApp {
    pname = "flatnix-vmtest-libtools";
    desktopId = "flatnix-vmtest-libtools";
  };

  # A runtime /usr as pressure-vessel passes with usr-fd: a 64-bit library
  # that only this tree has, in the Debian multiarch directory, and the
  # tree's own etc/ld.so.conf and etc/ld.so.cache (built for the tree's
  # paths as seen at /usr, as a Steam Linux Runtime ships one).
  # A second runtime (`b/usr`, another library) stands for a game's
  # runtime next to the client's (vm: "two runtimes, one ld.so cache path").
  rtLib = "libflatnixrt.so.1";
  rtLibB = "libflatnixrtb.so.1";
  rtTree = pkgs.runCommandCC "flatnix-vmtest-runtime-tree" { } ''
    mk() {
      mkdir -p $1/usr/lib/x86_64-linux-gnu $1/usr/etc
      echo 'int flatnix_rt(void) { return 42; }' > rt.c
      $CC -shared -fPIC -Wl,-soname,$2 -o $1/usr/lib/x86_64-linux-gnu/$2 rt.c
      echo /usr/lib/x86_64-linux-gnu > $1/usr/etc/ld.so.conf
      ${pkgs.glibc.bin}/bin/ldconfig -X -r $1 -f /usr/etc/ld.so.conf -C /usr/etc/ld.so.cache
      ${pkgs.glibc.bin}/bin/ldconfig -r $1 -C /usr/etc/ld.so.cache -p | grep -F $2
    }
    mk $out ${rtLib}
    mk $out/b ${rtLibB}
  '';

  mkEnv =
    name: multiArch:
    pkgs.buildFHSEnv {
      inherit name multiArch;
      # 64-bit only, as libxtst in Steam's root
      targetPkgs = p: [ p.libxtst ] ++ testPkgs;
      multiPkgs = p: [ p.zlib ];
      runScript = pkgs.writeShellScript "${name}-run" ''exec "$@"'';
      extraInstallCommands = ''
        mkdir -p $out/share/applications
        printf '[Desktop Entry]\nType=Application\nName=${name}\nExec=${name} %%F\n' \
          > $out/share/applications/${name}.desktop
      '';
    };
  multiEnv = mkEnv "flatnix-vmtest-fhslibs" true;
  singleEnv = mkEnv "flatnix-vmtest-fhslibs-single" false;
in
{
  name = "flatnix-fhs-libs";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      virtualisation.memorySize = lib.mkForce 3072;
      programs.steam = {
        enable = true;
        package = pkgsSteam.steam;
        extraPackages = testPkgs ++ [ tools ];
      };
      security.flatnix = {
        enable = true;
        apps.steam = {
          spawn = "all";
          x11 = "flatpak";
        };
      };
      environment.systemPackages = [
        multiEnv
        singleEnv
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        multiEnv = "${multiEnv}";
        singleEnv = "${singleEnv}";
        steamRun = "${nodes.machine.programs.steam.package.run}";
        tools = "${tools}";
        rtTree = "${rtTree}";
        inherit rtLib rtLibB;
      }
      // common.nodeCfg nodes
    )
    + ''
      SW = "/run/current-system/sw/bin"
      DIAG = "flatnix-vmtest-libdiag"
      results: dict = {}


      def probe_line(out: str) -> dict:
          lines = [ln for ln in out.splitlines() if ln.startswith("{")]
          check(lines != [], f"no output from the 64-bit probe:\n{out}")
          return json.loads(lines[0])


      def run_diag(label: str, cmd: str) -> dict:
          status, out = machine.execute(as_alice(f"{cmd} 2>&1"))
          machine.log(f"===== {label} (exit {status}) =====\n{out}")
          p = probe_line(out)
          results[label] = p
          return p


      def wrapped(bin_path: str) -> tuple:
          run, prof_path, orig = wrapper_script(bin_path)
          prof = read_json(prof_path)
          machine.log(f"{bin_path}: fhs {json.dumps(prof['fhs'], indent=1)}")
          machine.log(f"{bin_path}: launcher script {orig}:\n" + sh(f"cat {orig}"))
          return run, prof_path, prof


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()
          if CFG["preconditionsOnly"]:
              raise SystemExit(0)

      with subtest("synthetic roots: plain buildFHSEnv and flatnix FHS mode"):
          for name, env in (("fhslibs", CFG["multiEnv"]), ("fhslibs-single", CFG["singleEnv"])):
              # nixpkgs' own bubblewrap and container-init, outside flatnix
              run_diag(f"{name} plain", f"{env}/bin/flatnix-vmtest-{name} {DIAG}")
              wrapped(f"{SW}/flatnix-vmtest-{name}")
              # the wrapped launcher: flatnix's init, the root's /init, `exec "$@"`
              run_diag(f"{name} flatnix", f"{SW}/flatnix-vmtest-{name} {DIAG}")

      with subtest("Steam's root: plain steam-run and flatnix FHS mode"):
          run_diag("steam plain", f"{CFG['steamRun']}/bin/steam-run {DIAG}")
          run, prof_path, prof = wrapped(f"{SW}/steam")
          init = prof["fhs"]["init"]
          # Steam's launcher runs Steam itself; run what it runs first
          # (flatnix's init, then the root's /etc/profile) and then the
          # diagnostics instead of Steam
          run_diag(
              "steam flatnix",
              f"{run} --profile {prof_path} -- bash -c "
              + shlex.quote(f"source {init}; source /etc/profile; PATH=''${{PATH#/run/wrappers/bin:}}; exec {DIAG}"),
          )

      with subtest("Steam's root: Spawn relaunches (spawn = all) from after the init"):
          SHARE_PIDS, EMPTY_APP, NOTIFY_START = 128, 256, 64
          client = CFG["tools"] + "/bin/flatnix-vmtest-libtools-spawnclient"
          for label, flags in (("relaunch", NOTIFY_START), ("relaunch empty-app share-pids", EMPTY_APP | SHARE_PIDS | NOTIFY_START)):
              spec = {"argv": [DIAG], "cwd": HOME, "flags": flags}
              status, out = machine.execute(as_alice(
                  f"{run} --profile {prof_path} -- bash -c "
                  + shlex.quote(f"source {init}; source /etc/profile; PATH=''${{PATH#/run/wrappers/bin:}}; "
                                f"exec {client} {shlex.quote(json.dumps(spec))}") + " 2>&1"))
              rep = json.loads([ln for ln in out.splitlines() if ln.startswith("{")][-1])
              c = rep["calls"][0]
              machine.log(f"===== steam {label} (exit {status}, call status {c['status']}, error {c['error']}) =====\n{c['output']}")
              results[f"steam {label}"] = probe_line(c["output"])

      with subtest("libXtst.so.6 found by dlopen and dlmopen everywhere"):
          machine.log(json.dumps(results, indent=1))
          bad = [f"{label}: {call} {p[call]['error']}" for label, p in results.items()
                 for call in ("dlopen", "dlmopen") if not p[call]["ok"]]
          check(bad == [], "libXtst.so.6 not found:\n" + "\n".join(bad))

      with subtest("pressure-vessel-shaped relaunch (usr-fd): Nix glibc reads the running /etc/ld.so.cache"):
          LIB = CFG["rtLib"]
          XRD = f"/run/user/{UID}"
          RTBASE = f"{HOME}/.var/app/com.valvesoftware.Steam/vmtest-fhs-rt"
          # the FHS root's 64-bit glibc (fhs.glibcEtc lists 64- and 32-bit)
          glibcs = [g[: -len("/etc")] for g in prof["fhs"]["glibcEtc"]]
          g64 = [g for g in glibcs if sh(f"test -e {g}/lib/ld-linux-x86-64.so.2 && echo y || true").strip() == "y"]
          check(g64 != [], f"no 64-bit glibc in fhs.glibcEtc {prof['fhs']['glibcEtc']}")
          G = g64[0]
          # Steam's root is multi-arch: the 32-bit glibc gets the same links
          check(len(glibcs) == 2, f"fhs.glibcEtc of Steam's root: {prof['fhs']['glibcEtc']}")
          every_glibc_etc = "".join(
              f"[ \"$(readlink {g}/etc/ld.so.cache)\" = /etc/ld.so.cache ] "
              f"&& [ \"$(readlink {g}/etc/ld.so.conf)\" = /etc/ld.so.conf ] && [ -f {g}/etc/rpc ] "
              f"|| echo glibc-etc-not-linked:{g}; "
              f"( : > {g}/etc/flatnix-write-test ) 2>/dev/null && echo glibc-etc-writable:{g}; "
              for g in glibcs)
          rt_results: dict = {}
          for variant in ("runtime cache", "pressure-vessel ldso links"):
              rt = f"{RTBASE}/{variant.split()[0]}"
              setup = (f"rm -rf {rt} && mkdir -p {rt} && cp -r --no-preserve=mode,ownership {CFG['rtTree']}/usr {rt}/ "
                       f"&& mkdir -p {rt}/usr/lib64 && ln -s {G}/lib/ld-linux-x86-64.so.2 {rt}/usr/lib64/ld-linux-x86-64.so.2")
              inner = ""
              if variant.startswith("pressure-vessel"):
                  # pressure-vessel/runtime.c bind_runtime_ld_so (Flatpak mode):
                  # the runtime's files renamed, links into the per-app
                  # $XDG_RUNTIME_DIR that the relaunch shares
                  for f in ("ld.so.cache", "ld.so.conf"):
                      setup += (f" && mv {rt}/usr/etc/{f} {rt}/usr/etc/runtime-{f}"
                                f" && ln -s {XRD}/pressure-vessel/ldso/{f} {rt}/usr/etc/{f}")
                  inner = ("mkdir -p $XDG_RUNTIME_DIR/pressure-vessel/ldso && cd $XDG_RUNTIME_DIR/pressure-vessel/ldso "
                           "&& for f in ld.so.cache ld.so.conf; do ln -sfn /etc/runtime-$f runtime-$f && ln -sfn runtime-$f $f; done "
                           "&& cd && ")
              alice(setup)
              script = (
                  "export PATH=/run/parent/usr/bin; "
                  f"echo '== <glibc>/etc'; ls -la {G}/etc; readlink {G}/etc/ld.so.cache {G}/etc/ld.so.conf /etc/ld.so.cache; "
                  f"readlink -f {G}/etc/ld.so.cache; cat {G}/etc/ld.so.conf; "
                  + every_glibc_etc +
                  f"echo '== LD_DEBUG=libs'; LD_DEBUG=libs /run/parent/usr/bin/flatnix-vmtest-dlprobe {LIB} 2>&1 | grep -v '^{{' | head -n 40; "
                  f"exec /run/parent/usr/bin/flatnix-vmtest-dlprobe {LIB}"
              )
              spec = {"argv": ["/run/parent/usr/bin/bash", "-c", script], "cwd": HOME,
                      "flags": EMPTY_APP | SHARE_PIDS | NOTIFY_START,
                      "unset_env": ["LD_LIBRARY_PATH", "LD_PRELOAD"],
                      "usr_fd": {"path": f"{rt}/usr"}}
              status, out = machine.execute(as_alice(
                  f"{run} --profile {prof_path} -- bash -c "
                  + shlex.quote(f"source {init}; source /etc/profile; PATH=''${{PATH#/run/wrappers/bin:}}; "
                                f"{inner}exec {client} {shlex.quote(json.dumps(spec))}") + " 2>&1"))
              rep = json.loads([ln for ln in out.splitlines() if ln.startswith("{")][-1])
              c = rep["calls"][0]
              machine.log(f"===== {variant} (exit {status}, call status {c['status']}, error {c['error']}) =====\n{c['output']}")
              check(c["error"] is None, f"{variant}: Spawn failed: {c['error']}\n{out}")
              check("glibc-etc-writable" not in c["output"], f"{variant}: a <glibc>/etc is writable in the relaunch")
              check("glibc-etc-not-linked" not in c["output"], f"{variant}: a <glibc>/etc (64- or 32-bit) lacks the links")
              rt_results[variant] = probe_line(c["output"])
          machine.log(json.dumps(rt_results, indent=1))
          bad = [f"{label}: {call} {p[call]['error']}" for label, p in rt_results.items()
                 for call in ("dlopen", "dlmopen") if not p[call]["ok"]]
          check(bad == [], f"{LIB} (runtime /usr) not found by the FHS root's glibc:\n" + "\n".join(bad))
          for label, p in rt_results.items():
              for call in ("dlopen", "dlmopen"):
                  check(p[call]["path"] == f"/usr/lib/x86_64-linux-gnu/{LIB}", f"{label}: {call} {p[call]}")

      with subtest("two runtimes, one ld.so cache path: each relaunch keeps its own cache"):
          # Steam's client container (steamrt64) and each game's container
          # (SteamLinuxRuntime_soldier) are relaunches from Steam's sandbox
          # whose /etc/ld.so.cache leads to the same
          # $XDG_RUNTIME_DIR/pressure-vessel/ldso/ld.so.cache: pressure-
          # vessel in Flatpak mode resets that directory before each
          # relaunch (bind_runtime_ld_so) and pv-adverb regenerates the
          # cache inside it (--regenerate-ld.so-cache). Relaunch A (the
          # client container) regenerates its cache and keeps running;
          # game 1 (another runtime) does the same and keeps running while
          # game 2 (runtime a) starts; later programs in A
          # (steam-runtime-launch-client for the next game) and in game 1
          # must still load their libraries through their own cache.
          LIBB = CFG["rtLibB"]
          L = "$XDG_RUNTIME_DIR/pressure-vessel/ldso"
          trees = {}
          for name, src in (("a", f"{CFG['rtTree']}/usr"), ("b", f"{CFG['rtTree']}/b/usr")):
              rt = f"{RTBASE}/two-{name}"
              setup = (f"rm -rf {rt} && mkdir -p {rt} && cp -r --no-preserve=mode,ownership {src} {rt}/ "
                       f"&& mkdir -p {rt}/usr/lib64 && ln -s {G}/lib/ld-linux-x86-64.so.2 {rt}/usr/lib64/ld-linux-x86-64.so.2")
              for f in ("ld.so.cache", "ld.so.conf"):
                  setup += (f" && mv {rt}/usr/etc/{f} {rt}/usr/etc/runtime-{f}"
                            f" && ln -s {XRD}/pressure-vessel/ldso/{f} {rt}/usr/etc/{f}")
              alice(setup)
              trees[name] = f"{rt}/usr"
          # pv-adverb --regenerate-ld.so-cache (adverb.c regenerate_ld_so_cache):
          # ld.so.conf rewritten from runtime-ld.so.conf (temp file, rename),
          # ldconfig -f ld.so.conf into new-ld.so.cache, renamed over
          # ld.so.cache (the runtime's cache if ldconfig fails)
          regen = (f"cd {L} && {{ echo '# vmtest pv-adverb'; cat runtime-ld.so.conf; }} > ld.so.conf.tmp "
                   "&& mv -f ld.so.conf.tmp ld.so.conf "
                   "&& { ldconfig -X -f $PWD/ld.so.conf -C new-ld.so.cache >/dev/null 2>&1 "
                   "&& echo regen=ldconfig >&2 || { cp /etc/runtime-ld.so.cache new-ld.so.cache && echo regen=cp >&2; }; } "
                   "&& mv -f new-ld.so.cache ld.so.cache && cd / && ")
          probe = "/run/parent/usr/bin/flatnix-vmtest-dlprobe"
          # a wait that runs out says so (checked below), instead of going on
          wait_file = lambda f, n: (f"for i in $(seq {n}); do [ -e $XDG_RUNTIME_DIR/{f} ] && break; sleep 0.1; done; "  # noqa: E731
                                    f"[ -e $XDG_RUNTIME_DIR/{f} ] || echo WAIT-TIMEOUT:{f} >&2; ")
          # the client (runtime a): probes, then waits for both games
          a_script = ("export PATH=/run/parent/usr/bin; " + regen + f"{probe} {LIB}; "
                      ": > $XDG_RUNTIME_DIR/vmtest-ldso-a-ready; " + wait_file("vmtest-ldso-b-done", 1200)
                      + f"ls -l {L} >&2; exec {probe} {LIB}")
          # game 1 (runtime b): probes, keeps running while game 2 (another
          # runtime: a) starts and regenerates, then probes again
          g1_script = ("export PATH=/run/parent/usr/bin; " + regen + f"{probe} {LIBB}; "
                       ": > $XDG_RUNTIME_DIR/vmtest-ldso-g1-ready; " + wait_file("vmtest-ldso-g2-done", 900)
                       + f"ls -l {L} >&2; exec {probe} {LIBB}")
          g2_script = "export PATH=/run/parent/usr/bin; " + regen + f"exec {probe} {LIB}"
          spec = lambda tree, script, timeout: {  # noqa: E731
              "argv": ["/run/parent/usr/bin/bash", "-c", script], "cwd": HOME,
              "flags": EMPTY_APP | SHARE_PIDS | NOTIFY_START, "timeout": timeout,
              "unset_env": ["LD_LIBRARY_PATH", "LD_PRELOAD"], "usr_fd": {"path": tree}}
          # pressure-vessel/runtime.c bind_runtime_ld_so, Flatpak mode, in the caller
          prep = (f"mkdir -p {L} && cd {L} && for f in ld.so.cache ld.so.conf; do "
                  "rm -rf runtime-$f $f && ln -s /etc/runtime-$f runtime-$f && ln -s runtime-$f $f; done && cd; ")
          # after the relaunches regenerated: the caller's (shared) directory
          # still holds only pressure-vessel's links
          shared_links = (f"for f in ld.so.cache ld.so.conf; do [ -L {L}/$f ] && [ \"$(readlink {L}/$f)\" = runtime-$f ] "
                          "|| echo shared-ldso-not-a-link:$f; done; ")
          caller = (
              "rm -f $XDG_RUNTIME_DIR/vmtest-ldso-*; " + prep
              + f"{client} {shlex.quote(json.dumps(spec(trees['a'], a_script, 300)))} >/tmp/vmtest-ldso-a.json & "
              + wait_file("vmtest-ldso-a-ready", 600) + prep
              + f"{client} {shlex.quote(json.dumps(spec(trees['b'], g1_script, 180)))} >/tmp/vmtest-ldso-g1.json & G1=$!; "
              + wait_file("vmtest-ldso-g1-ready", 600) + prep
              + f"{client} {shlex.quote(json.dumps(spec(trees['a'], g2_script, 60)))} >/tmp/vmtest-ldso-g2.json; "
              + shared_links + ": > $XDG_RUNTIME_DIR/vmtest-ldso-g2-done; wait $G1; "
              "ls -l " + L + " >&2; : > $XDG_RUNTIME_DIR/vmtest-ldso-b-done; wait; " + shared_links
              + "cat /tmp/vmtest-ldso-g1.json /tmp/vmtest-ldso-g2.json /tmp/vmtest-ldso-a.json"
          )
          status, out = machine.execute(as_alice(
              f"{run} --profile {prof_path} -- bash -c "
              + shlex.quote(f"source {init}; source /etc/profile; PATH=''${{PATH#/run/wrappers/bin:}}; {caller}")
              + " 2>&1"))
          machine.log(f"===== two runtimes (exit {status}) =====\n{out}")
          # (the relaunches' own waits are in their reports' output, in out too)
          check("WAIT-TIMEOUT" not in out, f"a step did not start in time:\n{out}")
          check("shared-ldso-not-a-link" not in out,
                f"a relaunch regenerated its cache in the caller's shared directory:\n{out}")
          reps = [json.loads(ln)["calls"][0] for ln in out.splitlines() if ln.startswith('{"')]
          check(len(reps) == 3, f"expected the two games' and the client's reports: {out}")
          g1, g2, a = reps
          for label, c in (("game 1", g1), ("game 2", g2), ("client", a)):
              machine.log(f"--- {label}: status {c['status']} error {c['error']}\n{c['output']}")
              check(c["error"] is None and c["status"] == 0, f"{label}: {c}")
          p2 = probe_line(g2["output"])
          check(p2["dlopen"]["ok"] and p2["dlopen"]["path"] == f"/usr/lib/x86_64-linux-gnu/{LIB}",
                f"game 2: {LIB} through its own cache: {p2}")
          for label, c, lib in (("game 1", g1, LIBB), ("client", a, LIB)):
              lines = [json.loads(ln) for ln in c["output"].splitlines() if ln.startswith("{")]
              check(len(lines) == 2, f"{label} output: {c['output']}")
              before, after = lines
              check(before["dlopen"]["ok"], f"{label} before the next relaunch: {before}")
              check(after["dlopen"]["ok"] and after["dlopen"]["path"] == f"/usr/lib/x86_64-linux-gnu/{lib}"
                    and after["dlmopen"]["ok"],
                    f"{label} after a later relaunch of another runtime: {lib} no longer found through "
                    f"its own ld.so cache (another container's cache replaced it): {after}")
    '';
}
