# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-flatnix-run: `flatnix run <installable>` with
# security.flatnix.imperativeRun.enable
# (docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7). A local
# flake whose package claims a
# Flathub app's desktop ID and program name (imperative-app.nix) is run
# by the test user through `flatnix run`:
#
#   * the command evaluates the configuration's /etc/flatnix/wrap.nix,
#     builds the wrapper in the VM (offline: its inputs are in the store)
#     and prints the sandboxed program with --print-wrapper;
#   * the profile is the strict one with app ID
#     org.flatnix.run.flatnix-vmtest-imperative, not the claimed Flathub
#     app's, and carries the configuration's global setting (x11 = "deny");
#   * the program runs sandboxed: /.flatpak-info with that ID, the live
#     instance directory on the host holds the same info, the home
#     directory's files are hidden, the arguments after `--` arrive;
#   * `--app-id org.gnome.Calculator` gives that ID and the Flathub entry's
#     permissions (the user's explicit choice);
#   * the evaluation is pure, as `nix run`'s: nixpkgs overlays and a
#     config.nix planted in the home directory (or named by NIXPKGS_CONFIG
#     and NIX_PATH) do not reach the builder, whose bwrap stays the
#     configuration's, and the flake's code can read neither the
#     environment nor a file in the home directory.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  app = pkgs.callPackage ./imperative-app.nix { };
  flatnixLib = import ../../lib { inherit pkgs; };
  # What the VM's build needs besides the configuration: the inputs of the
  # wrapper the run builds (the spec's store paths carry them, the builder
  # is mkprofile) and the package itself. The VM has no network.
  expected = flatnixLib.wrapImperative {
    package = app;
    settings.chromiumSandbox = {
      browsers = "zypak";
      electron = "zypak";
    };
  };
  wrapperInputs = pkgs.writeText "vmtest-imperative-inputs" (builtins.toJSON expected.flatnixSpec);
  # the test flake: the same nixpkgs and the same expression as `app`
  flake = pkgs.runCommand "vmtest-imperative-flake" { } ''
    mkdir -p $out
    cp ${./imperative-app.nix} $out/app.nix
    cat > $out/flake.nix <<'EOF'
    {
      inputs.nixpkgs.url = "path:${pkgs.path}";
      outputs =
        { nixpkgs, ... }:
        {
          packages.${pkgs.stdenv.hostPlatform.system} = rec {
            default = nixpkgs.legacyPackages.${pkgs.stdenv.hostPlatform.system}.callPackage ./app.nix { };
            # flake code that reads the environment or a home-directory file
            # by its absolute path (an impure evaluation would let it; a
            # flake input naming the file is not blocked, as with nix run)
            envProbe =
              if builtins.getEnv "VMTEST_LEAK" != "" then throw "VMTEST-ENV-READ" else default;
            homeProbe = builtins.seq (builtins.readFile "''${builtins.getEnv "HOME"}/secret.txt") default;
          };
        };
    }
    EOF
  '';
  runId = "org.flatnix.run.flatnix-vmtest-imperative";
