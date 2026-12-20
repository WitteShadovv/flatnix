# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-imperative-run: `flatnix run` (security.flatnix.imperativeRun,
# docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7). Off by default:
# no /etc/flatnix/wrap.nix, no `imperativeRun` in the command's
# configuration and nothing new in a wrapper's spec. On: the file exists and
# the configuration names its store path, and lib.wrapImperative applies only the global
# settings (never `apps` entries, excludes or a policy of the settings),
# forces wrapping and marks the spec, so the builder takes no identity from
# the package (lib/tests/test_mkprofile.py ImperativeRun). Imported by
# tests/flake-checks.nix.
{
  pkgs,
  mkSystem,
  enabled,
  evalCheck,
}:
let
  inherit (pkgs) lib;
  json = builtins.toJSON;

  on = mkSystem {
    security.flatnix = {
      enable = true;
      imperativeRun.enable = true;
      x11 = "deny";
    };
  };
  # enabled without the main switch: nothing
  offMain = mkSystem { security.flatnix.imperativeRun.enable = true; };
  etc = sys: sys.config.environment.etc;
  commandOf =
    sys:
    lib.findFirst (
      p: lib.hasPrefix "flatnix-command-" (p.name or "")
    ) (throw "eval-imperative-run: no flatnix command") sys.config.environment.systemPackages;
  configOf = sys: builtins.fromJSON (builtins.unsafeDiscardStringContext (commandOf sys).config);

  flatnixLib = import ../../lib { inherit pkgs; };
  specOf = args: (flatnixLib.wrapImperative ({ package = pkgs.swayimg; } // args)).flatnixSpec;
  plain = specOf { };
  withSettings = specOf {
    settings = {
      options.x11 = "deny";
      # not global settings of `flatnix run`: ignored
      overrides.swayimg.permissions = [ "--filesystem=home" ];
      policy = "unsandboxed";
      exclude = [ "swayimg" ];
      useBuiltinExcludes = true;
    };
  };
  withId = specOf { appId = "org.example.App"; };
  regular = (enabled.config.security.flatnix.wrapPackage pkgs.swayimg).flatnixSpec;
  wrapFile = (etc on)."flatnix/wrap.nix".source;
in
{
  eval-imperative-run =
    assert lib.assertMsg (
      enabled.options.security.flatnix.imperativeRun.enable.default == false
    ) "eval-imperative-run: imperativeRun.enable is not off by default";
    assert lib.assertMsg (
      !((etc enabled) ? "flatnix/wrap.nix") && !((configOf enabled) ? imperativeRun)
    ) "eval-imperative-run: flatnix run is set up by default: ${json (configOf enabled)}";
    assert lib.assertMsg (
      !((etc offMain) ? "flatnix/wrap.nix")
    ) "eval-imperative-run: /etc/flatnix/wrap.nix without security.flatnix.enable";
    assert lib.assertMsg
      ((configOf on).imperativeRun or null == builtins.unsafeDiscardStringContext "${wrapFile}")
      "eval-imperative-run: the command does not name the store path of wrap.nix: ${json (configOf on)}";
    assert lib.assertMsg (
      !(regular ? imperativeRun) && !regular.force
    ) "eval-imperative-run: an installed wrapper's spec changed";
    assert lib.assertMsg (
      plain.imperativeRun == true
      && plain.force
      && plain.policy == "strict"
      && plain.useBuiltinExcludes == false
      && plain.overrides == { }
      && plain.appIdOverride == null
      && plain.exclude == [ ]
    ) "eval-imperative-run: wrapImperative spec ${json (builtins.removeAttrs plain [ "package" ])}";
    assert lib.assertMsg (
      withSettings.profileDefaults.options.x11 == "deny"
      && withSettings.overrides == { }
      && withSettings.policy == "strict"
      && withSettings.exclude == [ ]
      && withSettings.useBuiltinExcludes == false
    ) "eval-imperative-run: settings beyond the global options applied";
    assert lib.assertMsg (
      withId.appIdOverride == "org.example.App"
      && withId.overrides.swayimg.appId or null == "org.example.App"
    ) "eval-imperative-run: --app-id does not reach the spec";
    evalCheck "eval-imperative-run" wrapFile.drvPath;
}
