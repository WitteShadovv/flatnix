# SPDX-License-Identifier: LGPL-2.1-or-later
#
# vm-home-manager-*: the flatnix Home Manager module with the real Home
# Manager (the flake's checks-only `home-manager` input).
#
# mode = "nixos" (vm-home-manager-nixos): HM's NixOS module with
#   `useUserPackages = true` and `useGlobalPkgs = true`, flatnix enabled in
#   NixOS (the HM module is injected through sharedModules and inherits
#   `apps.*`). Two test apps in `home-manager.users.alice.home.packages`:
#   * each is its own wrapper with its own profile (wrapped individually);
#   * `home-manager-path` is what /etc/profiles/per-user/alice is built from
#     (the NixOS hook passed it through), and its bin/ entries are the
#     wrapper scripts;
#   * the app runs sandboxed in alice's session (common sandbox checks,
#     /.flatpak-info, strict profile), and neither the per-user profile nor
#     home-manager-path is visible in its /nix/store.
#
# mode = "standalone" (vm-home-manager-standalone): no flatnix NixOS module
#   at all (Home Manager "on any Linux": no /etc/flatnix/host.json, host
#   closures through the launcher's nix-store fallback). alice activates a
#   `homeManagerConfiguration` activationPackage herself; the apps in
#   ~/.nix-profile are wrapper scripts, run sandboxed with the same checks,
#   and neither ~/.nix-profile nor home-manager-path is visible inside.
{
  pkgs,
  flatnixModule,
  common,
  home-manager,
  flatnixHomeModule,
  mode,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;

  # A second app: wrapped on its own, next to the strict test app.
  otherApp = common.mkTestApp {
    pname = "flatnix-vmtest-hmother";
    desktopId = "flatnix-vmtest-hmother";
  };

  hmUser.home = {
    stateVersion = "26.05";
    # nixpkgs and Home Manager are locked independently
    enableNixpkgsReleaseCheck = false;
    packages = [
      common.strictApp
      otherApp
    ];
  };

  standalone = home-manager.lib.homeManagerConfiguration {
    inherit pkgs;
    modules = [
      flatnixHomeModule
      hmUser
      {
        home.username = common.user;
        home.homeDirectory = common.home;
        security.flatnix = {
          enable = true;
          apps.flatnix-vmtest-strict.envPassthrough = common.probeEnv;
        };
      }
    ];
  };
in
{
  name = "flatnix-home-manager-${mode}";

  nodes.machine =
    { ... }:
    {
      imports = [
        common.sessionModule
      ]
      ++ lib.optionals (mode == "nixos") [
        flatnixModule
        home-manager.nixosModules.home-manager
      ];
      config =
        if mode == "nixos" then
          {
            security.flatnix = {
              enable = true;
              # set in NixOS, inherited by the injected HM module
              apps.flatnix-vmtest-strict.envPassthrough = common.probeEnv;
            };
            home-manager = {
              useUserPackages = true;
              useGlobalPkgs = true;
              users.${common.user} = hmUser;
            };
          }
        else
          {
            # in the VM's Nix database, so that alice's activation can add
            # it to her profile through the daemon
            system.extraDependencies = [ standalone.activationPackage ];
          };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly mode;
        activation = if mode == "standalone" then "${standalone.activationPackage}" else null;
      }
      // common.nodeCfg nodes
    )
    + ''
      MODE = CFG["mode"]

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          if MODE == "nixos":
              machine.wait_for_unit(f"home-manager-{CFG['user']}.service")
              PROFILE = f"/etc/profiles/per-user/{CFG['user']}"
              check(
                  sh("test -e /etc/flatnix/host.json && echo yes").strip() == "yes",
                  "/etc/flatnix/host.json missing",
              )
          else:
              with subtest("standalone activation"):
                  check(
                      machine.execute("test -e /etc/flatnix/host.json")[0] != 0,
                      "/etc/flatnix/host.json exists without the NixOS module",
                  )
                  alice(f"{CFG['activation']}/activate")
                  PROFILE = alice(f"realpath {HOME}/.nix-profile").strip()
          strict_real = sh(f"realpath {PROFILE}/bin/flatnix-vmtest-strict-check").strip()
          machine.log(f"profile {PROFILE}; strict-check resolves to {strict_real}")

          with subtest("home-manager-path passes through, packages wrapped individually"):
              # The profile's entry leads through home-manager-path (not a
              # wrapper of it) to the app's own wrapper.
              hm_root = sh(f"{CFG['hostcheck']} chain-roots {PROFILE}/bin/flatnix-vmtest-strict-check").split()
              hm_paths = [r for r in hm_root if r.endswith("-home-manager-path")]
              check(len(hm_paths) == 1, f"no single home-manager-path on the chain: {hm_root}")
              HMP = hm_paths[0]
              run_s, prof_s, orig_s = wrapper_script(f"{PROFILE}/bin/flatnix-vmtest-strict-check")
              run_o, prof_o, orig_o = wrapper_script(f"{PROFILE}/bin/flatnix-vmtest-hmother-check")
              check(prof_s != prof_o, f"both apps share one profile: {prof_s}")
              check(store_root(prof_s) != store_root(prof_o), "both apps share one wrapper")
              for p in (prof_s, prof_o, orig_s, orig_o):
                  check(not p.startswith(HMP), f"{p} lies inside home-manager-path (aggregate wrapped)")
              prof = read_json(prof_s)
              APP = prof["appId"]
              check(APP.startswith("org.flatnix."), f"app id {APP}")
              check(prof["match"]["source"] == "strict", f"source {prof['match']['source']}")
              check(read_json(prof_o)["appId"] != APP, "both apps got the same app ID")
              hc = prof["hostClosures"]
              if MODE == "nixos":
                  check(hc["index"] == ["/etc/flatnix/host.json"], f"hostClosures {hc}")
              else:
                  check(hc["index"] == [] and hc["fallback"] == "nix-store", f"hostClosures {hc}")
                  ns = prof["tools"].get("nixStore", "")
                  check(ns.startswith("/nix/store/") and ns.endswith("/bin/nix-store"), f"tools.nixStore {ns}")
              # inherited from NixOS (mode nixos) / set in HM (standalone)
              check(
                  "PROBE_LABEL" in prof["options"]["extraEnvPassthrough"],
                  f"envPassthrough not applied: {prof['options']['extraEnvPassthrough']}",
              )

          with subtest("app runs sandboxed in the user session"):
              BIN = f"{PROFILE}/bin/flatnix-vmtest-strict-check"
              res = run_checker(BIN)
              probe = run_probe(f"{PROFILE}/bin/flatnix-vmtest-strict-probe")
              info = check_common_sandbox(res, probe, APP, prof)
              check(info["Application"]["name"] == APP, f"/.flatpak-info names {info['Application']}")
              check_no_home(res, probe)
              check(res["interfaces"] == ["lo"], f"interfaces {res['interfaces']}")
              store = set(res["nix_store"])
              for root in (realpath_root(PROFILE), HMP):
                  check(root is not None, f"{PROFILE} is not in the store")
                  assert root is not None
                  check(
                      root.split("/")[3] not in store,
                      f"profile aggregate {root} visible in the sandbox /nix/store",
                  )

          with subtest("host closures (fonts) reach the sandbox"):
              # the store root /etc/fonts resolves to (bound with its
              # closure), from host.json (nixos) or the launcher's nix-store
              # fallback (standalone); intermediate hops of the chain need not
              # be bound
              for p in ("/etc/fonts", "/etc/fonts/fonts.conf"):
                  r = realpath_root(p)
                  check(r is not None, f"{p} is not in the store")
                  assert r is not None
                  check(r.split("/")[3] in store, f"{p} ({r}) missing in the sandbox /nix/store")
              if MODE == "standalone":
                  n = int(sh(f"ls -A {RUNTIME}/.flatnix/cache/v2 | wc -l").strip())
                  check(n > 0, "the nix-store fallback cache is empty")
                  machine.log(f"nix-store fallback: {n} cached closures")

          with subtest("the second app runs under its own app ID"):
              res2 = run_checker(f"{PROFILE}/bin/flatnix-vmtest-hmother-check")
              app2 = read_json(prof_o)["appId"]
              info2 = check_flatpak_info(res2["flatpak_info"], app2)
              check(info2["Application"]["name"] == app2, f"/.flatpak-info names {info2['Application']}")
              check(res2["env"].get("FLATPAK_ID") == app2, f"FLATPAK_ID={res2['env'].get('FLATPAK_ID')}")
    '';
}
