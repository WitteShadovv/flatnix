# SPDX-License-Identifier: GPL-3.0-or-later
#
# The warnings and assertions that the NixOS and the Home Manager module have
# in common: the text of each thing that ./findings.nix finds in their package
# lists. Each function takes the lists to look at and gives a list, empty when
# there is nothing to say. The modules decide which lists these are, and a
# condition that only one of them has stands in that module.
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
    hints: lib.optionalString (hints != [ ]) " (did you mean ${commas (map quoted hints)}?)";
  quoted = n: "\"${n}\"";

  # A package name as a Nix attribute name (quoted where it must be), for
  # the `security.flatnix.apps.<name>` lines of messages.
  nixAttr =
    n:
    if
      builtins.match "[A-Za-z_][A-Za-z0-9_'-]*" n != null
      && !(builtins.elem n [
        "assert"
        "else"
        "if"
        "in"
        "inherit"
        "let"
        "or"
        "rec"
        "then"
        "with"
      ])
    then
      n
    else
      builtins.toJSON n;

  # What both messages about one app ID say.
  onePerAppId =
    id:
    "Like Flatpak, flatnix installs one package per app ID. The app ID names the data directory (~/.var/app/${id}), the portal permissions, the desktop file and the sandbox profile, so these packages would share them and one profile would silently win.";
  ownName =
    p:
    "Packages with one package name (${p}) share security.flatnix.apps.${nixAttr p}. To keep more than one, install the others under a package name of their own, e.g. (<package> // { pname = \"${p}-<variant>\"; }), and set security.flatnix.apps.\"${p}-<variant>\".appId";
  seeTwoPackages = "See docs/troubleshooting.md, \"Two packages with one app ID\".";

  # The message for one entry of explicitAppIdClashes, in `where` (the
  # list's option). The same text as modules/app-index.py conflict_message.
  appIdClashMessage =
    where: c:
    let
      lastOf = id: lib.toLower (lib.last (lib.splitString "." id));
      # modules/app-index.py suggested_app_id
      suggested =
        pname:
        let
          last = lastOf c.appId;
          n0 = lib.toLower pname;
          ll = builtins.stringLength last;
          stripped =
            if
              lib.hasPrefix last n0
              && builtins.stringLength n0 > ll + 1
              && builtins.elem (builtins.substring ll 1 n0) [
                "-"
                "_"
                "."
              ]
            then
              builtins.substring (ll + 1) (builtins.stringLength n0) n0
            else
              n0;
          n1 = lib.concatMapStrings (ch: if builtins.match "[a-z0-9_]" ch != null then ch else "_") (
            lib.stringToCharacters stripped
          );
          n = if n1 == "" || builtins.match "[0-9].*" n1 != null then "_" + n1 else n1;
          s = "${c.appId}.${n}";
        in
        # modules/app-index.py is_valid_app_id
        if
          builtins.stringLength s <= 255
          &&
            builtins.match "[A-Za-z_][A-Za-z0-9_]*(\\.[A-Za-z_][A-Za-z0-9_]*)+\\.[A-Za-z_-][A-Za-z0-9_-]*" s
            != null
        then
          s
        else
          null;
      keep = lib.findFirst (
        h: lib.toLower h.pname == lastOf c.appId
      ) (builtins.head c.packages) c.packages;
      others = lib.filter (h: h != keep) c.packages;
      # two builds of one name: the store paths tell the lines apart
      twice = lib.length (lib.unique (map (h: h.name) c.packages)) < lib.length c.packages;
      isShared = h: lib.count (o: o.pname == h.pname) c.packages > 1;
      shared = lib.unique (map (h: h.pname) (lib.filter isShared others));
      fixes = lib.concatMap (
        h:
        let
          s = suggested h.pname;
        in
        lib.optional (s != null) "  security.flatnix.apps.${nixAttr h.pname}.appId = \"${s}\";"
      ) (lib.filter (h: !(isShared h)) others);
    in
    lib.concatStringsSep "\n" (
      [
        "security.flatnix: the app ID ${c.appId} belongs to more than one installed package in ${where}:"
      ]
      ++ map (
        h: "  ${h.name} (security.flatnix.apps.${nixAttr h.pname})" + lib.optionalString twice ", ${h.path}"
      ) c.packages
      ++ [ (onePerAppId c.appId) ]
      ++ (
        if fixes != [ ] then
          [ "Keep one of them, or give the others an app ID of their own:" ]
          ++ fixes
          ++ [
            "An app ID that is not in the Flathub database starts from the strict profile: add what the app needs with security.flatnix.apps.<name>.permissions."
          ]
        else
          [ "Keep one of them." ]
      )
      ++ lib.optional twice "Packages with one name are usually one app listed twice, for example by a programs.<name>.enable option and in a package list, or in users.users.<name>.packages and in home.packages: remove one of them. A programs.<name>.enable option installs a build of its own (with its policies, plugins or scripts): keep that one, and to install another build, set programs.<name>.package to it instead of listing it."
      ++ map (p: "${ownName p} = \"${c.appId}.<variant>\";") shared
      ++ [ seeTwoPackages ]
    );

  # The message for one entry of sameNameClashes, in `where` (the list's
  # option). `programs`: programsFor of the module system the list is in.
  sameNameClashMessage =
    where: programs: c:
    let
      progs = programs c.pname;
      by = h: lib.filter (pr: builtins.elem h.path pr.paths) progs;
      line =
        h:
        "  ${h.name} (security.flatnix.apps.${nixAttr c.pname}), ${h.path}"
        + lib.concatMapStrings (pr: ", installed by ${pr.option}.enable") (by h);
      fix =
        if progs != [ ] then
          lib.concatMapStringsSep "\n" (
            pr:
            "${pr.option}.enable installs a build of ${c.pname} of its own. Keep that one and remove ${c.pname} from ${where}. To install another build of it, set ${pr.option}.package to that build instead of listing it."
          ) progs
        else
          "Keep one of them. ${ownName c.pname} to an app ID of its own.";
    in
    lib.concatStringsSep "\n" (
      [
        "security.flatnix: ${where} has more than one build of ${c.pname}, which would get one app ID:"
      ]
      ++ map line c.packages
      ++ [
        (onePerAppId "<appId>")
        fix
        seeTwoPackages
      ]
    );
