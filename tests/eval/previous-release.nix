# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-previous-release: an upgrade from the previous release keeps
# evaluating. tests/fixtures/previous-release/ is the default flake template
# (`nix flake init -t github:WitteShadovv/flatnix`) as the release named in
# its `release` file shipped it, unchanged; a user who made their system
# from it and updates the flatnix input gets this flake's module.
#
#   - The template's flake, with this flake as its `flatnix` input, gives
#     the system it names, whose toplevel evaluates without warnings or
#     failed assertions, with the sample app wrapped.
#   - What this line changed on purpose fails with its own message only:
#     two installed packages with one app ID, which the previous release
#     allowed, fail with the one-package-per-app-ID assertion (and no
#     other failure or warning), and the `appId` line it suggests fixes it
#     (docs/troubleshooting.md, "Two packages with one app ID").
#   - The fixture is of this release line or the one before (by VERSION),
#     so that it cannot stay at an old release unnoticed: after a
#     release, copy the release's templates/default there
#     (docs/releasing.md, section 2).
#
# Imported by tests/flake-checks.nix. Evaluation only.
{
  pkgs,
  self,
  nixpkgs,
  evalCheck,
}:
let
  inherit (pkgs) lib;
  root = ../..;
  dir = root + "/tests/fixtures/previous-release";
  release = lib.removePrefix "v" (lib.trim (builtins.readFile (dir + "/release")));
  version = lib.trim (builtins.readFile (root + "/VERSION"));

  # (major, minor) as one comparable number
  line =
    v:
    let
      p = map lib.toInt (lib.take 2 (lib.splitString "." v));
    in
    builtins.head p * 1000 + builtins.elemAt p 1;
  # the fixture may lag by one release line: 0.3.x is fine for 0.4.0, not
  # for 0.5.0 (as tests/probe/launcher_stamp.py --check-age)
  recent = line release >= line version - 1 && line release <= line version;

  # The template's flake with this flake as its input. Its nixosSystem call
  # is caught, to swap the module that sets nixpkgs.hostPlatform (to
  # x86_64-linux) for the checks' shared package set (tests/shared-pkgs.nix):
  # the system is the same, for this check's platform, without a nixpkgs
  # of its own. Every other module is the template's.
  outputs = (import (dir + "/flake.nix")).outputs {
    nixpkgs = nixpkgs // {
      lib = nixpkgs.lib // {
        nixosSystem = args: args;
      };
    };
    flatnix = self;
  };
  call = outputs.nixosConfigurations.flatnix-demo;
  setsPlatform = m: builtins.isAttrs m && m ? nixpkgs;
  platformModules = lib.filter setsPlatform call.modules;
  base =
    assert lib.assertMsg
      (
        builtins.attrNames call == [ "modules" ]
        && builtins.length platformModules == 1
        && builtins.attrNames (builtins.head platformModules) == [ "nixpkgs" ]
        && builtins.attrNames (builtins.head platformModules).nixpkgs == [ "hostPlatform" ]
      )
      "eval-previous-release: the template's nixosSystem call has no single module that sets only the host platform: update tests/eval/previous-release.nix";
    nixpkgs.lib.nixosSystem {
      modules = [ (import ../shared-pkgs.nix pkgs) ] ++ lib.filter (m: !setsPlatform m) call.modules;
    };
  cfgWith = m: (base.extendModules { modules = [ m ]; }).config;

  failed = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);
  show = l: lib.concatStringsSep " | " l;
  byName = list: n: lib.findFirst (x: (x.pname or (lib.getName x)) == n) null list;

  cfg = base.config;

  # 0.4's intended break: two packages with one explicit app ID
  fake =
    name:
    pkgs.runCommand "${name}-1.0" { } ''
      mkdir -p $out/bin $out/share/applications
      printf '#!/bin/sh\n' > $out/bin/${name}
      chmod +x $out/bin/${name}
      printf '[Desktop Entry]\nType=Application\nName=${name}\nExec=${name}\n' \
        > $out/share/applications/${name}.desktop
    '';
  clashApps = {
    upgradeapp.appId = "io.example.upgradeapp";
    upgradeapp-beta.appId = "io.example.upgradeapp";
  };
  clashing = cfgWith {
    environment.systemPackages = [
      (fake "upgradeapp")
      (fake "upgradeapp-beta")
    ];
    security.flatnix.apps = clashApps;
  };
  fixedCfg = cfgWith {
    environment.systemPackages = [
      (fake "upgradeapp")
      (fake "upgradeapp-beta")
    ];
    security.flatnix.apps = clashApps // {
      upgradeapp-beta.appId = "io.example.upgradeapp.beta";
    };
  };
  clashFailures = failed clashing;
in
{
  eval-previous-release =
    assert lib.assertMsg recent
      "eval-previous-release: tests/fixtures/previous-release is of ${release}, more than one release line from VERSION (${version}): copy templates/default of the newest release there and set its `release` file (docs/releasing.md, section 2)";
    assert lib.assertMsg (
      cfg.warnings == [ ]
    ) "eval-previous-release: ${release}'s template warns: ${show cfg.warnings}";
    assert lib.assertMsg (
      failed cfg == [ ]
    ) "eval-previous-release: ${release}'s template fails: ${show (failed cfg)}";
    assert lib.assertMsg ((byName cfg.environment.systemPackages "gnome-calculator").flatnixWrapped
      or false
    ) "eval-previous-release: ${release}'s sample app (gnome-calculator) is not wrapped";
    assert lib.assertMsg
      (
        builtins.length clashFailures == 1
        && lib.hasInfix "more than one installed package" (builtins.head clashFailures)
        && lib.hasInfix "io.example.upgradeapp" (builtins.head clashFailures)
        && lib.hasInfix "appId" (builtins.head clashFailures)
      )
      "eval-previous-release: two packages with one app ID: expected only the one-package-per-app-ID failure, got: ${show clashFailures}";
    assert lib.assertMsg (
      clashing.warnings == [ ]
    ) "eval-previous-release: two packages with one app ID: warnings: ${show clashing.warnings}";
    assert lib.assertMsg (failed fixedCfg == [ ] && fixedCfg.warnings == [ ])
      "eval-previous-release: the suggested appId line does not fix the clash: ${
        show (failed fixedCfg ++ fixedCfg.warnings)
      }";
    evalCheck "eval-previous-release" cfg.system.build.toplevel.drvPath;
}
