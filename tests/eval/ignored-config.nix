# SPDX-License-Identifier: GPL-3.0-or-later
#
# Checks with the real Home Manager (imported by tests/home-manager.nix):
#
#   eval-ignored-config     configuration written for a sandboxed app where it
#                           does not read it (docs/security-tradeoffs.md 4.20):
#                           Home Manager's xdg.configFile and programs.mpv into
#                           ~/.config/mpv, programs.firefox into Firefox's
#                           persistent ~/.mozilla, NixOS's
#                           programs.chromium.extraOpts into /etc/chromium are
#                           named with the app and the file, each once (one
#                           app listed twice), without placeholders (`.keep`)
#                           and native-messaging host manifests; a read-only grant
#                           of the file itself (xdg-config/<path>, an
#                           extraBinds source) silences it, a grant of the
#                           directory does not; a command-line tool's
#                           configuration, an unsandboxed app's and
#                           warnIgnoredConfig = false give no warning.
#   eval-home-manager-shadowed-apps
#                           inside NixOS, a Home Manager `apps.<key>` entry that
#                           replaces a NixOS entry with settings it does not
#                           repeat (docs/security-tradeoffs.md 4.21) is named
#                           with the key and each lost setting; repeating them,
#                           setting a scalar explicitly, or a key NixOS does
#                           not have gives no warning.
{
  pkgs,
  self,
  nixpkgs,
  home-manager,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  hmWith =
    extra:
    (home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      modules = [
        self.homeManagerModules.default
        {
          home = {
            username = "alice";
            homeDirectory = "/home/alice";
            stateVersion = "26.05";
            enableNixpkgsReleaseCheck = false;
          };
          security.flatnix.enable = true;
        }
        extra
      ];
    }).config;
  nixosWith =
    extra:
    (nixpkgs.lib.nixosSystem {
      modules = [
        (import ../shared-pkgs.nix pkgs)
        self.nixosModules.default
        home-manager.nixosModules.home-manager
        {
          boot.isContainer = true;
          networking.hostName = "flatnix-ignored-config";
          system.stateVersion = "26.05";
          xdg.portal = {
            enable = true;
            extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
            config.common.default = "gtk";
          };
          users.users.alice.isNormalUser = true;
          security.flatnix.enable = true;
          home-manager = {
            useUserPackages = true;
            useGlobalPkgs = true;
            users.alice.home = {
              stateVersion = "26.05";
              enableNixpkgsReleaseCheck = false;
            };
          };
        }
        extra
      ];
    }).config;

  ignoredOf = c: lib.filter (lib.hasInfix "most likely do not read them") c.warnings;
  # the one warning, or "" without one
  ignored =
    c:
    let
      w = ignoredOf c;
    in
    assert lib.assertMsg (builtins.length w <= 1) "more than one ignored-config warning: ${toString w}";
    if w == [ ] then "" else builtins.head w;
  has = infix: c: lib.hasInfix infix (ignored c);
  none = c: ignored c == "";

  mpvConf = {
    home.packages = [ pkgs.mpv ];
    xdg.configFile."mpv/mpv.conf".text = "volume=50\n";
  };
  mpvHm = hmWith mpvConf;
  mpvProgram = hmWith {
    programs.mpv = {
      enable = true;
      config.volume = 50;
    };
  };
  mpvFileGrant = hmWith {
    imports = [ mpvConf ];
    security.flatnix.apps.mpv-with-scripts.permissions = [ "--filesystem=xdg-config/mpv/mpv.conf:ro" ];
  };
  mpvDirGrant = hmWith {
    imports = [ mpvConf ];
    security.flatnix.apps.mpv-with-scripts.permissions = [ "--filesystem=xdg-config/mpv:ro" ];
  };
  mpvUnsandboxed = hmWith {
    imports = [ mpvConf ];
    security.flatnix.apps.mpv-with-scripts.enable = false;
  };
  mpvQuiet = hmWith {
    imports = [ mpvConf ];
    security.flatnix.warnIgnoredConfig = false;
  };
  # a launcher that fetches mpv when it starts (tests/eval/warnings.nix), in
  # the wrapper of these settings or without flatnix. The `apps` entry makes
  # the launcher's own name look graphical.
  mpvLauncher =
    inWrapper:
    hmWith (
      { config, ... }:
      {
        xdg = { inherit (mpvConf.xdg) configFile; };
        home.packages = [
          (pkgs.runCommand "deferred-mpv" {
            meta.mainProgram = "mpv";
            passthru = {
              deferred = {
                name = "mpv-with-scripts";
                package = pkgs.mpv;
              };
            }
            // lib.optionalAttrs inWrapper {
              deferredFlatnixRecipe = pkgs.writeText "deferred-recipe" (
                builtins.toJSON { wrapper = (config.security.flatnix.wrapPackage pkgs.mpv).drvAttrs; }
              );
            };
          } "mkdir $out")
        ];
        security.flatnix.exclude = lib.optional inWrapper "deferred-mpv";
        security.flatnix.apps.deferred-mpv.permissions = [ "--share=network" ];
      }
    );
  cliTool = hmWith {
    home.packages = [ pkgs.ripgrep ];
    xdg.configFile."ripgrep/config".text = "--smart-case\n";
  };
  firefoxHm = hmWith {
    programs.firefox = {
      enable = true;
      profiles.default.settings."flatnix.eval.marker" = true;
    };
  };

  chromiumPolicy = {
    environment.systemPackages = [ pkgs.chromium ];
    programs.chromium = {
      enable = true;
      extraOpts.BrowserSignin = 0;
    };
  };
  chromiumNixos = nixosWith chromiumPolicy;
  # a native-messaging host manifest, as GNOME's and Plasma's browser
  # integration write one: not a setting, and a grant would not help
  chromiumNative = nixosWith {
    imports = [ chromiumPolicy ];
    environment.etc."chromium/native-messaging-hosts/org.example.connector.json".text = "{}";
  };
  # Flathub's --persist=.pki is a directory of the home. NixOS' /etc/pki has
  # the certificates of the system.
  bravePlain = nixosWith { environment.systemPackages = [ pkgs.brave ]; };
  # one app listed twice (by programs.thunderbird and in the list): its
  # file once
  thunderbirdTwice = nixosWith {
    programs.thunderbird = {
      enable = true;
      policies.DisableTelemetry = true;
    };
    environment.systemPackages = [ pkgs.thunderbird ];
  };
  count = infix: c: builtins.length (lib.splitString infix (ignored c)) - 1;
  chromiumBound = nixosWith {
    imports = [ chromiumPolicy ];
    security.flatnix.apps.chromium.extraBinds = [
      {
        src = "/etc/chromium";
        mode = "ro";
      }
    ];
  };

  # ------------------------------------------------------------- shadowing
  shadowWarning = "replace the NixOS entry\nof the same key as a whole";
  calculatorEntry = {
    appId = "org.gnome.Calculator";
    permissions = [ "--nofilesystem=home" ];
    environment.GTK_THEME = "Adwaita";
  };
  shadowedOf = shadowedWith calculatorEntry;
  shadowedWith =
    nixosEntry: hmApps:
    lib.filter (lib.hasInfix shadowWarning)
      (nixosWith {
        security.flatnix.apps.gnome-calculator = nixosEntry;
        home-manager.users.alice = {
          home.packages = [ pkgs.gnome-calculator ];
          security.flatnix.apps = hmApps;
        };
      }).home-manager.users.alice.warnings;
  shadowed = hmApps: lib.concatStrings (shadowedOf hmApps);
  addsBind = shadowed {
    gnome-calculator.extraBinds = [
      {
        src = "/run/media";
        mode = "ro";
        optional = true;
      }
    ];
  };
  # the cases of an entry wrapped in mkIf, mkMerge or mkForce that fail,
  # with their warnings
  wrappedEntryFailures =
    let
      bind = {
        extraBinds = [ ];
      };
      lost =
        hmEntry: shadowedWith (calculatorEntry // { network = "no-lan"; }) { gnome-calculator = hmEntry; };
      # the warning's line for the key (its header names `network = "no-lan"`
      # as an example)
      reports =
        w: f:
        lib.any (l: lib.hasInfix ''apps."gnome-calculator": '' l && lib.hasInfix f l) (
          lib.concatMap (lib.splitString "\n") w
        );
      both =
        w:
        builtins.length w == 1
        && reports w ''network = "no-lan"''
        && reports w ''appId = "org.gnome.Calculator"''
        && reports w ''permissions "--nofilesystem=home"'';
      # set inside the wrapper: not lost
      setInside = w: !(reports w "network =") && !(reports w "appId") && reports w "--nofilesystem=home";
      cases = {
        mkIf = both (lost (lib.mkIf true bind));
        mkForce = both (lost (lib.mkForce bind));
        mkMerge = both (lost (lib.mkMerge [ (lib.mkIf true bind) ]));
        "a false mkIf field" = both (lost (bind // { network = lib.mkIf false "no-loopback"; }));
        "set inside mkMerge" = setInside (
          lost (
            lib.mkMerge [
              (lib.mkIf true { network = "no-loopback"; })
              { appId = lib.mkForce "org.gnome.Calculator2"; }
            ]
          )
        );
      };
    in
    map (n: "${n} (mkIf warning: ${toString (lost (lib.mkIf true bind))})") (
      lib.attrNames (lib.filterAttrs (_: ok: !ok) cases)
    );
in
{
  eval-ignored-config =
    assert lib.assertMsg (
      has "mpv-with-scripts: ~/.config/mpv/mpv.conf" mpvHm
      && has ''apps.mpv-with-scripts.permissions = [ "--filesystem=xdg-config/mpv/mpv.conf:ro" ];'' mpvHm
    ) "eval-ignored-config: xdg.configFile for mpv: ${ignored mpvHm}";
    assert lib.assertMsg (has "mpv-with-scripts: ~/.config/mpv/mpv.conf" mpvProgram)
      "eval-ignored-config: programs.mpv: ${ignored mpvProgram}";
    assert lib.assertMsg (none mpvFileGrant)
      "eval-ignored-config: a grant of the file still warns: ${ignored mpvFileGrant}";
    # the links Home Manager puts in a real directory lead into the store,
    # which the sandbox does not show: a directory grant is not enough
    assert lib.assertMsg (has "mpv-with-scripts: ~/.config/mpv/mpv.conf" mpvDirGrant)
      "eval-ignored-config: a grant of the directory silences the warning";
    assert lib.assertMsg (
      none mpvUnsandboxed && none mpvQuiet && none cliTool
    ) "eval-ignored-config: an unsandboxed app, warnIgnoredConfig = false or a cli tool warns";
    # Firefox: Flathub's --persist=.mozilla (Home Manager writes the profiles
    # into ~/.mozilla/firefox or ~/.config/mozilla/firefox)
    assert lib.assertMsg (
      has "firefox: ~/" firefoxHm && has "mozilla/firefox/" firefoxHm
    ) "eval-ignored-config: programs.firefox profiles: ${ignored firefoxHm}";
    assert lib.assertMsg (
      has "chromium: /etc/chromium/policies/managed/" chromiumNixos
      && has ''apps.chromium.extraBinds = [ { src = "/etc/chromium"; mode = "ro"; } ];'' chromiumNixos
    ) "eval-ignored-config: programs.chromium.extraOpts: ${ignored chromiumNixos}";
    assert lib.assertMsg (
      has "chromium: /etc/chromium/policies/managed/" chromiumNative
      && !(has "native-messaging-hosts" chromiumNative)
    ) "eval-ignored-config: a native-messaging host manifest is listed: ${ignored chromiumNative}";
    assert lib.assertMsg (
      count "thunderbird: /etc/thunderbird/policies/policies.json" thunderbirdTwice == 1
    ) "eval-ignored-config: a file listed more than once: ${ignored thunderbirdTwice}";
    assert lib.assertMsg (
      bravePlain.environment.etc ? "pki/tls/certs/ca-bundle.crt" && none bravePlain
    ) "eval-ignored-config: a persistent directory of the home in /etc: ${ignored bravePlain}";
    # Home Manager's `.keep` placeholder in each Firefox profile: neither
    # listed nor the example
    assert lib.assertMsg (
      !(has ".keep" firefoxHm)
    ) "eval-ignored-config: a placeholder file is listed: ${ignored firefoxHm}";
    assert lib.assertMsg (none chromiumBound)
      "eval-ignored-config: an extraBinds of /etc/chromium still warns: ${ignored chromiumBound}";
    assert lib.assertMsg (has "mpv-with-scripts: ~/.config/mpv/mpv.conf" (
      mpvLauncher true
    )) "eval-ignored-config: an app that its launcher starts sandboxed: ${ignored (mpvLauncher true)}";
    assert lib.assertMsg (none (mpvLauncher false))
      "eval-ignored-config: a launcher that starts its app without flatnix: ${ignored (mpvLauncher false)}";
    evalCheck "eval-ignored-config" (ignored mpvHm + ignored chromiumNixos);

  eval-home-manager-shadowed-apps =
    assert lib.assertMsg
      (
        builtins.length (shadowedOf {
          gnome-calculator.extraBinds = [ ];
        }) == 1
        && lib.hasInfix ''apps."gnome-calculator": '' addsBind
        && lib.hasInfix ''permissions "--nofilesystem=home"'' addsBind
        && lib.hasInfix ''appId = "org.gnome.Calculator"'' addsBind
        && lib.hasInfix ''environment.GTK_THEME = "Adwaita"'' addsBind
        && !(lib.hasInfix "extraBinds" addsBind)
      )
      "eval-home-manager-shadowed-apps: a Home Manager entry that drops the NixOS settings: ${addsBind}";
    # repeated, or the scalar set to a value of the user's own: nothing lost
    assert lib.assertMsg (
      shadowedOf {
        gnome-calculator = {
          appId = "org.gnome.Calculator";
          permissions = [
            "--nofilesystem=home"
            "--filesystem=xdg-download"
          ];
          environment.GTK_THEME = "Adwaita";
        };
      } == [ ]
    ) "eval-home-manager-shadowed-apps: a Home Manager entry that repeats the NixOS settings warns";
    assert lib.assertMsg (
      let
        w = shadowed {
          gnome-calculator = {
            appId = "org.gnome.Calculator2";
            environment.GTK_THEME = "Adwaita";
          };
        };
      in
      !(lib.hasInfix "appId" w) && lib.hasInfix "--nofilesystem=home" w
    ) "eval-home-manager-shadowed-apps: an explicit appId is reported, or the permissions are not";
    assert lib.assertMsg (
      shadowedOf { swayimg.environment.FOO = "bar"; } == [ ]
    ) "eval-home-manager-shadowed-apps: a key NixOS does not have warns";
    # an entry inside mkIf, mkMerge or mkForce: the scalars it does not set
    # are reported (they were not, when every field of such an entry
    # counted as set)
    assert lib.assertMsg (wrappedEntryFailures == [ ])
      "eval-home-manager-shadowed-apps: a dropped scalar of an entry in mkIf, mkMerge or mkForce: ${lib.concatStringsSep "; " wrappedEntryFailures}";
    evalCheck "eval-home-manager-shadowed-apps" addsBind;
}