in
{
  name = "flatnix-imperative-run";

  nodes.machine =
    { lib, ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        imperativeRun.enable = true;
        # a global setting the run must carry
        x11 = "deny";
      };
      # evaluating nixpkgs in the VM
      virtualisation.memorySize = lib.mkForce 4096;
      nix.settings = {
        experimental-features = [
          "nix-command"
          "flakes"
        ];
        substituters = lib.mkForce [ ];
        flake-registry = "";
      };
      system.extraDependencies = [
        app
        wrapperInputs
        flatnixLib.mkprofile
        flatnixLib.zypak
        flake
        pkgs.path
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        flake = "${flake}";
        inherit runId;
        bwrap = "${pkgs.bubblewrap}/bin/bwrap";
        xdgDbusProxy = "${pkgs.xdg-dbus-proxy}/bin/xdg-dbus-proxy";
      }
      // common.nodeCfg nodes
    )
    + ''
      RUN = "/run/current-system/sw/bin/flatnix run"
      APP = CFG["runId"]

      def run_output(text: str) -> tuple[str, str, str]:
          """(arguments, /.flatpak-info, secret) of the test program."""
          check("INFO-BEGIN" in text and "INFO-END" in text, f"no /.flatpak-info in {text!r}")
          args = text.split("ARGS:", 1)[1].split("\n", 1)[0]
          info = text.split("INFO-BEGIN\n", 1)[1].split("INFO-END", 1)[0]
          secret = text.split("SECRET:", 1)[1].split("\n", 1)[0]
          return args, info, secret

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("the configuration installs the file flatnix run evaluates"):
              real = sh("readlink -f /etc/flatnix/wrap.nix").strip()
              check(real.startswith("/nix/store/"), f"/etc/flatnix/wrap.nix -> {real}")
              alice(f"cp -rL --no-preserve=mode {CFG['flake']} {HOME}/flake")

          with subtest("nixpkgs overlays and config in the home directory are planted"):
              # what an app with access to ~/.config could write: each
              # replaces the sandbox's bwrap (an impure evaluation of
              # nixpkgs would apply it to the builder)
              swap = "bubblewrap = prev.coreutils; xdg-dbus-proxy = prev.coreutils;"
              alice(
                  f"mkdir -p {HOME}/.config/nixpkgs/overlays {HOME}/vmtest-overlays"
                  f" && echo 'final: prev: {{ {swap} }}' > {HOME}/.config/nixpkgs/overlays/vmtest.nix"
                  f" && echo 'final: prev: {{ {swap} }}' > {HOME}/vmtest-overlays/vmtest.nix"
                  f" && echo '{{ packageOverrides = prev: {{ {swap} }}; }}' > {HOME}/.config/nixpkgs/config.nix"
                  f" && cp {HOME}/.config/nixpkgs/config.nix {HOME}/vmtest-config.nix"
              )
              RUN = (
                  f"NIXPKGS_CONFIG={HOME}/vmtest-config.nix NIX_PATH=nixpkgs-overlays={HOME}/vmtest-overlays"
                  f" VMTEST_LEAK=1 {RUN}"
              )

          with subtest("--print-wrapper: built, strict profile, run ID, global settings"):
              out = alice_run(f"{RUN} --print-wrapper {HOME}/flake", "/tmp/vmtest-run-print.err")
              prog = out.strip().splitlines()[-1]
              machine.log(f"wrapper program: {prog}")
              check(prog.startswith("/nix/store/") and prog.endswith("/bin/gnome-calculator"), f"program {prog}")
              out_dir = prog.rsplit("/bin/", 1)[0]
              manifest = read_json(f"{out_dir}/nix-support/flatnix-manifest.json")
              groups = [(g["appId"], g["method"]) for g in manifest["groups"] if not g.get("passthrough")]
              check(manifest["decision"] == "wrapped" and groups == [(APP, "synthesized")], f"manifest {groups}")
              prof = read_json(f"{out_dir}/share/flatnix/{APP}.profile.json")
              check(prof["match"]["source"] == "strict", f"match {prof['match']}")
              check(prof["options"].get("x11") == "deny", f"options {prof['options']}")
              # the configuration's tools, not the planted overlays'
              tools = prof["tools"]
              check(tools["bwrap"] == CFG["bwrap"], f"bwrap {tools['bwrap']}")
              check(tools["xdgDbusProxy"] == CFG["xdgDbusProxy"], f"xdg-dbus-proxy {tools['xdgDbusProxy']}")
              ctx = prof["permissions"]["context"]
              check(ctx.get("filesystems", []) == [] and "network" not in ctx.get("shared", []), f"context {ctx}")
              # nothing was run
              machine.fail(f"test -e {HOME}/.var/app/{APP}/data/vmtest-release")

          with subtest("the program runs sandboxed, the instance is live"):
              sh("rm -f /tmp/vmtest-run.out /tmp/vmtest-run.err")
              sh(f"{as_alice(f'{RUN} {HOME}/flake -- hold two words')} >/tmp/vmtest-run.out 2>/tmp/vmtest-run.err &")
              try:
                  machine.wait_until_succeeds("grep -q HOLDING /tmp/vmtest-run.err", timeout=600)
              except Exception as e:
                  err = machine.execute("cat /tmp/vmtest-run.err /tmp/vmtest-run.out")[1]
                  raise AssertionError(f"flatnix run did not start the program: {e}\n{err[-4000:]}") from e
              args, info_text, secret = run_output(sh("cat /tmp/vmtest-run.out"))
              check(args == "hold two words", f"arguments {args!r}")
              info = check_flatpak_info(info_text, APP)
              iid = info["Instance"]["instance-id"]
              host_info = sh(f"cat {RUNTIME}/.flatpak/{iid}/info")
              check(host_info == info_text, "host instance info differs from /.flatpak-info")
              check(secret == "hidden", "the home directory is visible")
              check("sandboxed as " + APP in sh("cat /tmp/vmtest-run.err"), "no notice of the app ID")
              alice(f"touch {HOME}/.var/app/{APP}/data/vmtest-release")
              machine.wait_until_succeeds("grep -q DONE /tmp/vmtest-run.out", timeout=60)

          with subtest("--app-id names the app ID and its Flathub entry"):
              out = alice_run(f"{RUN} --app-id org.gnome.Calculator {HOME}/flake", "/tmp/vmtest-run-id.err")
              _, info_text, _ = run_output(out)
              info = parse_keyfile(info_text)
              check(info["Application"]["name"] == "org.gnome.Calculator", f"name {info['Application']}")
              prog = alice_run(
                  f"{RUN} --print-wrapper --app-id org.gnome.Calculator {HOME}/flake", "/tmp/vmtest-run-id2.err"
              ).strip().splitlines()[-1]
              prof = read_json(prog.rsplit("/bin/", 1)[0] + "/share/flatnix/org.gnome.Calculator.profile.json")
              check(prof["match"]["method"] == "override" and prof["match"]["source"] == "flathub", f"match {prof['match']}")

          with subtest("the flake's code reads neither the environment nor a file by its absolute path"):
              # VMTEST_LEAK is set in RUN: envProbe throws if it can see it
              out = alice_run(f"{RUN} --print-wrapper {HOME}/flake#envProbe", "/tmp/vmtest-run-env.err")
              check(out.strip().splitlines()[-1].endswith("/bin/gnome-calculator"), f"envProbe {out!r}")
              status, _ = machine.execute(as_alice(f"{RUN} --print-wrapper {HOME}/flake#homeProbe 2>/tmp/vmtest-run-home.err"))
              err = sh("cat /tmp/vmtest-run-home.err")
              check(status != 0 and "pure evaluation" in err, f"homeProbe: status {status}, {err[-2000:]}")
    '';
}
