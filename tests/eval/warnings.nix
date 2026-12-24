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
  # a GUI app by the curated data (lib/data/aliases.json), installed by no
  # case
  notInstalled = pkgs.vlc;

  # a script around an app: no app itself, so never what an entry meant
  deferred = app: pkgs.writeShellScriptBin "deferred-vlc" "sleep 5; exec ${app}/bin/vlc";
  # the same, not a text file
  deferredBuilt = app: pkgs.runCommand "deferred-vlc" { } "mkdir $out; ln -s ${app}/bin $out/";
  # the same, with the path as plain text (an app fetched when it starts)
  deferredPlain =
    app: pkgs.runCommand "deferred-vlc" { app = builtins.unsafeDiscardStringContext app; } "mkdir $out";
  entry.permissions = [ "--share=network" ];
  plain = pkgs.runCommand "flatnix-eval-plain-1.0" { } "mkdir $out";

  # A module that re-declares environment.systemPackages (no `apply`, so it
  # merges); `_file` is what the warning names.
  foreignDecl = {
    _file = "/flatnix-test/foreign-system-packages.nix";
    options.environment.systemPackages = lib.mkOption { };
  };

  graphics32 = {
    enable = true;
    enable32Bit = true;
  };
  # the warning for a multi-arch FHS environment whose Spawn access is
  # `none` by default (docs/spawn.md 5.1)
  fhsSpawnInfix = "Spawn access `none`";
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
    # docs/security-tradeoffs.md 5.5: the other places that start programs
    # by store path; only references to a program count there
    [
      "raw store path in a compositor configuration"
      {
        environment.systemPackages = [ calc ];
        environment.etc."sway/config".text = "bindsym Mod4+p exec ${calcExec}";
      }
      {
        environment.systemPackages = [ calc ];
        environment.etc."sway/config".text = "output * bg ${calc}/share/icons/hicolor/flameshot.svg fill";
      }
      ''environment.etc."sway/config" -> flameshot''
    ]
    [
      "raw store path in ExecStartPre"
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.serviceConfig.ExecStartPre = "${calcExec} --version";
      }
      (
        { config, ... }:
        {
          environment.systemPackages = [ calc ];
          systemd.user.services.calc.serviceConfig.ExecStartPre =
            "${config.security.flatnix.wrapPackage calc}/bin/flameshot --version";
        }
      )
      "systemd.user.services.calc.ExecStartPre -> flameshot"
    ]
    [
      "raw store path in a user unit's path"
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc = {
          path = [ calc ];
          script = "flameshot";
        };
      }
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.script = "flameshot";
      }
      "systemd.user.services.calc.environment.PATH -> flameshot"
    ]
    [
      "raw store path in a session variable"
      {
        environment.systemPackages = [ calc ];
        environment.sessionVariables.BROWSER = calcExec;
      }
      {
        environment.systemPackages = [ calc ];
        environment.sessionVariables.BROWSER = "flameshot";
      }
      "environment.sessionVariables.BROWSER -> flameshot"
    ]
    [
      "raw store path of a GUI app that is not installed"
      { environment.etc."sway/config".text = "bindsym Mod4+v exec ${notInstalled}/bin/vlc"; }
      (
        { config, ... }:
        {
          environment.etc."sway/config".text =
            "bindsym Mod4+v exec ${config.security.flatnix.wrapPackage notInstalled}/bin/vlc";
        }
      )
      # vlc is installed nowhere: the not-installed warning
      ''environment.etc."sway/config" -> vlc''
    ]
    [
      "raw store path of a GUI app that is not installed, in ExecStart"
      { systemd.user.services.x.serviceConfig.ExecStart = "${notInstalled}/bin/vlc"; }
      # in ExecStart every reference counts; the wrapper is another package
      (
        { config, ... }:
        {
          systemd.user.services.x.serviceConfig.ExecStart =
            "${config.security.flatnix.wrapPackage notInstalled}/bin/vlc";
        }
      )
      "systemd.user.services.x.ExecStart -> vlc"
    ]
    [
      "raw store path of a GUI app installed unwrapped"
      { environment.etc."sway/config".text = "bindsym Mod4+v exec ${notInstalled}/bin/vlc"; }
      {
        environment.systemPackages = [ (notInstalled // { flatnixSkip = true; }) ];
        environment.etc."sway/config".text = "bindsym Mod4+v exec ${notInstalled}/bin/vlc";
      }
      ''environment.etc."sway/config" -> vlc''
    ]
    [
      "raw store path of an excluded GUI app"
      { environment.etc."sway/config".text = "bindsym Mod4+v exec ${notInstalled}/bin/vlc"; }
      {
        security.flatnix.exclude = [ "vlc" ];
        environment.etc."sway/config".text = "bindsym Mod4+v exec ${notInstalled}/bin/vlc";
      }
      ''environment.etc."sway/config" -> vlc''
    ]
    [
      "raw store path followed by a shell expansion"
      {
        environment.systemPackages = [ calc ];
        environment.etc."sway/config".text = "exec env PATH=${calc}/bin\${PATH} flameshot";
      }
      {
        environment.systemPackages = [ calc ];
        environment.etc."sway/config".text = "exec env PATH=${calc}/binaries\${PATH} flameshot";
      }
      ''environment.etc."sway/config" -> flameshot''
    ]
    [
      "raw store path in preStart"
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.preStart = "${calcExec} --version";
      }
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.preStart = "flameshot --version";
      }
      "systemd.user.services.calc.preStart -> flameshot"
    ]
    [
      "raw store path in postStart"
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.postStart = "${calcExec} --version";
      }
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.postStart = "flameshot --version";
      }
      "systemd.user.services.calc.postStart -> flameshot"
    ]
    [
      "raw store path in a unit's Environment"
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.serviceConfig.Environment = "BROWSER=${calcExec}";
      }
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.serviceConfig.Environment = "BROWSER=flameshot";
      }
      "systemd.user.services.calc.Environment -> flameshot"
    ]
    [
      "raw store path in a disabled user unit"
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc.serviceConfig.ExecStart = calcExec;
      }
      {
        environment.systemPackages = [ calc ];
        systemd.user.services.calc = {
          enable = false;
          serviceConfig.ExecStart = calcExec;
        };
      }
      "systemd.user.services.calc.ExecStart -> flameshot"
    ]
    [
      "raw store path in environment.variables"
      {
        environment.systemPackages = [ calc ];
        environment.variables.BROWSER = calcExec;
      }
      {
        environment.systemPackages = [ calc ];
        environment.variables.BROWSER = "flameshot";
      }
      "environment.variables.BROWSER -> flameshot"
    ]
    [
      "raw store path in an autostart entry by target"
      {
        environment.systemPackages = [ calc ];
        environment.etc.calc-autostart = {
          target = "xdg/autostart/calc.desktop";
          source = "${calc}/share/applications/org.flameshot.Flameshot.desktop";
        };
      }
      {
        environment.systemPackages = [ calc ];
        environment.etc.calc-autostart = {
          target = "calc.desktop";
          source = "${calc}/share/applications/org.flameshot.Flameshot.desktop";
        };
      }
      ''environment.etc."calc-autostart" -> flameshot''
    ]
    [
      "raw store path in the X session commands"
      {
        environment.systemPackages = [ calc ];
        services.xserver.displayManager.sessionCommands = "${calcExec} &";
      }
      {
        environment.systemPackages = [ calc ];
        services.xserver.displayManager.sessionCommands = "flameshot &";
      }
      "services.xserver.displayManager.sessionCommands -> flameshot"
    ]
    [
      "apps key with a typo"
      { security.flatnix.apps.gnome-calculatr.permissions = [ "--share=network" ]; }
      { security.flatnix.apps.gnome-calculator.permissions = [ "--share=network" ]; }
      ''apps."gnome-calculatr" (did you mean "gnome-calculator"?)''
    ]
    # An entry whose package is only wrapped through wrapPackage applies:
    # no warning where evaluation can see the wrapper; a script that starts
    # the plain package is no use of the entry
    [
      "apps key of a package wrapped inside a script"
      {
        environment.systemPackages = [ (deferred "${notInstalled}") ];
        security.flatnix.apps.vlc = entry;
      }
      (
        { config, ... }:
        {
          environment.systemPackages = [
            (deferred "${config.security.flatnix.wrapPackage notInstalled}")
          ];
          security.flatnix.apps.vlc = entry;
        }
      )
      ''apps."vlc"''
    ]
    [
      "apps key of a package wrapped inside a package that names it without context"
      {
        environment.systemPackages = [ (deferredPlain "${notInstalled}") ];
        security.flatnix.apps.vlc = entry;
      }
      (
        { config, ... }:
        {
          environment.systemPackages = [
            (deferredPlain "${config.security.flatnix.wrapPackage notInstalled}")
          ];
          security.flatnix.apps.vlc = entry;
        }
      )
      ''apps."vlc"''
    ]
    [
      "apps key of a package wrapped in a user unit"
      {
        systemd.user.services.x.serviceConfig.ExecStart = "${notInstalled}/bin/vlc";
        security.flatnix.apps.vlc = entry;
      }
      (
        { config, ... }:
        {
          systemd.user.services.x.serviceConfig.ExecStart =
            "${config.security.flatnix.wrapPackage notInstalled}/bin/vlc";
          security.flatnix.apps.vlc = entry;
        }
      )
      ''apps."vlc"''
    ]
    # the hooks wrap these lists with the same settings
    [
      "apps key of a D-Bus service package"
      { security.flatnix.apps.flatnix-eval-plain = entry; }
      {
        services.dbus.packages = [ plain ];
        security.flatnix.apps.flatnix-eval-plain = entry;
      }
      ''apps."flatnix-eval-plain"''
    ]
    [
      "exclude of a D-Bus service package"
      { security.flatnix.exclude = [ "flatnix-eval-optout" ]; }
      {
        services.dbus.packages = [ optOut ];
        security.flatnix.exclude = [ "flatnix-eval-optout" ];
      }
      "`exclude` entries match no"
    ]
    # `exclude` acknowledges a raw store path of an app that is not installed
    [
      "exclude of a program started by store path"
      { security.flatnix.exclude = [ "vlc" ]; }
      {
        security.flatnix.exclude = [ "vlc" ];
        environment.etc."sway/config".text = "bindsym Mod4+v exec ${notInstalled}/bin/vlc";
      }
      "`exclude` entries match no"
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
      "desktopComponents unsandboxed"
      { security.flatnix.desktopComponents = "unsandboxed"; }
      { }
      ''`desktopComponents = "unsandboxed"`''
    ]
    [
      "desktopComponents report-only (deprecated name)"
      { security.flatnix.desktopComponents = "report-only"; }
      { security.flatnix.desktopComponents = "sandboxed"; }
      ''`desktopComponents = "report-only"` is deprecated''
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
  ++ lib.optionals pkgs.stdenv.hostPlatform.isx86_64 [
    [
      "32-bit FHS without enable32Bit"
      {
        environment.systemPackages = [ fhs32 ];
        security.flatnix.apps.flatnix-eval-fhs32.spawn = "none";
      }
      {
        environment.systemPackages = [ fhs32 ];
        security.flatnix.apps.flatnix-eval-fhs32.spawn = "none";
        hardware.graphics = graphics32;
      }
      "flatnix-eval-fhs32"
    ]
    # docs/spawn.md 5.1: a multi-arch FHS environment whose Spawn access
    # is `none` only because nothing set another; an explicit
    # apps.<name>.spawn (any value) acknowledges it
    [
      "multi-arch FHS with Spawn access none by default"
      {
        environment.systemPackages = [ fhs32 ];
        hardware.graphics = graphics32;
      }
      {
        environment.systemPackages = [ fhs32 ];
        hardware.graphics = graphics32;
        security.flatnix.apps.flatnix-eval-fhs32.spawn = "none";
      }
      fhsSpawnInfix
    ]
    [
      "multi-arch FHS: spawn.defaultAccess other than none silences"
      {
        environment.systemPackages = [ fhs32 ];
        hardware.graphics = graphics32;
      }
      {
        environment.systemPackages = [ fhs32 ];
        hardware.graphics = graphics32;
        security.flatnix.spawn.defaultAccess = "sandbox";
      }
      fhsSpawnInfix
    ]
    # Spawn off: the Spawn-off warning covers it (docs/spawn.md 2.4)
    [
      "multi-arch FHS: Spawn off silences"
      {
        environment.systemPackages = [ fhs32 ];
        hardware.graphics = graphics32;
      }
      {
        environment.systemPackages = [ fhs32 ];
        hardware.graphics = graphics32;
        security.flatnix.spawn.enable = false;
      }
      fhsSpawnInfix
    ]
    # Steam (programs.steam), keyed by its Flathub app ID
    [
      "Steam with Spawn access none by default"
      steamModule
      {
        imports = [ steamModule ];
        security.flatnix.apps."com.valvesoftware.Steam".spawn = "all";
      }
      fhsSpawnInfix
    ]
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
  # /etc/set-environment and /etc/pam/environment hold the variables, which
  # are reported under their own names: one line each
  variableLines =
    let
      ws =
        (on {
          environment = {
            systemPackages = [ calc ];
            sessionVariables.BROWSER = calcExec;
            variables.EDITOR = calcExec;
          };
        }).config.warnings;
    in
    count "-> flameshot" ws == 1
    && count "environment.sessionVariables.BROWSER -> flameshot" ws == 1
    && count "environment.variables.EDITOR -> flameshot" ws == 1
    && count "set-environment" ws == 0
    && count "pam/environment" ws == 0;

  # The warnings about unmatched `apps` and `exclude` entries. An override
  # wrapped inside a script is a wrapper evaluation cannot tell from the
  # plain package: the warning may appear, but must hold for it (it names
  # wrapPackage and claims no missing effect) and not suggest the script.
  unmatchedWarnings = lib.filter (w: lib.hasInfix "entries match no" w);
  unmatchedOk =
    ws:
    let
      u = unmatchedWarnings ws;
      # as one line: the text is wrapped
      text = lib.replaceStrings [ "\n" ] [ " " ] (lib.concatStrings u);
    in
    builtins.length u == 2
    && lib.all (lib.hasInfix "security.flatnix.wrapPackage") u
    && builtins.match ".*no +effect.*" text == null
    && !(lib.hasInfix "deferred-vlc" text);
  overridden = notInstalled.overrideAttrs { flatnixEval = true; };
  unmatchedModule = script: wrapPackage: {
    security.flatnix = {
      apps.vlc = entry;
      exclude = [ "flatnix-eval-nowhere" ];
    };
    packages = [ (script "${wrapPackage overridden}") ];
  };
  unmatchedNixos =
    script:
    (on (
      { config, ... }:
      let
        m = unmatchedModule script config.security.flatnix.wrapPackage;
      in
      {
        inherit (m) security;
        environment.systemPackages = m.packages;
      }
    )).config.warnings;
  unmatchedHm =
    script:
    hm (
      { config, ... }:
      let
        m = unmatchedModule script config.security.flatnix.wrapPackage;
      in
      {
        inherit (m) security;
        home.packages = m.packages;
      }
    );
  # Home Manager: a wrapper inside a script or a configuration file
  hmWrapped = unmatchedWarnings (
    hm (
      { config, ... }:
      {
        home.packages = [ (deferred "${config.security.flatnix.wrapPackage notInstalled}") ];
        security.flatnix.apps.vlc = entry;
      }
    )
    ++ hm (
      { config, ... }:
      {
        home.file."sway-config" = {
          target = ".config/sway/config";
          text = "exec ${config.security.flatnix.wrapPackage notInstalled}/bin/vlc";
        };
        security.flatnix.apps.vlc = entry;
      }
    )
  );

  # useBuiltinExcludes = false also wraps the excluded app; the default
  # leaves it unwrapped
  boxesSys = extra: on ({ environment.systemPackages = [ pkgs.gnome-boxes ]; } // extra);
  boxes = extra: byName (boxesSys extra) "gnome-boxes";
  # the permissions manifest's installed list (flatnix-permissions-diff
  # --installed): an excluded package by name alone, a wrapper with its
  # outputs, so that a sandbox that disappears is a widening
  installedLines = sys: lib.splitString "\n" sys.config.system.build.flatnixPermissions.installed;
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
      "raw store path in ExecStartPre"
      {
        home.packages = [ calc ];
        systemd.user.services.calc.Service.ExecStartPre = "${calcExec} --version";
      }
      "systemd.user.services.calc.Service.ExecStartPre -> flameshot"
    ]
    [
      "raw store path in a unit's Environment"
      {
        home.packages = [ calc ];
        systemd.user.services.calc.Service.Environment = "BROWSER=${calcExec}";
      }
      "systemd.user.services.calc.Service.Environment -> flameshot"
    ]
    [
      "raw store path in a configuration file"
      {
        home.packages = [ calc ];
        home.file."sway-config" = {
          target = ".config/sway/config";
          text = "bindsym Mod4+p exec ${calcExec}";
        };
      }
      ''home.file."sway-config" -> flameshot''
    ]
    [
      "raw store path in a writeTextFile source"
      {
        home.packages = [ calc ];
        home.file."niri-config" = {
          target = ".config/niri/config.kdl";
          source = pkgs.writeText "niri-config" "binds { Mod+P { spawn \"${calcExec}\"; } }";
        };
      }
      ''home.file."niri-config" -> flameshot''
    ]
    [
      "raw store path in an autostart directory (xdg.autostart.entries)"
      {
        home.packages = [ calc ];
        # no `target`: Home Manager's default, the attribute name
        home.file.".config/autostart" = {
          source = pkgs.runCommandLocal "autostart" { } ''
            mkdir $out
            ln -s ${calc}/share/applications/org.flameshot.Flameshot.desktop $out/
          '';
        };
      }
      ''home.file.".config/autostart" -> flameshot''
    ]
    [
      "raw store path in a session variable"
      {
        home.packages = [ calc ];
        home.sessionVariables.BROWSER = calcExec;
      }
      "home.sessionVariables.BROWSER -> flameshot"
    ]
    [
      "raw store path of a GUI app that is not installed"
      {
        home.file."sway-config" = {
          target = ".config/sway/config";
          text = "bindsym Mod4+v exec ${notInstalled}/bin/vlc";
        };
      }
      ''home.file."sway-config" -> vlc''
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
      "desktopComponents unsandboxed"
      { security.flatnix.desktopComponents = "unsandboxed"; }
      ''`desktopComponents = "unsandboxed"`''
    ]
    [
      "desktopComponents report-only (deprecated name)"
      { security.flatnix.desktopComponents = "report-only"; }
      ''`desktopComponents = "report-only"` is deprecated''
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
  ]
  ++ lib.optional pkgs.stdenv.hostPlatform.isx86_64 [
    "multi-arch FHS with Spawn access none by default"
    { home.packages = [ fhs32 ]; }
    fhsSpawnInfix
  ];
  # an explicit apps.<name>.spawn acknowledges it in Home Manager too
  hmFhsSpawnAcked = count fhsSpawnInfix (hm {
    home.packages = [ fhs32 ];
    security.flatnix.apps.flatnix-eval-fhs32.spawn = "none";
  });
  hmResults = map (c: {
    name = builtins.head c;
    with' = count (builtins.elemAt c 2) (hm (builtins.elemAt c 1));
    without = count (builtins.elemAt c 2) hmStub.config.warnings;
  }) hmCases;
  hmWrong = lib.filter (r: r.with' != 1 || r.without != 0) hmResults;
  # a data file of the app and the wrapper of a package that is not
  # installed are not raw launches
  hmQuiet = lib.filter (lib.hasInfix "started by store path") (
    hm (
      { config, ... }:
      {
        home.packages = [ calc ];
        home.file."sway-config" = {
          target = ".config/sway/config";
          text = ''
            output * bg ${calc}/share/icons/hicolor/scalable/apps/flameshot.svg fill
            bindsym Mod4+v exec ${config.security.flatnix.wrapPackage notInstalled}/bin/vlc
          '';
        };
      }
    )
  );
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
    assert lib.assertMsg variableLines
      "eval-warnings: NixOS: a variable reported under the files made from it";
    assert lib.assertMsg (hmWrong == [ ]) "eval-warnings: Home Manager stub: ${json hmWrong}";
    assert lib.assertMsg (
      hmWrapped == [ ]
    ) "eval-warnings: Home Manager stub: an apps entry used through wrapPackage: ${toString hmWrapped}";
    assert lib.assertMsg
      (lib.all unmatchedOk [
        (unmatchedNixos deferred)
        (unmatchedNixos deferredBuilt)
        (unmatchedNixos deferredPlain)
        (unmatchedHm deferred)
        (unmatchedHm deferredBuilt)
      ])
      "eval-warnings: unmatched entries: ${
        toString (unmatchedWarnings (unmatchedNixos deferred ++ unmatchedHm deferred))
      }";
    assert lib.assertMsg (hmQuiet == [ ]) "eval-warnings: Home Manager stub: ${toString hmQuiet}";
    assert lib.assertMsg (!pkgs.stdenv.hostPlatform.isx86_64 || hmFhsSpawnAcked == 0)
      "eval-warnings: Home Manager stub: apps.<name>.spawn does not silence the multi-arch FHS Spawn warning";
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
      lib.elem "gnome-boxes" (installedLines (boxesSys { }))
      && lib.any (lib.hasPrefix "gnome-boxes\t/nix/store/") (
        installedLines (boxesSys {
          security.flatnix.useBuiltinExcludes = false;
        })
      )
    ) "eval-warnings: the permissions manifest does not list an excluded app as installed unsandboxed";
    assert lib.assertMsg (
      (byName unsandboxed "swayimg").flatnixSpec.policy == "unsandboxed"
    ) "eval-warnings: defaultPolicy does not reach the wrapper spec";
    evalCheck "eval-warnings" (json (results ++ hmResults));

  eval-fhs-disabled =
    assert lib.assertMsg (fhsWrong == { }) "eval-fhs-disabled: ${json fhsWrong}";
    evalCheck "eval-fhs-disabled" (json fhsCases);
}