in
{
  # The warnings of both modules, in one order. A module puts its own in front.
  # It also decides about `desktopComponents` below.
  warnings =
    {
      packages, # the installed packages, as the hooks made them
      # NixOS: the D-Bus service and unit packages that a hook wraps
      services ? [ ],
      # NixOS: every package list, also those that no hook wraps
      everywhere ? packages,
      # NixOS: the packages of the Home Manager users, whom its `apps` and
      # `exclude` entries apply to as well
      users ? [ ],
      # packages of the other module: those installed next to `packages`, and
      # those that can be a plain copy of one of them (glue.plainCopies)
      installed,
      copies ? [ ],
      sources, # of glue.rawReferences
      wrapFns ? [ glue.wrap ], # of glue.unmatchedAppKeys
      files, # the files for glue.ignoredConfigFiles
    }:
    let
      refs = glue.rawReferences (packages ++ installed) sources;
      candidates = glue.unwrapped packages;
      hooked = candidates ++ glue.unwrapped services;
      # Names only (a wrapper has the name of its package): the wrappers of the
      # Home Manager module are not the NixOS module's to unwrap.
      ofUsers = lib.filter (p: lib.isDerivation p && !(p ? flatnixCli)) users;
      used = hooked ++ ofUsers;
      keys = builtins.attrNames cfg.apps;
      unmatched = glue.unmatchedAppKeys {
        inherit keys sources wrapFns;
        candidates = used ++ glue.variantOrigins false packages ++ glue.variantOrigins true ofUsers;
      };
      # an app ID lists nothing, and the report has only the listed packages
      otherwise =
        if cfg.onlyListedApps then
          ''
            If that is not
            the case, the entry sandboxes nothing (`onlyListedApps`). Use the package
            name of the app (`lib.getName`).
          ''
        else
          ''
            If that is the case,
            use the app ID as the key (e.g. "io.mpv.Mpv"), which is not checked here.
            If not, use the package name shown in `${report}`, or the app ID.
          '';
      notAName = e: e.hints == [ ] && lib.hasInfix "." e.key;
      line =
        e:
        "\"${e.key}\""
        + didYouMean e.hints
        + lib.optionalString (notAName e) " (an app ID? `exclude` takes package names)";
    in
    lib.optionals cfg.warnIgnoredConfig (
      # every file, and one example of a grant per app
      warn (glue.ignoredConfigFiles ({ inherit packages; } // files)) (
        hits:
        let
          fixes = lib.unique (
            lib.concatMap (
              app:
              let
                mine = lib.filter (h: h.app == app && h.fix != null) hits;
                dot = h: lib.hasPrefix "." (lib.last (lib.splitString "/" h.file));
              in
              # a file that is not a dotfile is the clearer example
              lib.take 1 (map (h: h.fix) (lib.filter (h: !(dot h)) mine ++ lib.filter dot mine))
            ) (lib.unique (map (h: h.app) hits))
          );
        in
        ''
          security.flatnix: this configuration writes files for these sandboxed apps
          where they most likely do not read them:
            ${lib.concatMapStringsSep "\n  " (h: "${h.app}: ${h.file}") hits}
          A sandboxed app reads its configuration from ~/.var/app/<appId>
          ($XDG_CONFIG_HOME, $XDG_DATA_HOME and its persistent directories point
          there), and its /etc is the sandbox's own, so settings and policies
          written by Home Manager's `programs.*`, `xdg.configFile`, `home.file` or
          NixOS's `environment.etc` (`programs.chromium.extraOpts` too) have no
          effect on it. To have the app read a file, grant that file read-only
          where the app reads it${
            if fixes != [ ] then ", for example\n  ${lib.concatStringsSep "\n  " fixes}\n" else " "
          }(for a file in the home, a grant of its directory is not enough: Home
          Manager's links lead into the store, which the sandbox does not show.
          The file's directory must exist in ~/.var/app/<appId>/config).
          This does not suit files the app writes itself, such as a browser
          profile. See "A sandboxed app ignores my configuration" in
          docs/troubleshooting.md, and docs/security-tradeoffs.md 4.20. Set `security.flatnix.warnIgnoredConfig = false` to silence this.
        ''
      )
    )
    # Programs started by store path.
    # "can": a copied desktop file may name its program without a path, which
    # finds the wrapper
    ++ warn refs.sandboxed (
      programs:
      ''
        security.flatnix: these programs are started by store path, bypassing the
        sandbox wrapper of the package that is installed sandboxed:
          ${lines programs}
        They ${lib.optionalString cfg.onlyListedApps "can "}run UNSANDBOXED. Point the option at the wrapper, e.g.
        `services.<x>.package = config.security.flatnix.wrapPackage pkgs.<x>;` or
        "''${config.security.flatnix.wrapPackage pkgs.<x>}/bin/<x>", or remove it.
      ''
      + lib.optionalString cfg.onlyListedApps ''
        An autostart item takes the wrapper in `programs.<x>.package` or in
        `makeAutostartItem { package = ...; }`.
      ''
    )
    ++ warn refs.notInstalled (programs: ''
      security.flatnix: these graphical apps are started by store path and are not
      installed in this configuration, so nothing sandboxes them:
        ${lines programs}
      They run UNSANDBOXED. Use the wrapper instead, e.g.
      "''${config.security.flatnix.wrapPackage pkgs.<x>}/bin/<x>".
    '')
    # `apps` and `exclude` entries that no package uses, and with
    # `onlyListedApps` those that list nothing.
    ++ warn unmatched.unmatched (entries: ''
      security.flatnix: these `apps.<name>` entries ${matchNoPackage "keys without a dot are compared with"}
        ${lines (map (e: "apps.\"${e.key}\"" + didYouMean e.hints) entries)}
      An entry still applies to a package of that name that the configuration
      wraps with `security.flatnix.wrapPackage` outside the package lists (in a
      script or a unit). Evaluation cannot always see that. ${otherwise}'')
    # A launcher without the package of its app (`nameOnly`) has a name for it
    # that may not be the package name, and no wrapper can be made of it.
    ++ warn unmatched.launcherApps (
      entries:
      let
        kinds = lib.partition (e: e.nameOnly) entries;
        keys = es: commas (map (e: quoted e.key) es);
      in
      ''
        security.flatnix: of the apps of these `apps.<name>` entries, only a launcher
        is installed that fetches the app later and does not use the entry:
          ${lines (map (e: "apps.\"${e.key}\" (installed: ${commas (map quoted e.launchers)})") entries)}
      ''
      + lib.optionalString (kinds.right != [ ]) ''
        The launcher of ${keys kinds.right} knows only a name and not the package of
        the app. flatnix cannot sandbox such an app, and its package name may be
        another one. Give the launcher the app as a package. For deferred-apps move it
        from `apps` to `packages` (from `cliApps` to `cliPackages`) or set
        `extraApps.<name>.package`. Then use its package name (`lib.getName`) in the
        entry.
      ''
      + lib.optionalString (kinds.wrong != [ ]) ''
        Keep the name of the entry${
          lib.optionalString (kinds.right != [ ]) " for ${keys kinds.wrong}"
        }. An entry with the launcher's name does not reach
        the app.
      ''
      + ''
        The entry applies when the launcher starts the app through flatnix with this
        configuration, or when the app itself is installed. For deferred-apps set
        `programs.deferredApps.flatnix.enable = true` and take the app out of
        `programs.deferredApps.flatnix.ignore`. If the app is meant to run without
        flatnix, remove the entry.
      ''
    )
    ++ warn (glue.unlistedAppIds keys (packages ++ users)) (ids: ''
      security.flatnix: with `onlyListedApps` an entry lists an app by its package
      name. An app ID selects no package, so these entries sandbox nothing:
        ${lib.concatMapStringsSep "\n  " (
          u:
          "apps.\"${u.key}\""
          +
            lib.optionalString (u.hints != [ ])
              " (add ${lib.concatMapStringsSep " or " (n: "apps.${nixAttr n}.enable = true") u.hints})"
        ) ids}
      Add an entry with the package name (`lib.getName`) of each app. The settings
      under its app ID apply to it then. If the app is sandboxed already, move the
      settings to an entry with its package name.
    '')
    ++ warn (glue.listedUnwrapped everywhere).skipped (names: ''
      security.flatnix: these apps are listed (`onlyListedApps`) and still run
      UNSANDBOXED:
        ${lines names}
      The reason is `security.flatnix.exclude` (excluded), the built-in list of
      programs that need the host (builtin-exclude) or the package itself
      (flatnixSkip). Remove the entry of an app that should stay as it is. To
      sandbox one, take it out of `exclude` and add the package to
      `security.flatnix.extraPackagesToWrap`.
    '')
    ++ warn (glue.plainCopies everywhere copies) (names: ''
      security.flatnix: these apps are installed sandboxed and as a plain package
      too, which can run UNSANDBOXED:
        ${lines names}
      List them with `security.flatnix.apps.<name>.enable = true` where the plain
      package is installed (NixOS entries also apply to Home Manager), or remove
      it.
    '')
    ++ warn (glue.unmatchedExcludes cfg.exclude used sources) (entries: ''
      security.flatnix: these `exclude` entries ${matchNoPackage "they are compared with"}
        ${lines (map line entries)}
      An entry still applies to a package of that name that the configuration
      passes to `security.flatnix.wrapPackage` outside the package lists.
      Evaluation cannot always see that. If that is not the case, use the
      package name shown in `${report}`.
    '')
    ++ warn (glue.builtinExcludedApps candidates) (names: ''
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
    '')
    # Packages that decide their own sandbox (security-tradeoffs.md 5.6).
    ++ warn (glue.selfOptOuts hooked) (names: ''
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
    ++ warn (glue.claimedWrappers hooked) (names: ''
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
    '')
    ++ warn (glue.fhsDisabledApps packages) (names: ''
      security.flatnix: `fhs.enable = false`, so these FHS environments
      (`buildFHSEnv` packages) in ${
        byModule {
          nixos = "`environment.systemPackages` and `users.users.*.packages`";
          home-manager = "`home.packages`";
        }
      } run UNSANDBOXED:
        ${commas names}
      Keep FHS mode on (the default) and add only a package that does not
      work in it to `security.flatnix.exclude`. That also acknowledges it and
      removes it from this warning.
    '')
    ++ lib.optionals cfg.warnBroadGrants (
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
    )
    ++ warn (glue.fhsSpawnNoneApps packages) (names: ''
      security.flatnix: these sandboxed multi-arch FHS environments
      (`buildFHSEnv` packages with 32-bit libraries) have Spawn access `none`,
      the default of `spawn.defaultAccess`:
        ${commas names}
      Game launchers and Wine front-ends packaged this way often start their
      container runtime (such as the Steam Linux Runtime) through the Spawn
      portal of `org.freedesktop.portal.Flatpak` once they see a Flatpak
      sandbox. With access `none` the session-bus proxy refuses those calls,
      and such an app can stop at its first start with its own error, for
      example that it needs a working flatpak-portal service. If an app needs
      Spawn, set `apps.<name>.spawn = "all"` for it (relaunches; "sandbox"
      allows only sub-sandboxes, docs/spawn.md 5.1). To keep Spawn off for it,
      set `apps.<name>.spawn = "none"`, which also silences this warning.
    '')
    ++ lib.optional (cfg.defaultPolicy == "unsandboxed" && !cfg.onlyListedApps) (
      "security.flatnix: `defaultPolicy = \"unsandboxed\"`: graphical apps without"
      + byModule {
        nixos = "\na Flathub entry run without any sandbox, unless `apps.<name>.appId` gives\nthem an app ID. See `${report}` for which ones.\n";
        home-manager = " a\nFlathub entry run without any sandbox, unless `apps.<name>.appId` gives\nthem an app ID.\n";
      }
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
      map (appIdClashMessage where) ids
      ++ map (sameNameClashMessage where (glue.programsFor programs)) builds
    );
}
