# SPDX-License-Identifier: GPL-3.0-or-later
#
# The warnings and assertions that the NixOS and the Home Manager module have
# in common, about what ./findings.nix finds in their package lists. Each
# function takes the lists to look at and gives a list, empty when there is
# nothing to say. The modules decide which lists these are, and a condition
# that only one of them has stands in that module.
{
  lib,
  cfg, # security.flatnix (NixOS or HM)
  glue, # ./wrap.nix for the same configuration, which has the findings
  variant, # "nixos" or "home-manager"
}:
let
  # The part of a message that differs between the modules, with its line
  # breaks.
  byModule = texts: texts.${variant};
  report = byModule {
    nixos = "system.build.flatnixReport";
    home-manager = "home.flatnixReport";
  };
  matchNoPackage =
    compared:
    byModule {
      nixos = "match no installed package\n(${compared} `lib.getName` of each package):";
      home-manager = "match no package in\n`home.packages` (${compared} `lib.getName`):";
    };

  warn = found: message: lib.optional (found != [ ]) (message found);
  refuse = message: {
    assertion = false;
    inherit message;
  };

  commas = lib.concatStringsSep ", ";
  lines = lib.concatStringsSep "\n  ";
  didYouMean =
    hints: lib.optionalString (hints != [ ]) " (did you mean ${commas (map (h: "\"${h}\"") hints)}?)";
