# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-warnings: the module warnings that say a program runs unsandboxed
# or a setting has no effect. Each case gets exactly one matching warning,
# and none once its trigger is removed (the base system has no warnings at
# all, see eval-nixos). Home Manager: the stub here, the real Home Manager
# in tests/eval/home-manager.nix. Imported by tests/flake-checks.nix.
#
# eval-fhs-disabled: the warning for `fhs.enable = false`, which names the
# FHS packages it leaves unsandboxed (docs/security-tradeoffs.md 7.1).
{
  pkgs,
  mkSystem,
  enabled,
  hmStub,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  count = infix: ws: builtins.length (lib.filter (lib.hasInfix infix) ws);
  on =
    extra:
    mkSystem {
      imports = [ extra ];
      security.flatnix.enable = true;
    };
  byName =
    sys: n:
    lib.findFirst (x: (x.pname or (lib.getName x)) == n) null sys.config.environment.systemPackages;
  isWrapped = x: x != null && (x.flatnixWrapped or false);
  # rawReferences only names programs of packages that are likely GUI apps
  # at evaluation time (here: the last component of a Flathub app ID,
  # org.flameshot.Flameshot)
  calc = pkgs.flameshot;
  calcExec = "${calc}/bin/flameshot";

  # A module that re-declares environment.systemPackages (no `apply`, so it
  # merges); `_file` is what the warning names.
  foreignDecl = {
    _file = "/flatnix-test/foreign-system-packages.nix";
    options.environment.systemPackages = lib.mkOption { };
  };

  fhs32 = pkgs.buildFHSEnv {
    name = "flatnix-eval-fhs32";
    multiArch = true;
    runScript = pkgs.writeShellScript "flatnix-eval-fhs32-run" ''exec "$@"'';
    extraInstallCommands = ''
      mkdir -p $out/share/applications
      printf '[Desktop Entry]\nType=Application\nName=fhs32\nExec=flatnix-eval-fhs32\n' \
        > $out/share/applications/flatnix-eval-fhs32.desktop
    '';
  };

  # A package that opts itself out of sandboxing (passthru.flatnixSkip,
  # security-tradeoffs.md 5.6). flatnix's own packages (the `flatpak`
  # shim, flatnix-migrate, the `flatnix` command) do so too: the base
  # system and the Home Manager stub install them and have no warning.
  optOut = pkgs.runCommand "flatnix-eval-optout-1.0" { passthru.flatnixSkip = true; } "mkdir $out";
  optOutInfix = "(`passthru.flatnixSkip`)";
  # Packages that say they are flatnix wrappers (flatnixWrapped) that the
  # configuration did not make; one that also opts out names itself in the
  # warning, never its claimed `unwrapped`.
  claimed = pkgs.runCommand "flatnix-eval-claimed-1.0" {
    passthru = {
      flatnixWrapped = true;
      unwrapped = pkgs.hello;
    };
  } "mkdir $out";
  claimedInfix = "(`flatnixWrapped`)";
  skipClaim = pkgs.runCommand "flatnix-eval-skipclaim-1.0" {
    passthru = {
      flatnixSkip = true;
      flatnixWrapped = true;
      unwrapped = pkgs.hello;
    };
  } "mkdir $out";
  # Opt-outs with forged wrapper attributes count as no wrapper anywhere:
  # not in the permissions manifest (flatnixCli: not a cli sandbox of the
  # module) and not as the wrapper of `calc` for the raw-reference warning.
  forgedCli = pkgs.runCommand "flatnix-eval-forgedcli-1.0" {
    passthru = {
      flatnixSkip = true;
      flatnixWrapped = true;
      flatnixCli.name = "forgedcli";
      unwrapped = pkgs.hello;
    };
  } "mkdir $out";
  forgedCalc = pkgs.runCommand "flatnix-eval-forgedcalc-1.0" {
    passthru = {
      flatnixSkip = true;
      flatnixWrapped = true;
      unwrapped = calc;
    };
  } "mkdir $out";
  forgedSys = on {
    environment.systemPackages = [
      forgedCli
      forgedCalc
    ];
    systemd.user.services.calc.serviceConfig.ExecStart = calcExec;
  };
  outPathOf = p: builtins.unsafeDiscardStringContext p.outPath;
  reportEntry =
    sys: n: lib.findFirst (e: e.pname == n) null sys.config.system.build.flatnixReport.flatnix.report;

  # [ name, module with the trigger, module without it, warning infix ]
  cases = [
    [
      "portal off"
      { xdg.portal.enable = lib.mkForce false; }
      { }
      "`xdg.portal.enable` is false"
    ]
    [
      "foreign environment.systemPackages declaration"
      foreignDecl
      { }
      "/flatnix-test/foreign-system-packages.nix"
    ]
    [
      "raw store path in a user unit"
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.serviceConfig.ExecStart = calcExec;
      }
      (
        { config, ... }:
        {
          environment.systemPackages = [ calc ];
          systemd.user.services.calc.serviceConfig.ExecStart =
            "${config.security.flatnix.wrapPackage calc}/bin/flameshot";
        }
      )
      "systemd.user.services.calc.ExecStart -> flameshot"
    ]
    [
      "raw store path in an autostart entry"
      {
        environment.systemPackages = [ calc ];
        environment.etc."xdg/autostart/calc.desktop".text = ''
          [Desktop Entry]
          Type=Application
          Name=calc
          Exec=${calcExec}
        '';
      }
      (
        { config, ... }:
        {
          environment.systemPackages = [ calc ];
          environment.etc."xdg/autostart/calc.desktop".text = ''
            [Desktop Entry]
            Type=Application
            Name=calc
            Exec=${config.security.flatnix.wrapPackage calc}/bin/flameshot
          '';
        }
      )
      ''environment.etc."xdg/autostart/calc.desktop" -> flameshot''
    ]
    [
      "apps key with a typo"
      { security.flatnix.apps.gnome-calculatr.permissions = [ "--share=network" ]; }
      { security.flatnix.apps.gnome-calculator.permissions = [ "--share=network" ]; }
      ''apps."gnome-calculatr" (did you mean "gnome-calculator"?)''
    ]
    [
      "built-in exclude"
      { environment.systemPackages = [ pkgs.gnome-boxes ]; }
      {
        environment.systemPackages = [ pkgs.gnome-boxes ];
        security.flatnix.exclude = [ "gnome-boxes" ];
      }
      "built-in exclude list"
    ]
    [
      "built-in excludes off"
      { environment.systemPackages = [ pkgs.gnome-boxes ]; }
      {
        environment.systemPackages = [ pkgs.gnome-boxes ];
        security.flatnix.useBuiltinExcludes = false;
      }
      "built-in exclude list"
    ]
    [
      "defaultPolicy unsandboxed"
      { security.flatnix.defaultPolicy = "unsandboxed"; }
      { }
      ''`defaultPolicy = "unsandboxed"`''
    ]
    [
      "package opts itself out (flatnixSkip)"
      { environment.systemPackages = [ optOut ]; }
      {
        environment.systemPackages = [ optOut ];
        security.flatnix.exclude = [ "flatnix-eval-optout" ];
      }
      optOutInfix
    ]
    [
      "D-Bus service package opts itself out (flatnixSkip)"
      { services.dbus.packages = [ optOut ]; }
      {
        services.dbus.packages = [ optOut ];
        security.flatnix.exclude = [ "flatnix-eval-optout" ];
      }
      optOutInfix
    ]
    [
      "unit package opts itself out (flatnixSkip)"
      { systemd.packages = [ optOut ]; }
      {
        systemd.packages = [ optOut ];
        security.flatnix.exclude = [ "flatnix-eval-optout" ];
      }
      optOutInfix
    ]
    [
      "opt-out with forged wrapper attributes is named itself"
      { environment.systemPackages = [ skipClaim ]; }
      {
        environment.systemPackages = [ skipClaim ];
        security.flatnix.exclude = [ "flatnix-eval-skipclaim" ];
      }
      "flatnix-eval-skipclaim"
    ]
    [
      "package claims to be a wrapper"
      { environment.systemPackages = [ claimed ]; }
      {
        environment.systemPackages = [ claimed ];
        security.flatnix.exclude = [ "flatnix-eval-claimed" ];
      }
      claimedInfix
    ]
    [
      "D-Bus service package claims to be a wrapper"
      { services.dbus.packages = [ claimed ]; }
      {
        services.dbus.packages = [ claimed ];
        security.flatnix.extraPackagesToWrap = [ claimed ];
      }
      claimedInfix
    ]
    [
      "user package opts itself out (flatnixSkip)"
      {
        users.users.alice = {
          isNormalUser = true;
          packages = [ optOut ];
        };
      }
      {
        users.users.alice = {
          isNormalUser = true;
          packages = [ optOut ];
        };
        security.flatnix.exclude = [ optOut ];
      }
      optOutInfix
    ]
  ]
  ++ lib.optional pkgs.stdenv.hostPlatform.isx86_64 [
    "32-bit FHS without enable32Bit"
    { environment.systemPackages = [ fhs32 ]; }
    {
      environment.systemPackages = [ fhs32 ];
      hardware.graphics = {
        enable = true;
        enable32Bit = true;
      };
    }
    "flatnix-eval-fhs32"
  ];

  results = map (
    c:
    let
      infix = builtins.elemAt c 3;
    in
    {
      name = builtins.head c;
      with' = count infix (on (builtins.elemAt c 1)).config.warnings;
      without = count infix (on (builtins.elemAt c 2)).config.warnings;
    }
  ) cases;
  wrong = lib.filter (r: r.with' != 1 || r.without != 0) results;

  # useBuiltinExcludes = false also wraps the excluded app; the default
  # leaves it unwrapped
  boxes =
    extra: byName (on ({ environment.systemPackages = [ pkgs.gnome-boxes ]; } // extra)) "gnome-boxes";
  unsandboxed = on { security.flatnix.defaultPolicy = "unsandboxed"; };

  # ------------------------------------------------------------- hmStub
  hm = m: (hmStub.extendModules { modules = [ m ]; }).config.warnings;
  hmCases = [
    [
      "raw store path in a user unit"
      {
        home.packages = [ calc ];
        systemd.user.services.calc.Service.ExecStart = calcExec;
      }
      "systemd.user.services.calc.Service.ExecStart -> flameshot"
    ]
    [
      "apps key with a typo"
      { security.flatnix.apps.gnome-calculatr.permissions = [ "--share=network" ]; }
      ''apps."gnome-calculatr" (did you mean "gnome-calculator"?)''
    ]
    [
      "built-in exclude"
      { home.packages = [ pkgs.gnome-boxes ]; }
      "built-in exclude list"
    ]
    [
      "defaultPolicy unsandboxed"
      { security.flatnix.defaultPolicy = "unsandboxed"; }
      ''`defaultPolicy = "unsandboxed"`''
    ]
    [
      "package opts itself out (flatnixSkip)"
      { home.packages = [ optOut ]; }
      optOutInfix
    ]
    [
      "opt-out with forged wrapper attributes is named itself"
      { home.packages = [ skipClaim ]; }
      "flatnix-eval-skipclaim"
    ]
    [
      "package claims to be a wrapper"
      { home.packages = [ claimed ]; }
      claimedInfix
    ]
  ];
  hmResults = map (c: {
    name = builtins.head c;
    with' = count (builtins.elemAt c 2) (hm (builtins.elemAt c 1));
    without = count (builtins.elemAt c 2) hmStub.config.warnings;
  }) hmCases;
  hmWrong = lib.filter (r: r.with' != 1 || r.without != 0) hmResults;
  hmOptOutExcluded = count optOutInfix (hm {
    home.packages = [ optOut ];
    security.flatnix.exclude = [ "flatnix-eval-optout" ];
  });
  # the report flags the opt-out, not flatnix's own packages
  optOutSys = on { environment.systemPackages = [ optOut ]; };
  optOutReport = optOutSys.config.system.build.flatnixReport.flatnix.report;
  ownOptOuts = lib.filter (
    e: e.evalReason == "flatnixSkip" && e.pname != "flatnix-eval-optout"
  ) optOutReport;
  json = builtins.toJSON;

  # ------------------------------------------------------- FHS mode off
  # `fhs.enable = false` passes every buildFHSEnv package through
  # unsandboxed (docs/security-tradeoffs.md 7.1). Exactly one warning names
  # them; `exclude` and flatnixSkip packages are never wrapped and so not
  # named; with FHS mode on there is none.
  fhsPlain = pkgs.buildFHSEnv {
    name = "flatnix-eval-fhs";
    runScript = pkgs.writeShellScript "flatnix-eval-fhs-run" ''exec "$@"'';
  };
  # The shared package set refuses unfree packages, and the warnings read
  # the wrappers' drvPaths (rawReferences). Steam is never built here, so
  # its licence is replaced in this package set instead of evaluating a
  # second nixpkgs with an unfree exception (CONTRIBUTING.md, "Evaluation
  # cost").
  steamModule = {
    programs.steam = {
      enable = true;
      package = pkgs.steam.override {
        steam-unwrapped = pkgs.steam-unwrapped.overrideAttrs (o: {
          meta = o.meta // {
            license = lib.licenses.free;
          };
        });
      };
    };
  };
  fhsInfix = "`fhs.enable = false`";
  fhsWarnings = ws: lib.filter (lib.hasInfix fhsInfix) ws;
  # the names line of the one warning, or null
  fhsNames =
    ws:
    let
      w = fhsWarnings ws;
      m = builtins.match ".*UNSANDBOXED:\n  ([^\n]*)\n.*" (builtins.head w);
    in
    if builtins.length w == 1 && m != null then builtins.head m else null;
  fhsOff =
    extra:
    on {
      imports = [ extra ];
      security.flatnix.fhs.enable = false;
    };
  fhsCases = {
    nixos-off = fhsNames (fhsOff { environment.systemPackages = [ fhsPlain ]; }).config.warnings;
    nixos-excluded =
      fhsWarnings
        (fhsOff {
          environment.systemPackages = [ fhsPlain ];
          security.flatnix.exclude = [ "flatnix-eval-fhs" ];
        }).config.warnings;
    nixos-skipped =
      fhsWarnings
        (fhsOff { environment.systemPackages = [ (fhsPlain // { flatnixSkip = true; }) ]; })
        .config.warnings;
    nixos-on = fhsWarnings (on { environment.systemPackages = [ fhsPlain ]; }).config.warnings;
    hm-off = fhsNames (hm {
      security.flatnix.fhs.enable = false;
      home.packages = [ fhsPlain ];
    });
    hm-excluded = fhsWarnings (hm {
      security.flatnix.fhs.enable = false;
      security.flatnix.exclude = [ "flatnix-eval-fhs" ];
      home.packages = [ fhsPlain ];
    });
    hm-on = fhsWarnings (hm {
      home.packages = [ fhsPlain ];
    });
  }
  # programs.steam needs the i686 package set (enable32Bit). steam-run, which
  # it also installs, is a built-in exclude and stays unwrapped either way.
  // lib.optionalAttrs pkgs.stdenv.hostPlatform.isx86_64 {
    steam-off = fhsNames (fhsOff steamModule).config.warnings;
    steam-excluded =
      fhsWarnings
        (fhsOff {
          imports = [ steamModule ];
          security.flatnix.exclude = [ "steam" ];
        }).config.warnings;
  };
  fhsExpected = {
    nixos-off = "flatnix-eval-fhs";
    nixos-excluded = [ ];
    nixos-skipped = [ ];
    nixos-on = [ ];
    hm-off = "flatnix-eval-fhs";
    hm-excluded = [ ];
    hm-on = [ ];
  }
  // lib.optionalAttrs pkgs.stdenv.hostPlatform.isx86_64 {
    steam-off = "steam";
    steam-excluded = [ ];
  };
  fhsWrong = lib.filterAttrs (n: v: v != fhsExpected.${n}) fhsCases;
in
{
  eval-warnings =
    assert lib.assertMsg (
      enabled.config.warnings == [ ]
    ) "eval-warnings: the base system warns: ${toString enabled.config.warnings}";
    assert lib.assertMsg (wrong == [ ]) "eval-warnings: NixOS: ${json wrong}";
    assert lib.assertMsg (hmWrong == [ ]) "eval-warnings: Home Manager stub: ${json hmWrong}";
    assert lib.assertMsg (
      hmOptOutExcluded == 0
    ) "eval-warnings: Home Manager stub: exclude does not acknowledge a flatnixSkip package";
    assert lib.assertMsg (
      (reportEntry optOutSys "flatnix-eval-optout").selfOptOut or false
      && ownOptOuts != [ ]
      && lib.all (e: !(e.selfOptOut or true)) ownOptOuts
    ) "eval-warnings: the report does not flag exactly the package that opts itself out";
    assert lib.assertMsg (
      !(lib.hasInfix (outPathOf forgedCli) forgedSys.config.system.build.flatnixPermissions.roots)
    ) "eval-warnings: an opt-out with forged flatnixCli/flatnixWrapped is in the permissions manifest";
    assert lib.assertMsg (
      count "-> flameshot" forgedSys.config.warnings == 0
    ) "eval-warnings: an opt-out with a forged `unwrapped` counts as a wrapper of it";
    assert lib.assertMsg (
      !isWrapped (boxes { })
      && isWrapped (boxes {
        security.flatnix.useBuiltinExcludes = false;
      })
    ) "eval-warnings: useBuiltinExcludes does not decide whether gnome-boxes is wrapped";
    assert lib.assertMsg (
      (byName unsandboxed "swayimg").flatnixSpec.policy == "unsandboxed"
    ) "eval-warnings: defaultPolicy does not reach the wrapper spec";
    evalCheck "eval-warnings" (json (results ++ hmResults));

  eval-fhs-disabled =
    assert lib.assertMsg (fhsWrong == { }) "eval-fhs-disabled: ${json fhsWrong}";
    evalCheck "eval-fhs-disabled" (json fhsCases);
}
