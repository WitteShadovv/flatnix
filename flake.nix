# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix: run the GUI apps installed through NixOS / Home Manager in
# Flatpak's bubblewrap sandbox, minus the built-in excludes and desktop
# components. See README.md, docs/architecture.md,
# docs/interfaces.md and docs/profile-schema.md.
{
  description = "flatnix: Flatpak's bubblewrap sandbox with Flathub's permissions for Nix-installed GUI applications";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # Used ONLY by `checks` (tests/home-manager.nix, tests/vm/home-manager.nix):
    # the flatnix modules do not need it. Inputs are fetched lazily, so
    # consumers that never evaluate `checks` do not download it; to keep its
    # lock entry out of their flake.lock as well:
    # `inputs.flatnix.inputs.home-manager.follows = "";` (docs/configuration.md,
    # "The `home-manager` flake input").
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      ...
    }@inputs:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f system nixpkgs.legacyPackages.${system});

      # The Nix library for any `pkgs`. It builds the launcher, filters and
      # DB from that same `pkgs` (lib/default.nix defaults), so with the
      # flake's own nixpkgs this gives exactly `packages.<system>.*`.
      mkFlatnix = pkgs: import ./lib { inherit pkgs; };

      # Everything the flake provides as packages, for one `pkgs`. Shared by
      # `packages` and `overlays.default`.
      mkPackages =
        pkgs:
        let
          seccomp-gen = pkgs.callPackage ./seccomp/package.nix { };
          seccomp-filters = pkgs.callPackage ./seccomp/filters.nix { flatnix-seccomp-gen = seccomp-gen; };
          # the filters only feed the dry-run launches of its tests
          flatnix-run = pkgs.callPackage ./launcher/package.nix {
            seccompFilters = seccomp-filters;
            requireSeccompFilters = true;
          };
        in
        {
          inherit flatnix-run seccomp-gen seccomp-filters;
          # Probe-hook build (FLATNIX_PROBE honoured); for tests only, never the module default.
          flatnix-run-probe = flatnix-run.override { withProbeHook = true; };
          flathub-db = pkgs.callPackage ./db { };
          # The build-time wrapper builder (Python, stdlib only).
          mkprofile = pkgs.buildPackages.callPackage ./lib/mkprofile/package.nix { };
          # Copies existing app data into ~/.var/app/<appId> (the modules
          # install it with their app indexes; this one reads /etc/flatnix/apps.json).
          flatnix-migrate = pkgs.callPackage ./migrate/package.nix { };
          # Rendered option docs (markdown + JSON) for both modules.
          options-doc = pkgs.callPackage ./modules/options-doc.nix { };
          # zypak + flatnix's entry into it (docs/spawn.md 6.1).
          zypak = pkgs.callPackage ./zypak/package.nix { };
          # Static so that it can be bind-mounted alone into any sandbox.
          probe = pkgs.pkgsStatic.callPackage ./tests/probe/package.nix { };
        };

      # `nix run .#demo-vm` (examples/demo-vm/configuration.nix): the
      # template's system with a second app, a fake secret and a session
      # that starts by itself, in a VM with a throwaway disk. On the flake's
      # own package set (tests/shared-pkgs.nix), as the template-default
      # check evaluates the template.
      demoVm =
        pkgs:
        let
          inherit
            (nixpkgs.lib.nixosSystem {
              modules = [
                (import ./tests/shared-pkgs.nix pkgs)
                self.nixosModules.default
                ./examples/demo-vm/configuration.nix
              ];
            })
            config
            ;
        in
        pkgs.writeShellApplication {
          name = "flatnix-demo-vm";
          runtimeInputs = [ pkgs.coreutils ];
          text = ''
            dir=$(mktemp -d "''${TMPDIR:-/tmp}/flatnix-demo.XXXXXX")
            trap 'rm -rf "$dir"' EXIT
            if [ ! -w /dev/kvm ]; then
              echo "/dev/kvm is missing or not writable (no virtualisation, or you are not in" >&2
              echo "the kvm group): the VM runs emulated, which takes minutes to boot." >&2
            fi
            echo "Booting. A QEMU window opens and the session logs in by itself." >&2
            echo "Stop the VM: sudo poweroff in it (password demo), or close its window." >&2
            cd "$dir"
            # The VM's disk, and its /tmp/xchg share, go to $dir. SHARED_DIR
            # would share a host directory: unset.
            unset SHARED_DIR
            NIX_DISK_IMAGE="$dir/disk.qcow2" TMPDIR="$dir" USE_TMPDIR=1 \
              ${config.system.build.vm}/bin/run-${config.networking.hostName}-vm "$@"
          '';
          meta.description = "A throwaway NixOS VM with flatnix, sway and two sandboxed apps";
        };
    in
    {
      packages = forAllSystems (
        _system: pkgs:
        let
          p = mkPackages pkgs;
        in
        p
        // {
          default = p.flatnix-run;
          demo-vm = demoVm pkgs;
        }
      );

      # The app matrix (docs/app-matrix.md): its test driver and driver
      # script. Not a check, so `nix flake check` never evaluates it.
      legacyPackages = forAllSystems (
        system: pkgs: {
          inherit
            (import ./tests/apps/vm.nix {
              inherit pkgs self;
              packages = self.packages.${system};
            })
            appMatrix
            appMatrixNarrowed
            ;
        }
      );

      # flatnix.lib.wrapPackage { inherit pkgs; package = pkgs.foo; ... }
      #   wraps one package with your `pkgs` (the other arguments are those of
      #   lib/default.nix's wrapPackage, docs/interfaces.md 4).
      # flatnix.lib.mkFlatnix pkgs
      #   the whole library for your `pkgs` (wrapPackage, mkWrapFn, report, ...).
      # flatnix.lib.<system>.*
      #   the same, instantiated with this flake's nixpkgs.
      lib = forAllSystems (_system: mkFlatnix) // {
        inherit mkFlatnix;
        wrapPackage = { pkgs, ... }@args: (mkFlatnix pkgs).wrapPackage (removeAttrs args [ "pkgs" ]);
      };

      nixosModules = {
        default = self.nixosModules.flatnix;
        flatnix = ./modules/nixos.nix;
      };
      homeManagerModules = {
        default = self.homeManagerModules.flatnix;
        flatnix = ./modules/home-manager.nix;
      };
      # The name newer Home Manager documentation uses.
      homeModules = self.homeManagerModules;

      # Adds the flatnix packages to a package set (flatnix-run,
      # flatnix-mkprofile, flatnix-seccomp-filters, flatnix-flathub-db) and
      # the library as `flatnixLib`. The modules do not need it.
      overlays.default =
        final: _prev:
        let
          p = mkPackages final;
        in
        {
          inherit (p) flatnix-run;
          flatnix-mkprofile = p.mkprofile;
          flatnix-seccomp-filters = p.seccomp-filters;
          flatnix-flathub-db = p.flathub-db;
          flatnixLib = mkFlatnix final;
        };

      apps = forAllSystems (
        system: _pkgs: {
          # Refresh db/*.json from Flathub (run from a writable checkout: `nix run .#flathub-db-update -- db`).
          flathub-db-update = {
            type = "app";
            program = "${self.packages.${system}.flathub-db.update}/bin/flathub-db-update";
            meta.description = "Refresh the vendored Flathub permission database";
          };
          # nix run github:WitteShadovv/flatnix#demo-vm: a throwaway NixOS VM
          # with sway and two sandboxed apps (examples/demo-vm/configuration.nix)
          demo-vm = {
            type = "app";
            program = lib.getExe self.packages.${system}.demo-vm;
            meta.description = "Boot a throwaway NixOS VM with flatnix, sway and two sandboxed apps";
          };
          # Check lib/data/aliases.json against Flathub and nixpkgs (run from a checkout).
          check-aliases = {
            type = "app";
            program = "${self.packages.${system}.flathub-db.checkAliases}/bin/flatnix-check-aliases";
            meta.description = "Check the nixpkgs-to-Flathub alias table";
          };
        }
      );

      checks = forAllSystems (
        system: pkgs:
        let
          p = self.packages.${system};
        in
        {
          # The example profiles validate against the normative JSON Schema.
          profile-schema =
            pkgs.runCommand "flatnix-profile-schema-check"
              {
                nativeBuildInputs = [ (pkgs.python3.withPackages (ps: [ ps.jsonschema ])) ];
              }
              ''
                python3 -I - ${./launcher/profile.schema.json} ${./docs/examples}/*.profile.json <<'PY'
                import json, sys, jsonschema
                schema = json.load(open(sys.argv[1]))
                jsonschema.Draft202012Validator.check_schema(schema)
                v = jsonschema.Draft202012Validator(schema)
                bad = 0
                for f in sys.argv[2:]:
                    for e in v.iter_errors(json.load(open(f))):
                        bad += 1
                        print(f"{f}: {e.json_path}: {e.message}")
                sys.exit(1 if bad else 0)
                PY
                touch $out
              '';
          inherit (p) probe;
        }
        # launcher, seccomp, db, lib, module evaluation, consumer system
        // import ./tests/flake-checks.nix {
          inherit pkgs self nixpkgs;
          packages = p;
        }
        # NixOS VM tests (tests/vm)
        // import ./tests {
          inherit pkgs self;
          inherit (inputs) home-manager;
          packages = p;
          flatnix = mkFlatnix pkgs;
        }
      );

      # `nix flake init -t github:WitteShadovv/flatnix`: a NixOS system with
      # flatnix, portals and one sample app (checked by `template-default`).
      templates.default = {
        path = ./templates/default;
        description = "A NixOS system with flatnix, xdg-desktop-portal and a sample app";
      };
      # `nix flake init -t github:WitteShadovv/flatnix#home-manager`: standalone
      # Home Manager with flatnix and one sample app (checked by
      # `template-home-manager`).
      templates.home-manager = {
        path = ./templates/home-manager;
        description = "Standalone Home Manager with flatnix and a sample app";
      };

      # The development shell: linters, formatters, test runners and the git
      # hooks (nix/devshell.nix, CONTRIBUTING.md).
      devShells = forAllSystems (
        _system: pkgs: {
          default = pkgs.callPackage ./nix/devshell.nix { };
          # cargo-fuzz for launcher/fuzz (`just fuzz`)
          fuzz = pkgs.callPackage ./nix/fuzzshell.nix { };
        }
      );

      formatter = forAllSystems (_system: pkgs: pkgs.nixfmt-tree);
    };
}