in
{
  # ---------------------------------------------------------------------
  # warnings

  # Programs started by store path (glue.rawReferences).
  rawReferences =
    packages: sources:
    let
      refs = glue.rawReferences packages sources;
    in
    warn refs.sandboxed glue.rawRefsWarning
    ++ warn refs.notInstalled (programs: ''
      security.flatnix: these graphical apps are started by store path and are not
      installed in this configuration, so nothing sandboxes them:
        ${lines programs}
      They run UNSANDBOXED. Use the wrapper instead, e.g.
      "''${config.security.flatnix.wrapPackage pkgs.<x>}/bin/<x>".
    '');

  # The module's own `apps` entries that no package uses. The arguments are
  # those of glue.unmatchedAppKeys.
  unusedApps =
    args:
    let
      found = glue.unmatchedAppKeys ({ keys = builtins.attrNames cfg.apps; } // args);
    in
    warn found.unmatched (entries: ''
      security.flatnix: these `apps.<name>` entries ${matchNoPackage "keys without a dot are compared with"}
        ${lines (map (e: "apps.\"${e.key}\"" + didYouMean e.hints) entries)}
      ${glue.unmatchedAppsAdvice report}'')
    ++ warn found.launcherApps glue.launcherAppsWarning;

  # The same for its `exclude` entries.
  unusedExcludes =
    candidates: sources:
    let
      notAName = e: e.hints == [ ] && lib.hasInfix "." e.key;
      line =
        e:
        "\"${e.key}\""
        + didYouMean e.hints
        + lib.optionalString (notAName e) " (an app ID? `exclude` takes package names)";
    in
    warn (glue.unmatchedExcludes cfg.exclude candidates sources) (entries: ''
      security.flatnix: these `exclude` entries ${matchNoPackage "they are compared with"}
        ${lines (map line entries)}
      ${glue.unmatchedExcludesAdvice report}'');

  # `onlyListedApps`
  unlistedAppIds =
    packages:
    warn (glue.unlistedAppIds (builtins.attrNames cfg.apps) packages) glue.unlistedAppIdsWarning;
  listedUnwrapped =
    packages: warn (glue.listedUnwrapped packages).skipped glue.listedUnwrappedWarning;
  plainCopies = own: other: warn (glue.plainCopies own other) glue.plainCopiesWarning;

  builtinExcluded =
    candidates:
    warn (glue.builtinExcludedApps candidates) (names: ''
      security.flatnix: these ${
        byModule {
          nixos = "installed packages are left UNSANDBOXED by the\nbuilt-in";
          home-manager = "packages in `home.packages` are left UNSANDBOXED\nby the built-in";
        }
      } exclude list (editors/IDEs, FHS game launchers, system
      administration tools):
        ${commas names}
      Flathub ships most such apps sandboxed. Editors and launchers can be
      sandboxed by adding them to `security.flatnix.extraPackagesToWrap`
      (administration tools usually need the system bus or devices and do
      not work sandboxed). Add them to
      `security.flatnix.exclude` to acknowledge and silence this warning.
    '');

  # Packages that decide their own sandbox (security-tradeoffs.md 5.6).
  selfDeciding =
    candidates:
    warn (glue.selfOptOuts candidates) (names: ''
      security.flatnix: these ${
        byModule {
          nixos = "installed packages (system, user, D-Bus service\nor unit packages) opt themselves out of sandboxing\n";
          home-manager = "packages in `home.packages` opt themselves out\nof sandboxing ";
        }
      }(`passthru.flatnixSkip`) and run UNSANDBOXED:
        ${commas names}
      The package decides this, not your configuration. Add them to
      `security.flatnix.exclude` to acknowledge and silence this warning, or
      to `security.flatnix.extraPackagesToWrap` to sandbox them.
    '')
    ++ warn (glue.claimedWrappers candidates) (names: ''
      security.flatnix: these ${
        byModule {
          nixos = "installed packages (system, user, D-Bus service\nor unit packages) say they are flatnix wrappers (`flatnixWrapped`) that\n";
          home-manager = "packages in `home.packages` say they are flatnix\nwrappers (`flatnixWrapped`) that ";
        }
      }this configuration did not make:
        ${commas names}
      The build passes such a package through unchanged when its files have the
      shape of a wrapper. Its own files, not your configuration, then decide its
      sandbox, and the report marks it CHECK. Add them to
      `security.flatnix.exclude` to acknowledge and silence this warning, or to
      `security.flatnix.extraPackagesToWrap` to wrap them with your settings.
    '');

  # The arguments are those of glue.ignoredConfigFiles.
  ignoredConfig =
    args:
    lib.optionals cfg.warnIgnoredConfig (warn (glue.ignoredConfigFiles args) glue.ignoredConfigWarning);

  fhsDisabled =
    packages:
    warn (glue.fhsDisabledApps packages) (
      glue.fhsDisabledWarning (byModule {
        nixos = "`environment.systemPackages` and `users.users.*.packages`";
        home-manager = "`home.packages`";
      })
    );
  fhsSpawnNone = packages: warn (glue.fhsSpawnNoneApps packages) glue.fhsSpawnNoneWarning;

  broadGrants =
    packages:
    lib.optionals cfg.warnBroadGrants (
      warn (glue.broadGrants packages) (apps: ''
        security.flatnix (informational): these sandboxed apps ${
          byModule {
            nixos = "keep a\nhome/host";
            home-manager = "in `home.packages`\nkeep a home/host";
          }
        } filesystem grant of their Flathub entry:
          ${lines apps}
        They are kept (Flatpak grants the same). Narrow one by revoking each
        grant listed and adding back what the app needs, e.g. for `home`
        `apps.<name>.permissions = [ "--nofilesystem=home" "--filesystem=xdg-documents" ];`
        (revoking `host` leaves a `home` grant in place), or accept it with
        `apps.<name>.acknowledgedBroadGrants = [ "home" ];`.
        Only app IDs known at evaluation time are listed. The `broadGrants`
        section of `${report}` lists every app, and
        `security.flatnix.broadGrantsCheck = "error"` checks every app at
        build time. Set `security.flatnix.warnBroadGrants = false` to silence
        this.
      '')
    );

  desktopComponents =
    lib.optional (cfg.desktopComponents == "report-only") ''
      security.flatnix: `desktopComponents = "report-only"` is deprecated: it is
      now called "sandboxed", the default. Remove the setting or write
      `desktopComponents = "sandboxed"`. The old name works until a later
      release.
    ''
    ++ lib.optional (cfg.desktopComponents == "unsandboxed") ''
      security.flatnix: `desktopComponents = "unsandboxed"`: every package
      that carries desktop-component signals (which it declares itself)
      runs without any sandbox. To exempt only the components you trust,
      remove the setting and list them in `security.flatnix.exclude`. See
      `${report}` for which ones.
    '';

  # ---------------------------------------------------------------------
  # assertions

  # Forces type checking of every `apps.*` entry (option values are lazy, so
  # an unused entry would otherwise never be checked).
  appTypes = {
    assertion = builtins.deepSeq (lib.mapAttrs (_: a: a) cfg.apps) true;
    message = "unreachable";
  };

  # The setuid guard of `tools` and the refused `extraBinds`. wrap.nix makes
  # no wrapper with such a setting either.
  refusedSettings = map refuse (
    glue.toolErrors ++ map (e: "security.flatnix: refused bind: ${e}") glue.bindErrors
  );

  # One package per app ID (docs/architecture.md 6.15) in the list `where`.
  # `ids`: explicitAppIdClashes, the IDs set explicitly (the app index checks
  # the resolved ones at build time). `builds`: sameNameClashes, two builds of
  # one app, usually a `programs.<name>.enable` next to the package in the
  # list. `programs`: the arguments of programsFor (all in findings.nix).
  appClashes =
    {
      where,
      programs,
      ids,
      builds,
    }:
    map refuse (
      map (glue.appIdClashMessage where) ids
      ++ map (glue.sameNameClashMessage where (glue.programsFor programs)) builds
    );
}
