# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-only-listed: `security.flatnix.onlyListedApps` (docs/configuration.md,
# "Sandbox only some apps"), in NixOS and in Home Manager inside NixOS
# (imported by tests/home-manager.nix).
#
#   untouched  every package list holds the derivations of the same system
#              without flatnix, but for the listed app and flatnix' own tools
#              (standalone Home Manager too)
#   quiet      packages that nobody listed and wrappers made with
#              `wrapPackage` cause no warning
#   loud       an app that the user listed or wrapped by hand and that would
#              run without a sandbox is named
{
  pkgs,
  self,
  nixpkgs,
  home-manager,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  app = pkgs.flameshot;
  appExec = "${app}/bin/flameshot";
  # an app by the curated data, listed only where a case says so
  other = pkgs.vlc;
  optOut = pkgs.runCommand "flatnix-eval-optout-1.0" { passthru.flatnixSkip = true; } "mkdir $out";
  # made with the library, not with this configuration's wrapPackage
  libWrapper = self.lib.wrapPackage {
    inherit pkgs;
    package = pkgs.swayimg;
  };
  launcher =
    name: exec:
    pkgs.makeDesktopItem {
      inherit name exec;
      desktopName = name;
    };

  autostart =
    package:
    pkgs.makeAutostartItem {
      name = "org.flameshot.Flameshot";
      inherit package;
    };
  # the directories of a package whose files start its programs
  startDirs = [
    "share/applications"
    "etc/xdg/autostart"
    "share/dbus-1/services"
    "share/systemd/user"
    "lib/systemd/user"
  ];

  system =
    modules:
    nixpkgs.lib.nixosSystem {
      modules = [
        (import ../shared-pkgs.nix pkgs)
        home-manager.nixosModules.home-manager
        {
          boot.isContainer = true;
          networking.hostName = "flatnix-only-listed";
          system.stateVersion = "26.05";
          xdg.portal = {
            enable = true;
            extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
            config.common.default = "gtk";
          };
          # apps that flatnix would sandbox, leave out with a warning
          # (built-in exclude, opt-out) or name (raw store path)
          environment.systemPackages = [
            app
            pkgs.gnome-calculator
            pkgs.gnome-boxes
            pkgs.htop
            optOut
            libWrapper
            (launcher "other" "${other}/bin/vlc")
          ];
          services.dbus.packages = [
            app
            pkgs.gnome-calculator
          ];
          systemd.packages = [
            app
            pkgs.gnome-calculator
          ];
          systemd.user.services.other.serviceConfig.ExecStart = "${other}/bin/vlc";
          users.users.alice = {
            isNormalUser = true;
            packages = [
              app
              pkgs.loupe
            ];
          };
          home-manager = {
            useGlobalPkgs = true;
            users.alice = {
              home = {
                stateVersion = "26.05";
                enableNixpkgsReleaseCheck = false;
                packages = [
                  app
                  pkgs.gnome-calculator
                  pkgs.gnome-boxes
                  optOut
                ];
              };
              systemd.user.services.other.Service.ExecStart = "${other}/bin/vlc";
            };
          };
        }
      ]
      ++ modules;
    };
  plain = system [ ];
  off = system [ self.nixosModules.default ];
  listed = off.extendModules {
    modules = [
      {
        security.flatnix = {
          enable = true;
          onlyListedApps = true;
          apps.flameshot.enable = true;
        };
      }
    ];
  };
  with' = sys: module: sys.extendModules { modules = [ module ]; };
  alice = sys: sys.config.home-manager.users.alice;

  drv = p: builtins.unsafeDiscardStringContext p.drvPath;
  lists = sys: {
    system = sys.config.environment.systemPackages;
    user = sys.config.users.users.alice.packages;
    home = (alice sys).home.packages;
    # `system-path` is the list above
    dbus = lib.filter (p: p.name != "system-path") sys.config.services.dbus.packages;
    systemd = sys.config.systemd.packages;
  };
  # the names of the packages of `a` that `b` does not have, by derivation
  minus = a: b: lib.unique (map lib.getName (lib.filter (p: !(lib.elem (drv p) (map drv b))) a));
  change = before: after: {
    gone = minus before after;
    new = lib.sort lib.lessThan (minus after before);
  };
  changes = sys: lib.mapAttrs (n: ps: change ps (lists sys).${n}) (lists plain);
  onlyApp = {
    gone = [ "flameshot" ];
    new = [ "flameshot" ];
  };
  # and what flatnix installs itself
  appAndTools = {
    gone = [ "flameshot" ];
    new = [
      "flameshot"
      "flatnix-command"
      "flatnix-flatpak-shim"
      "flatnix-migrate"
      "flatnix-permissions-diff"
    ];
  };

  byName = list: n: lib.findFirst (p: lib.getName p == n) null list;
  isWrapped = p: p != null && (p.flatnixWrapped or false);
  allWrapped =
    sys: n:
    lib.all (list: isWrapped (byName list n)) [
      (lists sys).system
      (lists sys).home
      (lists sys).dbus
      (lists sys).systemd
    ];

  # standalone Home Manager
  home =
    modules:
    (home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      modules = [
        {
          home = {
            username = "alice";
            homeDirectory = "/home/alice";
            stateVersion = "26.05";
            enableNixpkgsReleaseCheck = false;
            packages = [
              app
              pkgs.gnome-calculator
              pkgs.gnome-boxes
              optOut
            ];
          };
        }
      ]
      ++ modules;
    }).config;
  homeWith =
    modules:
    home (
      [
        self.homeManagerModules.default
        {
          security.flatnix = {
            enable = true;
            onlyListedApps = true;
            apps.flameshot.enable = true;
          };
        }
      ]
      ++ modules
    );
  homeListed = homeWith [ ];

  homeChanges = change (home [ ]).home.packages homeListed.home.packages;

  # correct configurations: wrappers that the user makes, settings under app
  # IDs that belong to a listed or wrapped app, entries that switch off and a
  # launcher that starts the wrapper
  quiet = with' listed (
    { config, ... }:
    let
      wrapped = config.security.flatnix.wrapPackage app;
    in
    {
      environment.systemPackages = [
        (config.security.flatnix.wrapPackage pkgs.evince)
        pkgs.gnome-text-editor
        (launcher "app-gui" "${wrapped}/bin/flameshot gui")
        (pkgs.writeShellApplication {
          name = "app-full";
          text = "exec ${wrapped}/bin/flameshot full";
        })
        # as in nixpkgs: which program it starts is up to its maintainer
        (pkgs.stdenvNoCC.mkDerivation {
          pname = "app-tool";
          version = "1.0";
          buildCommand = "ln -s ${appExec} $out";
        })
        (autostart wrapped)
        # an icon starts nothing
        (pkgs.makeDesktopItem {
          name = "app-icon";
          desktopName = "app-icon";
          exec = "flameshot gui";
          icon = "${app}/share/icons/hicolor/scalable/apps/org.flameshot.Flameshot.svg";
        })
      ];
      security.flatnix.apps = {
        gnome-text-editor.enable = true;
        gnome-boxes.enable = false;
        "org.gnome.TextEditor".permissions = [ "--share=network" ];
        "org.gnome.Evince".permissions = [ "--share=network" ];
        "org.gnome.FileRoller".permissions = [ "--share=network" ];
        "org.flameshot.Flameshot".permissions = [ "--share=network" ];
        "org.gnome.Loupe".enable = false;
      };
      home-manager.users.alice =
        { config, ... }:
        {
          home.packages = [ (config.security.flatnix.wrapPackage pkgs.file-roller) ];
        };
    }
  );
  # a user who switches flatnix off for the own packages (useUserPackages:
  # they are in the user's NixOS list too)
  userOff = with' listed {
    home-manager.useUserPackages = true;
    home-manager.users.alice.security.flatnix.enable = false;
  };

  # wrappers made by hand next to plain copies of the same app
  copies = with' listed (
    { config, ... }:
    {
      environment.systemPackages = map config.security.flatnix.wrapPackage [
        pkgs.evince
        pkgs.file-roller
      ];
      users.users.alice.packages = [ pkgs.evince ];
      services.dbus.packages = [ pkgs.file-roller ];
      home-manager.users.alice =
        { config, ... }:
        {
          home.packages = [
            (config.security.flatnix.wrapPackage pkgs.loupe)
            pkgs.file-roller
          ];
        };
    }
  );
  # what NixOS starts plain: listed apps and wrappers made by hand while the
  # hooks for services are off (not the excluded one), and apps that only
  # alice lists
  services = with' listed (
    { config, ... }:
    {
      security.flatnix = {
        wrapServicePackages = false;
        wrapSystemdPackages = false;
        apps = {
          gnome-text-editor = { };
          gnome-calculator = { };
        };
        exclude = [ "gnome-calculator" ];
      };
      environment.systemPackages = [
        (config.security.flatnix.wrapPackage pkgs.evince)
        (config.security.flatnix.wrapPackage pkgs.file-roller)
        pkgs.gnome-text-editor
        (launcher "clocks" "${pkgs.gnome-clocks}/bin/gnome-clocks")
      ];
      services.dbus.packages = [
        pkgs.evince
        pkgs.gnome-clocks
        pkgs.gnome-text-editor
      ];
      systemd.packages = [
        pkgs.file-roller
        pkgs.simple-scan
      ];
      systemd.user.services.scan.serviceConfig.ExecStart = "${pkgs.simple-scan}/bin/simple-scan";
      home-manager.users.alice = {
        home.packages = [
          pkgs.gnome-clocks
          pkgs.simple-scan
        ];
        security.flatnix.apps = {
          gnome-clocks = { };
          simple-scan = { };
        };
      };
    }
  );
  # the default mode in one of the modules wraps every package, also those
  # that no user thinks of. The other one starts such a package
  man = launcher "man" "${pkgs.man-db}/bin/man";
  osDefault = with' off {
    security.flatnix.enable = true;
    services.dbus.packages = [ pkgs.dconf ];
    systemd.packages = [ pkgs.syncthing ];
    environment.systemPackages = [ pkgs.baobab ];
    home-manager.users.alice = {
      home.packages = [
        man
        pkgs.dconf
        pkgs.syncthing
        pkgs.baobab
      ];
      security.flatnix = {
        onlyListedApps = true;
        apps.flameshot.enable = true;
      };
    };
  };
  homeDefault = with' listed {
    environment.systemPackages = [ man ];
    home-manager.users.alice.security.flatnix.onlyListedApps = false;
  };
  # flatnix in Home Manager alone: NixOS installs the plain app
  homeOnly = with' off {
    home-manager.users.alice.security.flatnix = {
      enable = true;
      onlyListedApps = true;
      apps.flameshot.enable = true;
    };
  };

  # the warnings of `sys` itself (NixOS repeats those of its Home Manager
  # users) and of alice
  own = sys: lib.filter (w: !(lib.hasPrefix "alice profile: " w)) sys.config.warnings;
  allWarnings = sys: sys.config.warnings ++ (alice sys).warnings;
  count = infix: ws: builtins.length (lib.filter (lib.hasInfix infix) ws);
  # the texts that not exactly one of `ws` has
  missing = ws: lib.filter (infix: count infix ws != 1);

  loud = with' listed {
    environment.systemPackages = [
      pkgs.foot
      pkgs.gnome-text-editor
      # every way to start the plain app from a package of the configuration
      (launcher "app-gui" "${appExec} gui")
      (pkgs.writeShellScriptBin "app-script" "exec ${appExec} gui")
      (pkgs.writeShellApplication {
        name = "app-shell";
        text = "exec ${appExec} gui";
      })
      (pkgs.runCommand "app-run" { nativeBuildInputs = [ pkgs.makeWrapper ]; } ''
        makeWrapper ${appExec} $out/bin/app-run --set A b
      '')
      (pkgs.symlinkJoin {
        name = "app-join";
        paths = [ app ];
      })
      (pkgs.buildEnv {
        name = "app-env";
        paths = [ app ];
      })
      (pkgs.symlinkJoin {
        pname = "app-version";
        version = "1.0";
        paths = [ app ];
      })
      (autostart app)
      # its attribute in nixpkgs has another name
      pkgs.transmission_4-gtk
      # two launchers with one name: the second one starts the plain app
      (launcher "app-two" "flameshot gui")
      # its name is no app ID, though it has a dot
      (launcher "app-quiet" "flameshot gui")
    ]
    ++ map (
      dir: pkgs.runCommand "app-${lib.replaceStrings [ "/" ] [ "-" ] dir}" { } "cp -r ${app}/${dir} $out"
    ) startDirs;
    users.users.alice.packages = [ (launcher "app-two" "${appExec} full") ];
    services.dbus.packages = [
      (pkgs.writeTextDir "share/dbus-1/services/app-bus.service" "Exec=${appExec}")
    ];
    systemd.packages = [
      (pkgs.writeTextDir "share/systemd/user/app-unit.service" "ExecStart=${appExec}")
    ];
    systemd.user.services.app.serviceConfig.ExecStart = appExec;
    security.flatnix.exclude = [
      "gnome-text-editor"
      "loupe"
    ];
    security.flatnix.apps = {
      # not installed, but started by a unit
      vlc = { };
      gnome-calculatr = { };
      transmission_4-gtk = { };
      # an attribute that is no package
      kdePackages = { };
      "org.gnome.Loupe" = { };
      "org.example.Nothing" = { };
      "app-quiet.desktop" = { };
      # a terminal: the default mode says nothing about its category
      foot = { };
      "org.codeberg.dnkl.foot" = { };
      flatnix-eval-optout = { };
      gnome-text-editor = { };
    };
    home-manager.users.alice = {
      home.packages = [
        pkgs.loupe
        (launcher "app-home" "${appExec} full")
      ];
      # only alice lists these. NixOS installs the first one too and excludes
      # the second one
      security.flatnix.apps = {
        gnome-calculator = { };
        loupe = { };
        "org.gnome.Boxes" = { };
      };
    };
  };
  loudMissing =
    missing (own loud) [
      "systemd.user.services.app.ExecStart -> flameshot"
      "package app-gui.desktop -> flameshot"
      "package app-script -> flameshot"
      "package app-shell -> flameshot"
      "package app-run -> flameshot"
      "package app-join -> flameshot"
      "package app-env -> flameshot"
      "package app-version-1.0 -> flameshot"
      "package autostart-org.flameshot.Flameshot -> flameshot"
      "They can run UNSANDBOXED. Point"
      "`makeAutostartItem { package = ...; }`"
      "package app-share-applications -> flameshot"
      "package app-etc-xdg-autostart -> flameshot"
      "package app-share-dbus-1-services -> flameshot"
      "package app-share-systemd-user -> flameshot"
      "package app-lib-systemd-user -> flameshot"
      "package app-two.desktop -> flameshot"
      "package app-bus.service -> flameshot"
      "package app-unit.service -> flameshot"
      "systemd.user.services.other.ExecStart -> vlc"
      ''apps."gnome-calculatr" (did you mean "gnome-calculator"?)''
      ''apps."transmission_4-gtk" (did you mean "transmission"?)''
      ''apps."kdePackages"''
      ''apps."org.gnome.Loupe" (add apps.loupe.enable = true)''
      ''apps."org.example.Nothing"''
      # the way out for an app whose ID is not like its name
      "move the\nsettings to an entry with its package name"
      "  foot (builtin-exclude)\n"
      "  flatnix-eval-optout (flatnixSkip)\n"
      "  gnome-text-editor (excluded)\n"
    ]
    ++ missing (alice loud).warnings [
      ''apps."org.gnome.Boxes" (add apps.gnome-boxes.enable = true)''
      "package app-home.desktop -> flameshot"
      "  loupe (excluded)\n"
      "too, which can run UNSANDBOXED:\n  gnome-calculator\n"
    ];
  # none of the warnings above names what the user did not list
  loudNoise = lib.filter (
    w:
    lib.any (n: lib.hasInfix n w) [
      "app-quiet.desktop"
      "org.codeberg.dnkl.foot"
      "htop"
      "swayimg"
    ]
  ) (allWarnings loud);

  # `extraPackagesToWrap` lists a package too, also one that no data knows
  tool = pkgs.runCommand "flatnix-eval-tool-1.0" { } "mkdir $out";
  forced = with' off {
    systemd.user.services.tool.serviceConfig.ExecStart = "${tool}/bin/tool";
    security.flatnix = {
      enable = true;
      onlyListedApps = true;
      extraPackagesToWrap = [
        pkgs.gnome-boxes
        tool
      ];
    };
  };

  # who had this before `onlyListedApps` (the closest thing to it)
  unsandboxed.security.flatnix.defaultPolicy = "unsandboxed";
  policies = map (p: p.flatnixSpec.policy) [
    (byName (lists (with' listed unsandboxed)).system "flameshot")
    (byName (lists (with' listed unsandboxed)).home "flameshot")
    (byName (homeWith [ unsandboxed ]).home.packages "flameshot")
  ];

  # a user without the Home Manager module: worth a word only for a listed app
  unhooked =
    app:
    count "do not load the flatnix Home Manager"
      (with' off {
        security.flatnix = {
          enable = true;
          onlyListedApps = true;
          homeManager.enable = false;
          apps.${app} = { };
        };
      }).config.warnings;

  # another version keeps the name and is listed, a variant with another
  # name is not and gets a hint
  version = app.overrideAttrs {
    version = "0";
    __intentionallyOverridingVersion = true;
  };
  variant = app.overrideAttrs { pname = "flameshot-nightly"; };
  variants =
    package:
    with' listed {
      environment.systemPackages = lib.mkForce [ package ];
      users.users.alice.packages = lib.mkForce [ ];
      home-manager.users.alice.home.packages = lib.mkForce [ ];
      services.dbus.packages = lib.mkForce [ ];
      systemd.packages = lib.mkForce [ ];
    };

  report = sys: sys.config.system.build.flatnixReport.flatnix;
  rows = sys: lib.sort lib.lessThan (map (e: e.pname) (report sys).report);
  leftAlone = sys: (report sys).onlyListedApps.leftAlone;
  json = builtins.toJSON;

  # name -> { ok; seen: what to print if not; }
  is = seen: wanted: {
    ok = seen == wanted;
    inherit seen;
  };
  cases = {
    "enable = false changes no package list" = is (
      lib.mapAttrs (_: map drv) (lists off) == lib.mapAttrs (_: map drv) (lists plain)
    ) true;
    "only the listed app changes" = is (changes listed) {
      system = appAndTools;
      user = onlyApp;
      home = onlyApp;
      dbus = {
        gone = [ "flameshot" ];
        # flatnix' portal for flatnix apps
        new = [
          "flameshot"
          "org.freedesktop.portal.Flatpak.service"
        ];
      };
      systemd = onlyApp;
    };
    "only the listed app changes (standalone Home Manager)" = is homeChanges appAndTools;
    "the listed app is wrapped in every list" = is (
      allWrapped listed "flameshot" && isWrapped (byName homeListed.home.packages "flameshot")
    ) true;
    "the hook and wrapPackage make one wrapper" = is (drv (byName (lists listed).system "flameshot")) (
      drv (listed.config.security.flatnix.wrapPackage app)
    );
    "a listed app that Flathub does not have is sandboxed with any defaultPolicy" = is policies [
      "strict"
      "strict"
      "strict"
    ];
    "no warning about a defaultPolicy that has no effect" = is (
      allWarnings (with' listed unsandboxed) ++ (homeWith [ unsandboxed ]).warnings
    ) [ ];
    "extraPackagesToWrap lists a package" =
      is (isWrapped (byName (lists forced).system "gnome-boxes")) true;
    "another version of the listed app is wrapped" =
      is (isWrapped (byName (lists (variants version)).system "flameshot")) true;
    "wrappers made with wrapPackage stay" =
      is
        [
          (isWrapped (byName (lists quiet).system "evince"))
          (isWrapped (byName (lists quiet).home "file-roller"))
        ]
        [ true true ];

    # the module's defaults and one listed app: no warning at all
    "no warning for one listed app" = is (allWarnings listed) [ ];
    "no warning for one listed app (standalone Home Manager)" = is homeListed.warnings [ ];
    "no warning for a correct configuration" = is (allWarnings quiet) [ ];
    "no warning for a user who switches flatnix off" = is (allWarnings userOff) [ ];

    "every plain start is named once" = {
      ok = loudMissing == [ ];
      seen = {
        inherit loudMissing;
        warnings = own loud ++ (alice loud).warnings;
      };
    };
    "nothing else is named" = is loudNoise [ ];
    "a forced package that a unit starts plain" =
      is (count "systemd.user.services.tool.ExecStart -> flatnix-eval-tool" (own forced)) 1;
    "a plain copy next to a wrapper" = {
      ok =
        builtins.length (own copies) == 1
        && missing (own copies) [ "UNSANDBOXED:\n  evince\n  file-roller\n" ] == [ ]
        && builtins.length (alice copies).warnings == 1
        && missing (alice copies).warnings [ "UNSANDBOXED:\n  loupe\n  file-roller\n" ] == [ ];
      seen = allWarnings copies;
    };
    "a plain service of NixOS" = {
      ok =
        missing (own services) [
          "UNSANDBOXED:\n  gnome-calculator (excluded)\nThe"
          "`services.dbus.packages` has a plain copy of these listed\napps:\n  flameshot\n  gnome-text-editor\nIf"
          "run UNSANDBOXED:\n  flameshot\nSet"
          "UNSANDBOXED:\n  evince\n  file-roller\n"
          "package clocks.desktop -> gnome-clocks"
          "systemd.user.services.scan.ExecStart -> simple-scan"
        ] == [ ]
        && builtins.length (own services) == 5;
      seen = own services;
    };
    "a plain service of NixOS for an app that only a user lists" = {
      ok = missing (alice services).warnings [ "  gnome-clocks\n  simple-scan\n" ] == [ ];
      seen = (alice services).warnings;
    };
    # only an app is named that is sandboxed in NixOS and plain here
    "the default mode in NixOS causes no noise" = {
      ok =
        builtins.length (alice osDefault).warnings == 1
        && missing (alice osDefault).warnings [ "UNSANDBOXED:\n  baobab\nList" ] == [ ];
      seen = (alice osDefault).warnings;
    };
    "the default mode in Home Manager causes no noise" = is (own homeDefault) [ ];
    "a plain copy in NixOS without flatnix" = {
      ok = missing (alice homeOnly).warnings [ "UNSANDBOXED:\n  flameshot\n" ] == [ ];
      seen = (alice homeOnly).warnings;
    };
    "a user without the Home Manager module" =
      is
        [ (unhooked "gnome-boxes") (unhooked "loupe") ]
        [
          1
          0
        ];
    "a variant with another name gets a hint" =
      is (count ''apps."flameshot" (did you mean "flameshot-nightly"?)'' (variants variant).config.warnings) 1;

    # the report: the listed apps and the wrappers, and how many are left
    "the report's rows" =
      is
        [ (rows listed) (rows quiet) ]
        [
          [ "flameshot" ]
          [
            "evince"
            "flameshot"
            "gnome-text-editor"
          ]
        ];
    # five launchers more, and the plain copy of evince
    "the report's number" =
      is
        [
          (leftAlone quiet - leftAlone listed)
          (leftAlone copies - leftAlone listed)
        ]
        [ 5 1 ];
    "no number in the default mode" = is ((report off).onlyListedApps or null) null;
  };
  wrong = lib.filterAttrs (_: c: !(builtins.tryEval c.ok).value) cases;
in
{
  eval-only-listed =
    assert lib.assertMsg (wrong == { }) "eval-only-listed: ${json (lib.mapAttrs (_: c: c.seen) wrong)}";
    evalCheck "eval-only-listed" (json (changes listed));
}
