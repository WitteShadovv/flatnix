# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-extra-binds: the extraBinds refusal rules (modules/common-options.nix
# bindErrors, architecture.md 6.11), table-driven, and their enforcement by
# the NixOS module, the Home Manager module and `wrapPackage` with
# `enable = false`. Imported by tests/flake-checks.nix.
{
  pkgs,
  mkSystem,
  hmStub,
  evalCheck,
}:
let
  inherit (pkgs) lib;
  common = import ../../modules/common-options.nix {
    inherit lib;
    pkgs = { };
  };

  bind =
    src: extra:
    {
      inherit src;
      dest = null;
      mode = "ro";
    }
    // extra;

  # [ bind, an infix of the error it must get ]. Each row names the reason,
  # so that a rule that stops refusing for its own reason fails here even
  # when another rule happens to refuse the same path.
  refused = [
    # the raw session bus, in every spelling of the runtime directory
    [
      (bind "$XDG_RUNTIME_DIR/bus" { })
      "$XDG_RUNTIME_DIR/bus"
    ]
    [
      (bind "/run/user/1000/bus" { })
      "$XDG_RUNTIME_DIR/bus"
    ]
    [
      (bind "/var/run/user/1000/bus" { })
      "$XDG_RUNTIME_DIR/bus"
    ]
    # raw accessibility bus, compositor socket, whole document store
    [
      (bind "$XDG_RUNTIME_DIR/at-spi/bus" { })
      "$XDG_RUNTIME_DIR/at-spi"
    ]
    [
      (bind "$XDG_RUNTIME_DIR/wayland-0" { })
      "$XDG_RUNTIME_DIR/wayland-0"
    ]
    [
      (bind "$XDG_RUNTIME_DIR/doc" { })
      "$XDG_RUNTIME_DIR/doc"
    ]
    # system bus, nix-daemon socket, raw X11 socket
    [
      (bind "/run/dbus/system_bus_socket" { })
      "under `/run/dbus`"
    ]
    [
      (bind "/var/run/dbus" { })
      "under `/run/dbus`"
    ]
    [
      (bind "/nix/var/nix/daemon-socket" { })
      "under `/nix/var`"
    ]
    [
      (bind "/tmp/.X11-unix/X0" { })
      "under `/tmp/.X11-unix`"
    ]
    # other apps' private data
    [
      (bind "~/.var/app/x" { })
      "~/.var/app"
    ]
    [
      (bind "~/.var" { })
      "~/.var/app"
    ]
    # ancestors of the above
    [
      (bind "/" { })
      "the whole host"
    ]
    [
      (bind "~/" { })
      "the whole home"
    ]
    [
      (bind "/run" { })
      "`/run` or `/run/user`"
    ]
    [
      (bind "/run/user/1000" { })
      "whole runtime directory"
    ]
    [
      (bind "/tmp" { })
      "contains `/tmp/.X11-unix`"
    ]
    [
      (bind "/tmp" { dest = "/mnt/tmp"; })
      "contains `/tmp/.X11-unix`"
    ]
    [
      (bind "/nix" {
        dest = "/mnt/nix";
        mode = "ro";
      })
      "contains `/nix/var`"
    ]
    [
      (bind "/nix/var" { dest = "/mnt/nix-var"; })
      "under `/nix/var`"
    ]
    # destinations
    [
      (bind "~/info" { dest = "/.flatpak-info"; })
      "dest at or under `/.flatpak-info`"
    ]
    [
      (bind "~/x" {
        dest = "/nix/store/x";
        mode = "rw";
      })
      "must be mode `ro`"
    ]
    [
      (bind "~/x" { mode = "dev"; })
      "mode `dev` is only allowed"
    ]
    # malformed
    [
      (bind "/run/media/" { })
      "malformed path"
    ]
    [
      (bind "~/Games/../.ssh" { })
      "malformed path"
    ]
  ];

  accepted = [
    (bind "/run/media" { })
    (bind "~/Games" { mode = "rw"; })
    (bind "/dev/dri" { mode = "dev"; })
    (bind "/tmp/flatnix-shared" { mode = "rw"; })
    (bind "/nix/store" { dest = "/mnt/store"; })
  ];

  show = b: builtins.toJSON b;
  badRefused = lib.filter (
    r: !(lib.any (lib.hasInfix (builtins.elemAt r 1)) (common.bindErrors (builtins.head r)))
  ) refused;
  badAccepted = lib.filter (b: common.bindErrors b != [ ]) accepted;

  # ------------------------------------------------------------ modules
  busBind = [ { src = "$XDG_RUNTIME_DIR/bus"; } ];
  failedMessages = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);
  refusedBind = cfg: lib.any (lib.hasInfix "refused bind") (failedMessages cfg);

  nixosBad = mkSystem {
    security.flatnix = {
      enable = true;
      apps.swayimg.extraBinds = busBind;
    };
  };
  hmBad = hmStub.extendModules {
    modules = [ { security.flatnix.apps.swayimg.extraBinds = busBind; } ];
  };
  # enable = false: no assertions, but `wrapPackage` (usable as a preview)
  # must still refuse to build the profile
  offWith =
    extraBinds:
    mkSystem {
      security.flatnix = {
        enable = false;
        apps.swayimg = { inherit extraBinds; };
      };
    };
  offDrv = sys: builtins.tryEval (sys.config.security.flatnix.wrapPackage pkgs.swayimg).drvPath;
  offBad = offDrv (offWith busBind);
  offGood = offDrv (offWith [ { src = "~/Games"; } ]);
in
{
  eval-extra-binds =
    assert lib.assertMsg (badRefused == [ ])
      "eval-extra-binds: accepted or refused for another reason: ${
        lib.concatMapStringsSep "; " (
          r: "${show (builtins.head r)} -> ${toString (common.bindErrors (builtins.head r))}"
        ) badRefused
      }";
    assert lib.assertMsg (badAccepted == [ ])
      "eval-extra-binds: refused: ${
        lib.concatMapStringsSep "; " (b: "${show b} -> ${toString (common.bindErrors b)}") badAccepted
      }";
    assert lib.assertMsg (refusedBind nixosBad.config)
      "eval-extra-binds: NixOS accepts a bind of the session bus: ${toString (failedMessages nixosBad.config)}";
    assert lib.assertMsg (
      !(builtins.tryEval nixosBad.config.system.build.toplevel.drvPath).success
    ) "eval-extra-binds: the NixOS toplevel with a bind of the session bus evaluates";
    assert lib.assertMsg (refusedBind hmBad.config)
      "eval-extra-binds: Home Manager accepts a bind of the session bus: ${toString (failedMessages hmBad.config)}";
    assert lib.assertMsg (
      !offBad.success
    ) "eval-extra-binds: wrapPackage with enable = false builds a profile that binds the session bus";
    assert lib.assertMsg offGood.success
      "eval-extra-binds: wrapPackage with enable = false and an allowed bind fails";
    evalCheck "eval-extra-binds" (
      builtins.toJSON (map (r: common.bindErrors (builtins.head r)) refused)
    );
}
