# SPDX-License-Identifier: GPL-3.0-or-later
#
# What the package lists of a configuration say about it, for the warnings
# and assertions of both modules: apps that run outside a sandbox, settings
# that apply to nothing, two packages with one app ID. The text of each is in
# ./diagnostics.nix.
#
# Evaluation only. The modules find all of it in ./wrap.nix, and no wrapper
# depends on a finding.
{
  lib,
  pkgs,
  cfg, # security.flatnix (NixOS or HM)
  common, # ./common-options.nix
  # the rest as in ./wrap.nix
  apps,
  flatnixLib,
  wrapCfg,
  reportCfg,
  wrap,
  isOwnWrapper,
  isGuiWrapper,
  forcedNames,
  listed,
  outPathOf,
  broadDb,
}:
let
  # `value`, or `fallback` if its evaluation throws.
  tryOr =
    fallback: value:
    let
      r = builtins.tryEval value;
    in
    if r.success then r.value else fallback;
  # The same, where a part of `value` may throw.
  tryAllOr = fallback: value: tryOr fallback (builtins.deepSeq value value);

  # The package that the wrapper `p` is made of, or `p` itself.
  originalOf = p: p.unwrapped or p;

  # The wrappers (`wrapped`) or the plain packages among `ps`.
  ofKind =
    wrapped:
    lib.filter (p: lib.isDerivation p && !(p ? flatnixCli) && (p.flatnixWrapped or false) == wrapped);

  # A launcher-only wrapper (a local-only build such as makeDesktopItem, or
  # a `userLaunchers` package): it takes another app's identity, so it never
  # holds an app ID of its own (lib/wrapPackage.nix launcherOverrides).
  launcherOnly =
    p:
    let
      u = originalOf p;
    in
    (u.preferLocalBuild or false) && (u.allowSubstitutes or true) == false
    || (p.flatnixSpec.package.userLauncher or null) != null;

  # A wrapper that holds an app ID of its own. Also one of another module
  # system (a user's Home Manager in the NixOS check of that user's list), so
  # by flatnixWrapped and not isGuiWrapper.
  ownsAppId =
    p: lib.isDerivation p && p.flatnixWrapped or false && !(p ? flatnixCli) && !(launcherOnly p);

  # The wrappers among `ps` that have one `keyOf`, as
  # [ { <key>; packages = [ { name; pname; path; } ]; } ] about their
  # originals. Those with one `pathOf` are one package (listed twice). A list
  # whose wrappers throw (a refused bind, a bad tool path) has an assertion or
  # an error of its own for that, so nothing is found in it.
  clashes =
    key: keyOf: pathOf: ps:
    let
      entry = p: {
        name = builtins.unsafeDiscardStringContext (originalOf p).name;
        pname = builtins.unsafeDiscardStringContext (lib.getName (originalOf p));
        path = outPathOf (originalOf p);
      };
      distinct = same: lib.attrValues (lib.listToAttrs (map (p: lib.nameValuePair (pathOf p) p) same));
      groups = lib.mapAttrs (_: distinct) (lib.groupBy keyOf ps);
      found = lib.mapAttrsToList (value: same: {
        ${key} = value;
        packages = lib.sort (a: b: if a.name == b.name then a.path < b.path else a.name < b.name) (
          map entry same
        );
      }) (lib.filterAttrs (_: same: builtins.length same > 1) groups);
    in
    tryAllOr [ ] found;

  # ---------------------------------------------------------------------
  # Eval-time diagnostics. Used only by `warnings`, never on the apply path,
  # so they may read the (already hooked) package lists.

  isSkipped = p: p.flatnixSkip or (p.passthru.flatnixSkip or false);

  # Whether a package name is probably a graphical app. Whether a package
  # has desktop entries is only known at build time, so this uses eval-time
  # data: the curated pname aliases, the last component of every Flathub app
  # ID (org.flameshot.Flameshot -> flameshot) and the `apps` keys.
  guiNames =
    broadAliases
    // lib.genAttrs (map (id: lib.toLower (lib.last (lib.splitString "." id))) (
      builtins.attrNames broadDb
    )) (_: true);
  stripSuffixes =
    n:
    builtins.foldl' (acc: suf: lib.removeSuffix suf acc) n [
      "-bin"
      "-wrapped"
      "-unwrapped"
      "-with-scripts"
    ];
  likelyGui =
    n: apps ? ${n} || guiNames ? ${lib.toLower n} || guiNames ? ${lib.toLower (stripSuffixes n)};

  # Broad filesystem grants of the Flathub entry (informational; the
  # builder's report has the authoritative list, see cli.py cmd_report).
  # Only app IDs fixed at evaluation time are known here: the `apps.<pname>`
  # appId override, else the curated pname alias.
  inherit (common) broadFilesystems;
  # "host:ro" -> "host", "~" -> "home" (context.py parse_filesystem)
  fsKey =
    f:
    let
      k = builtins.head (lib.splitString ":" f);
    in
    if k == "~" then "home" else k;
  # Filesystems revoked by finish-args (`--nofilesystem=host:reset`
  # revokes every filesystem grant). apps.*.permissions only accepts the
  # "--opt=value" form (permissionType).
  revoked =
    args:
    let
      nofs = map (a: fsKey (lib.removePrefix "--nofilesystem=" a)) (
        lib.filter (lib.hasPrefix "--nofilesystem=") args
      );
    in
    if lib.any (a: a == "--nofilesystem=host:reset") args then broadFilesystems else nofs;
  broadAliases = (lib.importJSON ../lib/data/aliases.json).byPname or { };
  broadNixOverrides = lib.importJSON ../lib/data/nix-overrides.json;
  # filesystems of a DB entry after archOverrides.<arch> (context.py
  # entry_for_arch: an override key replaces the whole value, null drops it)
  entryFilesystems =
    e:
    let
      ov = (e.archOverrides or { }).${flatnixLib.flatpakArch} or null;
      context = if ov != null && ov ? context then ov.context else e.context or null;
    in
    if context == null then [ ] else context.filesystems or [ ];
  # What the configuration says about a package, as far as the evaluation
  # knows: its app ID (`apps.<name>.appId`, else the curated aliases) and the
  # entries of `apps` that apply, in their order (wrap.py override_entries).
  settingsOf =
    p:
    let
      name = lib.getName p;
      set = apps.${name}.appId or null;
      appId =
        if set != null then set else broadAliases.${name} or broadAliases.${stripSuffixes name} or null;
      keys = lib.filter (k: k != null) [
        "org.flatnix.${name}"
        appId
        name
      ];
    in
    {
      inherit name appId;
      entries = map (k: apps.${k}) (lib.filter (k: apps ? ${k}) (lib.unique keys));
    };
  broadGrantsOf =
    p:
    let
      inherit (settingsOf p) name appId entries;
      grants = lib.unique (
        lib.filter (f: builtins.elem (fsKey f) broadFilesystems && !(lib.hasPrefix "!" f)) (
          entryFilesystems broadDb.${appId}
        )
      );
      gone = revoked ((broadNixOverrides.${appId} or [ ]) ++ lib.concatMap (e: e.permissions) entries);
      # apps.<name>.acknowledgedBroadGrants: "home" covers any mode,
      # "home:ro" the read-only grant (wrap.py check_broad_grants)
      acked = lib.concatMap (e: e.acknowledgedBroadGrants) entries;
      ackedGrant =
        f: builtins.elem (fsKey f) acked || (lib.hasSuffix ":ro" f && builtins.elem "${fsKey f}:ro" acked);
      kept = lib.filter (f: !(builtins.elem (fsKey f) gone) && !(ackedGrant f)) grants;
    in
    if
      appId == null || !(broadDb ? ${appId}) || lib.any (e: e.replacePermissions) entries || kept == [ ]
    then
      null
    else
      "${name} (${appId}): ${lib.concatStringsSep " " kept}";

  # The strings of a value through which a module can start a program:
  # strings, paths and derivations (their outPath), in lists and attribute
  # sets of them; anything else is skipped.
  stringsOf =
    v:
    if v == null then
      [ ]
    else if lib.isStringLike v then
      [ v ]
    else if builtins.isList v then
      lib.concatMap stringsOf v
    else if builtins.isAttrs v then
      lib.concatMap stringsOf (lib.attrValues v)
    else
      [ ];

  # The store references of a value: the derivation paths of its string
  # context and its text without context. Errors count as no reference.
  storeRefs =
    v:
    let
      s = lib.concatMapStringsSep "\n" toString (stringsOf v);
    in
    tryAllOr
      {
        drvs = [ ];
        text = "";
      }
      {
        drvs = builtins.attrNames (builtins.getContext s);
        text = builtins.unsafeDiscardStringContext s;
      };

  # Whether `text` runs a program of one of the store paths `outs`:
  # "<out>/bin", "/sbin" or "/libexec", followed by the end or by anything
  # that cannot continue a file name (a path, PATH or word separator, a
  # quote, a shell expansion). Icons, data and configuration files of a
  # package are not launches.
  runsFrom =
    text: outs:
    let
      nameChar = c: builtins.match "[A-Za-z0-9._+-]" c != null;
      ends = s: s == "" || !(nameChar (builtins.substring 0 1 s));
      at =
        p:
        lib.hasInfix p text
        && lib.any ends (
          builtins.tail (lib.filter builtins.isString (builtins.split (lib.escapeRegex p) text))
        );
    in
    lib.any (
      o:
      lib.any (d: at "${o}/${d}") [
        "bin"
        "sbin"
        "libexec"
      ]
    ) outs;
  outPathsOf =
    p:
    tryOr [ ] (
      map builtins.unsafeDiscardStringContext (
        if p ? outputs then map (o: p.${o}.outPath) (lib.filter (o: p ? ${o}) p.outputs) else [ p.outPath ]
      )
    );
  drvKey = p: builtins.unsafeDiscardStringContext p.drvPath;

  # The name of a derivation path: /nix/store/<hash>-firefox-133.0.drv -> firefox
  drvPname =
    d:
    let
      b = baseNameOf d;
    in
    (builtins.parseDrvName (
      lib.removeSuffix ".drv" (builtins.substring 33 (builtins.stringLength b) b)
    )).name;
  # Names of graphical apps in the curated data only (the pname aliases and
  # the `apps` keys), for store references to packages that are not
  # installed: the last components of Flathub app IDs also name many
  # command-line tools and services.
  knownGui = n: apps ? ${n} || broadAliases ? ${n} || broadAliases ? ${stripSuffixes n};
  excludedName =
    n:
    !(builtins.elem n forcedNames)
    && (builtins.elem n wrapCfg.exclude || (cfg.useBuiltinExcludes && excludesData ? ${n}));
  # The nixpkgs package a store reference `d` is, if it is a graphical app
  # by the curated data that flatnix would sandbox: `pkgs.<name>` with
  # exactly that derivation. A wrapper (config.security.flatnix.wrapPackage)
  # or an override is another derivation and never matches.
  pkgsGuiOf =
    d:
    let
      n = drvPname d;
      p = pkgs.${n};
      isIt = tryOr false (lib.isDerivation p && !(isSkipped p) && drvKey p == d);
    in
    if knownGui n && listed n && !(excludedName n) && pkgs ? ${n} && isIt then p else null;

  # Editors, FHS launchers and admin tools are excluded by default but are
  # sandboxed on Flathub; these members of those categories are CLI-only or
  # not apps, so they are not worth a warning.
  excludesData = (lib.importJSON ../lib/data/excludes.json).excludes;
  warnExcludeCategories = [
    "editor/IDE"
    "FHS environment launcher"
    "system administration tool"
  ];
  quietExcludes = [
    "neovim"
    "vim"
    "helix"
    "kakoune"
    "emacs-nox"
    "qemu"
    "wireshark-cli"
    "cups"
    "fwupd"
    "hplip"
    "distrobox"
    "toolbox"
    "steam-run"
    "appimage-run"
    "buildFHSEnv"
    "gnome-keyring"
    "polkit-gnome"
    "polkit_gnome"
    "mate-polkit"
    "hyprpolkitagent"
    "usbguard-notifier"
    # installed by default with GNOME / Plasma; they need the system bus or
    # devices and would not work sandboxed anyway
    "gnome-logs"
    "gnome-system-monitor"
    "seahorse"
    "gnome-disk-utility"
    "kwalletmanager"
    "discover"
    "plasma-systemmonitor"
    "ksystemlog"
  ];

  # The store references of the build of `p` (a script: the programs it
  # starts).
  buildRefs = p: storeRefs (p.drvAttrs or { });
  # The package names in store references: of the derivations, and of the
  # store paths in the text, which may have no string context (a package
  # that fetches an app later must not depend on it).
  refNames =
    r:
    map drvPname r.drvs
    ++ map (m: (builtins.parseDrvName (builtins.head m)).name) (
      lib.filter builtins.isList (
        builtins.split "${lib.escapeRegex builtins.storeDir}/[0-9a-z]{32}-([A-Za-z0-9+._?=-]+)" r.text
      )
    );

  # A launcher that fetches its app when it starts and says so:
  # passthru.deferred = { name; package; }, the name it gives the app and
  # the app's package, or null when it knows no package (deferred-apps).
  # Evaluation sees the launcher in the package lists, never the app. Known
  # by that attribute only, not by its name.
  #   own:     its package name
  #   app:     the package name of the app, which `apps` entries go by
  #   alias:   the name it gives the app
  #   package: the package of the app, or null
  #   recipe:  passthru.deferredFlatnixRecipe, a derivation that holds a
  #            flatnix wrapper of the app for the first start, or null
  #   usesFlatnix: it has a recipe. It starts the app in that wrapper's
  #            sandbox, and flatnix leaves the launcher itself alone
  #            (`exclude`).
  # null for every other package. A claim of another form is none.
  deferredLauncher =
    p:
    let
      u = if p.flatnixWrapped or false then originalOf p else p;
      nameOf = n: if builtins.isString n && n != "" then builtins.unsafeDiscardStringContext n else null;
      alias = tryOr null (nameOf (u.deferred.name or null));
      package = tryOr null (
        let
          q = u.deferred.package or null;
          outputs = q.outputs or [ "out" ];
          ok =
            lib.isDerivation q
            && builtins.isString (q.name or null)
            && q ? drvPath
            && q ? outPath
            # wrapping reads every output
            && builtins.isList outputs
            && lib.all (o: builtins.isString o && q ? ${o}) outputs;
        in
        if ok && nameOf (lib.getName q) != null then q else null
      );
    in
    if alias == null then
      null
    else
      {
        inherit alias package;
        own = lib.getName u;
        app = if package == null then alias else nameOf (lib.getName package);
        usesFlatnix = u ? deferredFlatnixRecipe;
        recipe = u.deferredFlatnixRecipe or null;
      };
  # Whether the launcher `l` starts its app in the wrapper that a function
  # of `wrapFns` makes of it, so that the `apps` entry of the app applies:
  # its recipe holds that wrapper's spec. A recipe with other settings (of
  # another configuration) does not count.
  startsWrapper =
    wrapFns: l:
    tryOr false (
      l.usesFlatnix
      && l.package != null
      && lib.isDerivation l.recipe
      && (
        let
          inherit (buildRefs l.recipe) text;
        in
        lib.any (
          f:
          let
            w = f l.package;
            spec = builtins.unsafeDiscardStringContext (builtins.toJSON w.flatnixSpec);
          in
          # not lib.hasInfix: a regular expression of this size
          (w.flatnixWrapped or false) && builtins.replaceStrings [ spec ] [ "" ] text != text
        ) wrapFns
      )
    );

  # What the element `p` of a package list starts: itself, or for a launcher
  # that fetches its app the wrapper it starts the app in, if any.
  startedApp =
    p:
    let
      l = deferredLauncher p;
    in
    if l == null then [ p ] else lib.optional (startsWrapper [ wrap ] l) (wrap l.package);

  # The apps that the launchers among `packages` start in a flatnix wrapper
  # that they make at the first start, for the readers of the app index
  # (modules/app-index.nix deferred). No index has them: their wrapper is not
  # part of the configuration.
  #   name:    the name the launcher gives the app
  #   package: { name; pname; } of the app, or null
  #   program: the program it starts (passthru.deferred.exe), or null
  #   sandbox: the store path of the wrapper before the launcher adds itself
  #            as an input, or null. Launchers with one value start one
  #            sandbox, whatever program they start in it.
  #   appId:   the app ID as far as evaluation knows it: from the settings of
  #            the wrapper, else the curated alias of the package name. Only
  #            the wrapper has the real one.
  #   recipe:  the store path of the recipe. `launch.nix` in it evaluates to
  #            the derivation of the checked start commands: its output has
  #            the file `app-id`, its `wrapperOutputs` are the wrapper.
  deferredApps =
    wrapFns: packages:
    let
      plain = builtins.unsafeDiscardStringContext;
      entry =
        p:
        let
          l = deferredLauncher p;
          u = if p.flatnixWrapped or false then originalOf p else p;
          exe = u.deferred.exe or null;
          pname = plain (lib.getName l.package);
          wrapFn = lib.findFirst (f: startsWrapper [ f ] l) null wrapFns;
          wrapper = if wrapFn == null then null else wrapFn l.package;
          override = wrapper.flatnixSpec.appIdOverride or null;
        in
        tryAllOr null (
          if l == null || !l.usesFlatnix || !(lib.isDerivation l.recipe) then
            null
          else
            {
              name = l.alias;
              package = lib.mapNullable (q: {
                name = plain q.name;
                inherit pname;
              }) l.package;
              program = if builtins.isString exe && exe != "" then plain exe else null;
              sandbox = lib.mapNullable (w: plain w.outPath) wrapper;
              appId = if wrapper == null || override != null then override else broadAliases.${pname} or null;
              recipe = "${l.recipe}";
            }
        );
    in
    lib.unique (lib.remove null (map entry (lib.filter lib.isDerivation packages)));

  # The names among `keys` that match no `lib.getName` of `candidates`
  # (originals) or `extraPackagesToWrap`, each with up to five installed
  # names it may be a typo of. For a launcher that fetches its app
  # (deferredLauncher), `matches launcher key` says whether the entry has an
  # effect, and `suggest launcher` is the name to put in the entry.
  # [ { key; hints = [names]; launchers = [names]; nameOnly; } ],
  # `launchers`: those of an app with the key as its name. `nameOnly`: none
  # of them has the package of the app, so its name is only the launcher's
  # claim
  unmatchedNames =
    { matches, suggest }:
    keys: candidates:
    let
      packages = lib.filter lib.isDerivation (candidates ++ wrapCfg.extraPackagesToWrap);
      deferred = lib.partition (x: x.launcher == null) (
        map (package: {
          inherit package;
          launcher = deferredLauncher package;
        }) packages
      );
      others = map (x: x.package) deferred.right;
      launchers = map (x: x.launcher) deferred.wrong;
      # strings among `candidates` are names (variantOrigins)
      names = lib.unique (lib.filter lib.isString candidates ++ map lib.getName others);
      byName = lib.groupBy lib.getName others;
      # A name that contains the key is a hint ("clocks" -> "gnome-clocks",
      # "anki" -> "anki-with-addons") unless the package is something built
      # around the key's package, such as a script that starts it: a text
      # file, or a name that does not start with the key and a build that
      # refers to a package of the key's name.
      builtAround =
        lk: p:
        (p ? text && launcherOnly p)
        || (
          !(lib.hasPrefix lk (lib.toLower (lib.getName p)))
          && lib.any (n: lib.toLower n == lk) (refNames (buildRefs p))
        );
      contains =
        lk: n:
        lib.hasInfix lk (lib.toLower n)
        && (likelyGui n || !(lib.any (builtAround lk) (byName.${n} or [ ])));
      # or a typo ("vlcc" -> "vlc")
      typo = lk: n: lib.strings.levenshteinAtMost 2 lk (lib.toLower n);
      # or its attribute (`onlyListedApps`: "libreoffice-fresh" -> "libreoffice")
      isAttrOf =
        k: n:
        cfg.onlyListedApps
        && tryOr false (lib.isDerivation (pkgs.${k} or null) && lib.getName pkgs.${k} == n);
      meansLauncher =
        lk: l:
        typo lk l.own
        || lib.any (n: lib.hasInfix lk (lib.toLower n) || typo lk n) [
          l.app
          l.alias
        ];
    in
    map (
      k:
      let
        lk = lib.toLower k;
        ofKey = lib.filter (l: l.app == k) launchers;
      in
      {
        key = k;
        hints = lib.take 5 (
          lib.unique (
            lib.filter (n: contains lk n || typo lk n || isAttrOf k n) names
            ++ lib.filter (n: n != k) (map suggest (lib.filter (meansLauncher lk) launchers))
          )
        );
        launchers = lib.unique (map (l: l.own) ofKey);
        nameOnly = ofKey != [ ] && lib.all (l: l.package == null) ofKey;
      }
    ) (lib.filter (k: !(builtins.elem k names) && !(lib.any (l: matches l k) launchers)) keys);
in
{
  inherit deferredLauncher deferredApps;

  # Non-dotted `apps` keys (package names) among `keys` that match no
  # `lib.getName` of `candidates` (originals) and no wrapper that evaluation
  # can see in use (wrapPackage): one that a package of `candidates` (a
  # script) or a value of `sources` (rawReferences) refers to directly. A
  # store reference does not say whether it is a wrapper, so it counts only
  # when it is the one that a function of `wrapFns` makes of `pkgs.<key>`;
  # the wrapper of an override, or one further down (a script started by a
  # script), is not seen, and the warning says so. A path without string
  # context counts too (refNames). An entry of an app that a launcher
  # fetches (deferredLauncher) counts when the launcher starts the app in
  # the wrapper with that entry. The launcher's own name counts only when
  # flatnix does not leave the launcher alone.
  # -> { unmatched = [ { key; hints = [names]; } ];
  #      launcherApps = [ { key; launchers = [names]; nameOnly; } ]; }, the
  # second the entries of an app of which only a launcher without them is
  # installed
  unmatchedAppKeys =
    {
      keys,
      candidates,
      sources,
      wrapFns ? [ wrap ],
    }:
    let
      refs =
        map (p: buildRefs (if p.flatnixWrapped or false then originalOf p else p)) (
          lib.filter lib.isDerivation candidates
        )
        ++ map (s: storeRefs s.value) (lib.attrValues sources);
      drvs = lib.genAttrs (lib.concatMap (r: r.drvs) refs) (_: true);
      used =
        w:
        drvs ? ${drvKey w}
        || lib.any (r: lib.any (o: lib.hasInfix o r.text) ([ (drvKey w) ] ++ outPathsOf w)) refs;
      usesWrapper =
        k:
        let
          p = pkgs.${k};
        in
        pkgs ? ${k}
        && tryOr false (
          lib.isDerivation p
          && lib.getName p == k
          && lib.any (
            f:
            let
              w = f p;
            in
            (w.flatnixWrapped or false) && drvKey w != drvKey p && used w
          ) wrapFns
        );
      found = lib.partition (u: u.launchers == [ ]) (
        lib.filter (u: !(usesWrapper u.key)) (
          unmatchedNames {
            matches = l: k: (k == l.own && !l.usesFlatnix) || (k == l.app && startsWrapper wrapFns l);
            suggest = l: l.app;
          } (lib.filter (k: !(lib.hasInfix "." k)) keys) candidates
        )
      );
    in
    {
      unmatched = found.right;
      launcherApps = found.wrong;
    };

  # The names whose `apps` entries the passthru variants among `ps` hold
  # (anki-with-addons, a variant of a wrapper of anki: "anki"), for
  # unmatchedAppKeys: such an entry has an effect. Only for variants these
  # settings made (isOwnWrapper), unless `trusted` (the NixOS module's
  # look at Home Manager's wrappers, whose settings it cannot recompute:
  # a wrong claim there only hides a warning about an unused entry).
  variantOrigins =
    trusted: ps:
    lib.unique (
      lib.concatMap (
        p:
        let
          of = (p.flatnixVariant or null).of or [ ];
        in
        lib.optionals (
          lib.isDerivation p
          && (p.flatnixWrapped or false)
          && builtins.isList of
          && (trusted || isOwnWrapper p)
        ) (lib.filter builtins.isString of)
      ) ps
    );

  # The string entries of an `exclude` list that match no `lib.getName` of
  # `candidates` (originals), as unmatchedAppKeys. An entry for a package
  # that a value of `sources` refers to has an effect: it acknowledges the
  # raw store path (pkgsGuiOf), or wrapPackage left the package as it is.
  # So has one for an app that a launcher starts through flatnix. Of any
  # other launcher only the launcher itself can be excluded.
  unmatchedExcludes =
    excl: candidates: sources:
    let
      used = lib.genAttrs (map drvPname (
        lib.concatMap (s: (storeRefs s.value).drvs) (lib.attrValues sources)
      )) (_: true);
    in
    lib.filter (u: !(used ? ${u.key})) (
      unmatchedNames {
        matches = l: k: k == l.own || (k == l.app && l.usesFlatnix);
        suggest = l: if l.usesFlatnix then l.app else l.own;
      } (lib.unique (lib.filter lib.isString excl)) candidates
    );

  # Names among `candidates` (originals) that stay unwrapped only because
  # they say so (passthru.flatnixSkip), not listed in `exclude` and not
  # flatnix's own (security-tradeoffs.md 5.6). (`onlyListedApps`:
  # listedUnwrapped.)
  selfOptOuts =
    candidates:
    lib.optionals (!cfg.onlyListedApps) (
      lib.unique (
        map lib.getName (
          lib.filter (p: lib.isDerivation p && flatnixLib.isSelfOptOut reportCfg p) candidates
        )
      )
    );

  # Names among `candidates` (originals) that say they are a flatnix wrapper
  # (flatnixWrapped) that these settings did not make, not listed in
  # `exclude` or `extraPackagesToWrap`: the builder passes them through when
  # their files have the shape of a wrapper (security-tradeoffs.md 5.6).
  claimedWrappers =
    candidates:
    lib.unique (
      lib.filter listed (map lib.getName (lib.filter (flatnixLib.isClaimedWrapper wrapCfg) candidates))
    );

  # One package per app ID (docs/architecture.md 6.15), as far as evaluation
  # knows it: the GUI wrappers of `packages` (one installation's list) whose
  # app ID is set explicitly (`apps.<name>.appId`, a wrapPackage `appId`),
  # grouped by that ID, where more than one package has it. An ID whose
  # `apps.<appId>.enable` is false does not count (its groups pass through
  # unsandboxed). IDs resolved at build time (Flathub matches, aliases,
  # desktop IDs) are checked by the app index (modules/app-index.py), which
  # fails the build with the same message.
  # [ { appId; packages = [ { name; pname; path; } ]; } ]
  explicitAppIdClashes =
    packages:
    let
      idOf = p: p.flatnixSpec.appIdOverride or null;
    in
    clashes "appId" idOf outPathOf (
      lib.filter (p: ownsAppId p && idOf p != null && (apps.${idOf p} or { }).enable or true) packages
    );

  # One package per app ID (docs/architecture.md 6.15) for the IDs that only
  # the build resolves, as far as evaluation can tell: the GUI wrappers of
  # `packages` (one installation's list) whose originals have one package
  # name (lib.getName) but are different builds (store paths). One name
  # gives one app ID in practice (the same desktop files, the same Flathub
  # match), so the app index would fail the build on them after building
  # both; this says so before anything is built. The usual cause is a
  # `programs.<name>.enable` option that installs its own build (an
  # override with policies, plugins or scripts) next to the plain package
  # in the list. Only names that are probably graphical apps (likelyGui):
  # two builds of a tool that the builder leaves without a profile of its
  # own clash with nothing, and are left to the app index, like every
  # other ID resolved at build time. Packages with an explicit app ID are
  # explicitAppIdClashes' to report.
  # [ { pname; packages = [ { name; pname; path; } ]; } ]
  sameNameClashes =
    packages:
    let
      nameOf = p: lib.getName (originalOf p);
      # An app left unsandboxed by its app ID (`apps.<appId>.enable =
      # false`) passes through at build time and clashes with nothing:
      # skipped when the name's ID is known here (the curated aliases), or
      # when some app ID is disabled and this one is not known.
      disabledIds = lib.attrNames (
        lib.filterAttrs (k: e: lib.hasInfix "." k && !(e.enable or true)) apps
      );
      maybeDisabled =
        n:
        let
          id = broadAliases.${n} or broadAliases.${stripSuffixes n} or null;
        in
        if id == null then disabledIds != [ ] else builtins.elem id disabledIds;
    in
    clashes "pname" nameOf (p: outPathOf (originalOf p)) (
      lib.filter (
        p:
        ownsAppId p
        && (p.flatnixSpec.appIdOverride or null) == null
        && likelyGui (nameOf p)
        && !(maybeDisabled (nameOf p))
      ) packages
    );

  # The enabled `programs.<n>` options of a module system's `config`, for
  # package name `pname` (n is the name, or the name without -bin and the
  # like), with the store paths of the packages they install: `finalPackage`
  # where the option has one (the build it makes from `package`), else
  # `package`. `prefix` is put before `programs.<n>` in the messages
  # ("home-manager.users.alice." for a user's Home Manager inside NixOS).
  # Read from the options' names only, so any `programs.<n>` that installs
  # a package counts, not a list of programs.
  # [ { option; paths = [ path ]; } ]
  programsFor =
    {
      config,
      prefix ? "",
    }:
    pname:
    lib.concatMap
      (
        n:
        let
          c = (config.programs or { }).${n} or { };
          p = c.finalPackage or c.package or null;
        in
        tryAllOr [ ] (
          lib.optional (c.enable or false == true) {
            option = "${prefix}programs.${n}";
            # the original too: a `package` set to a flatnix wrapper
            paths = lib.optionals (lib.isDerivation p) [
              (outPathOf p)
              (outPathOf (originalOf p))
            ];
          }
        )
      )
      (
        lib.unique [
          pname
          (stripSuffixes pname)
        ]
      );

  # Names among `candidates` (originals) that stay unwrapped only because of
  # the built-in excludes, in categories Flathub normally sandboxes
  # (`onlyListedApps`: listedUnwrapped).
  builtinExcludedApps =
    candidates:
    if !cfg.useBuiltinExcludes || cfg.onlyListedApps then
      [ ]
    else
      lib.unique (
        lib.filter (
          n:
          excludesData ? ${n}
          && lib.any (c: lib.hasPrefix c excludesData.${n}) warnExcludeCategories
          && !(builtins.elem n quietExcludes)
          && !(builtins.elem n wrapCfg.exclude)
          && !(builtins.elem n forcedNames)
        ) (map lib.getName (lib.filter (p: lib.isDerivation p && !(isSkipped p)) candidates))
      );

  # FHS packages (lib/wrapPackage.nix isFhsPackage) of the hooked list
  # `packages` that run unsandboxed only because `fhs.enable` is false: their
  # wrapper's spec says `fhsEnv.disabled`, and the builder passes them through
  # (reason `fhs-disabled`). Packages in `exclude`, the built-in excludes,
  # `apps.<name>.enable = false` and flatnixSkip are never wrapped, so they
  # are not listed. Evaluation only reads attributes (no IFD).
  fhsDisabledApps =
    packages:
    lib.optionals (!(cfg.fhs.enable or true)) (
      lib.unique (
        map (p: lib.getName p.unwrapped) (
          lib.filter (p: isGuiWrapper p && (p.flatnixSpec.fhsEnv.disabled or false)) packages
        )
      )
    );
  # Wrapped multi-arch FHS packages (`fhsEnv.multiArch`, FHS mode on) of the
  # hooked list `packages` whose Spawn access is `none` only because nothing
  # set another: no `apps.<name>.spawn` under their pname or app ID (the
  # entry's `appId`, else the curated aliases) and `spawn.defaultAccess` is
  # `none` (docs/spawn.md 5.1). An explicit `apps.<name>.spawn`, `none`
  # included, acknowledges the app. Nothing while Spawn is unavailable: the
  # Spawn-off warning covers that (docs/spawn.md 2.4). Evaluation only reads
  # attributes (no IFD).
  fhsSpawnNoneApps =
    packages:
    let
      spawnSet = p: lib.any (e: (e.spawn or null) != null) (settingsOf p).entries;
    in
    lib.optionals ((cfg.spawn.defaultAccess or "none") == "none" && (cfg.spawn.available or true)) (
      lib.unique (
        map (p: lib.getName p.unwrapped) (
          lib.filter (
            p:
            isGuiWrapper p
            && (p.flatnixSpec.fhsEnv.multiArch or false)
            && !(p.flatnixSpec.fhsEnv.disabled or true)
            && !(spawnSet p.unwrapped)
          ) packages
        )
      )
    );
  # Wrapped packages (of the hooked list `packages`) that keep a broad
  # Flathub filesystem grant: [ "pname (appId): host home:ro" ].
  broadGrants =
    packages:
    lib.unique (
      lib.filter (x: x != null) (map (p: broadGrantsOf p.unwrapped) (lib.filter isGuiWrapper packages))
    );

  # Raw (unsandboxed) uses of GUI packages: programs started by store path
  # instead of through a sandbox wrapper (docs/security-tradeoffs.md 5.5).
  # `packages`: the hooked package lists. `sources`: label -> { value;
  # any ? false; }; with `any`, every reference to a package counts (unit
  # ExecStart, autostart entries), otherwise only a reference to a program
  # in its bin, sbin or libexec (runsFrom), with `onlyListedApps` also to its
  # launch files.
  #   sandboxed:    [ "label -> name" ] references to the original of a
  #                 package that is installed sandboxed and looks like a
  #                 GUI app (likelyGui). With `onlyListedApps` every wrapper
  #                 counts, whichever settings made it.
  #   notInstalled: [ "label -> name" ] references to a nixpkgs package that
  #                 is a GUI app by the curated data (knownGui), is not
  #                 excluded and is not installed at all (pkgsGuiOf)
  rawReferences =
    packages: sources:
    let
      isSandboxed =
        p:
        if cfg.onlyListedApps then
          p.flatnixWrapped or false && lib.isDerivation (p.unwrapped or null)
        else
          isGuiWrapper p && likelyGui (lib.getName p.unwrapped);
      originals = lib.listToAttrs (
        map (p: lib.nameValuePair (drvKey p.unwrapped) p.unwrapped) (lib.filter isSandboxed packages)
      );
      launchFiles = lib.optionals cfg.onlyListedApps [
        "share/applications"
        "etc/xdg/autostart"
        "share/dbus-1"
        "share/systemd"
        "lib/systemd"
      ];
      # every installed package (wrapped or not), as its original; a cli
      # wrapper has none
      installed = lib.genAttrs (map (p: drvKey (originalOf p)) (lib.filter lib.isDerivation packages)) (
        _: true
      );
      found =
        label: src:
        let
          r = storeRefs src.value;
          hit =
            p:
            (src.any or false)
            || runsFrom r.text (outPathsOf p)
            || lib.any (o: lib.any (d: lib.hasInfix "${o}/${d}" r.text) launchFiles) (outPathsOf p);
          line = p: "${label} -> ${lib.getName p}";
          sandboxed = lib.concatMap (
            d: lib.optional (originals ? ${d} && hit originals.${d}) (line originals.${d})
          ) r.drvs;
          notInstalled = lib.concatMap (
            d:
            let
              p = if originals ? ${d} then null else pkgsGuiOf d;
            in
            lib.optional (p != null && hit p && !(installed ? ${d})) (line p)
          ) r.drvs;
        in
        {
          sandboxed = lib.unique sandboxed;
          notInstalled = lib.unique notInstalled;
        };
      all = lib.mapAttrsToList found sources;
    in
    {
      sandboxed = lib.concatMap (x: x.sandboxed) all;
      notInstalled = lib.concatMap (x: x.notInstalled) all;
    };

  # `onlyListedApps`: the packages among `packages` that the configuration
  # built itself, as sources for rawReferences. The hooks leave them alone, so
  # a store path in them starts the plain app. They have no `version`: every
  # package of nixpkgs has one, and what it starts is its maintainer's choice.
  # An environment (symlinkJoin, buildEnv) counts in any case and with every
  # reference: it links the programs. An entry in `exclude` acknowledges a
  # package.
  launcherSources =
    packages:
    let
      isEnvironment = p: p ? drvAttrs.paths || p ? drvAttrs.chosenOutputs;
    in
    lib.optionalAttrs cfg.onlyListedApps (
      lib.mapAttrs
        (_: ps: {
          value = map (p: p.drvAttrs or null) ps;
          any = lib.any isEnvironment ps;
        })
        (
          lib.groupBy (p: "package ${p.name}") (
            lib.filter (
              p:
              lib.isDerivation p
              && !(p ? version && !(isEnvironment p) || p.flatnixWrapped or false)
              && flatnixLib.evalSkipReason wrapCfg p == null
            ) packages
          )
        )
    );

  # The packages `ps` of the other module, whose settings are the first
  # argument. Its default mode wraps every package, also man-db. Of those
  # wrappers only the apps count (likelyGui).
  packagesOf =
    {
      onlyListedApps ? false,
      ...
    }:
    lib.filter (p: onlyListedApps || !(p.flatnixWrapped or false) || likelyGui (lib.getName p));

  # `onlyListedApps`: the listed packages among `packages` that are plain all
  # the same. `skipped`: by the settings, [ "name (reason)" ]. `unhooked`: the
  # names of the others, whose list no hook wraps.
  listedUnwrapped =
    packages:
    let
      reason = flatnixLib.evalSkipReason wrapCfg;
      split = lib.partition (p: reason p == null) (
        lib.optionals cfg.onlyListedApps (lib.filter (p: listed (lib.getName p)) (ofKind false packages))
      );
    in
    {
      skipped = lib.unique (map (p: "${lib.getName p} (${reason p})") split.wrong);
      unhooked = lib.unique (map lib.getName split.right);
    };
  # `onlyListedApps`: the names of the packages that are installed sandboxed
  # and as a plain copy, one of both in `own`: a copy next to a wrapper made by
  # hand, or in a list with other settings (`other`: NixOS' for Home Manager).
  # listedUnwrapped names a plain copy in `own` that is listed.
  plainCopies =
    own: other:
    let
      names = wrapped: ps: map lib.getName (ofKind wrapped ps);
    in
    lib.optionals cfg.onlyListedApps (
      lib.unique (
        lib.intersectLists (names true own) (names false other)
        ++ lib.intersectLists (names true (own ++ other)) (lib.filter (n: !(listed n)) (names false own))
      )
    );
  # `onlyListedApps`: the app IDs among `keys` (of `apps`) that do not look
  # like the app ID of a listed package or a wrapper among `packages` (the
  # hooked lists). Such an entry lists nothing. `hints`: the installed
  # packages it may mean.
  # [ { key; hints = [names]; } ]
  unlistedAppIds =
    keys: packages:
    let
      plain = lib.replaceStrings [ "." "-" "_" ] [ "" "" "" ];
      fits =
        id: name:
        let
          n = lib.toLower (stripSuffixes name);
          parts = lib.splitString "." (lib.toLower id);
        in
        id == name
        || (apps.${name}.appId or null) == id
        || (broadAliases.${name} or null) == id
        # org.gnome.TextEditor -> gnome-text-editor, org.gnome.Loupe -> loupe
        || lib.any (k: plain (lib.concatStrings (lib.drop k parts)) == plain n) (
          lib.range 1 (lib.length parts - 1)
        )
        # com.spotify.Client -> spotify
        || builtins.elem n parts;
      split = lib.partition (p: p.flatnixWrapped or false || listed (lib.getName p)) (
        lib.filter lib.isDerivation packages
      );
      right = lib.unique (map lib.getName split.right);
      isUnlisted = k: lib.hasInfix "." k && listed k && !(lib.any (fits k) right);
    in
    lib.optionals cfg.onlyListedApps (
      map (key: {
        inherit key;
        hints = lib.filter (fits key) (lib.unique (map lib.getName split.wrong));
      }) (lib.filter isUnlisted keys)
    );
  # Configuration that the configuration writes for a sandboxed app where
  # the app does not read it (docs/security-tradeoffs.md 4.20): the app's
  # $XDG_CONFIG_HOME and $XDG_DATA_HOME are ~/.var/app/<appId>/config and
  # data, its persistent directories (Flathub's `--persist=.mozilla`) are
  # under ~/.var/app/<appId> too, and its /etc is the sandbox's own. Matched
  # by name only, never by a list of programs: a file whose first directory
  # below ~/.config, ~/.local/share, ~ (`.<name>`) or /etc is a name of a
  # wrapped app that looks graphical (likelyGui). The names of an app: its
  # `lib.getName` (also without -bin and the like), `meta.mainProgram`, the
  # last component of an app ID known at evaluation time
  # (org.chromium.Chromium -> chromium) and, for files of the home only, its
  # Flathub entry's persistent directories (.mozilla -> mozilla; .pki says
  # nothing about NixOS' /etc/pki). A file is left out when a grant
  # brings exactly it to where the app reads it: `xdg-config/<path>` or
  # `xdg-data/<path>` (Flatpak shows those in the app's own directories), a
  # `~/<path>` grant or an `extraBinds` source naming the file, and for /etc
  # an `extraBinds` source at or above it. A grant of a directory above a
  # home file does not count: the files Home Manager links lead into the
  # store, which the sandbox does not show. A launcher that fetches its app
  # counts as the app when it starts it in flatnix's wrapper (startedApp).
  #   packages: the hooked package lists
  #   homeFiles: [ path relative to the home ] (Home Manager: home.file targets)
  #   etcFiles: [ path relative to /etc ] (NixOS: environment.etc targets)
  #   configDir, dataDir: $XDG_CONFIG_HOME and $XDG_DATA_HOME relative to the
  #   home
  # -> [ { app; file; fix; } ], `file` as ~/<path> or /etc/<path>
  ignoredConfigFiles =
    {
      packages,
      homeFiles ? [ ],
      etcFiles ? [ ],
      configDir ? ".config",
      dataDir ? ".local/share",
    }:
    let
      lower = lib.toLower;
      comps = p: lib.filter (c: c != "" && c != ".") (lib.splitString "/" p);
      join = lib.concatStringsSep "/";
      under =
        dir: path:
        let
          d = comps dir;
          c = comps path;
        in
        builtins.length c > builtins.length d && lib.take (builtins.length d) c == d;
      below = dir: path: join (lib.drop (builtins.length (comps dir)) (comps path));
      stripMode = g: builtins.head (lib.splitString ":" g);
      info =
        p:
        let
          u = p.unwrapped;
          inherit (settingsOf u) name appId entries;
          db = if appId == null then null else broadDb.${appId} or null;
          dbContext =
            if db == null || lib.any (e: e.replacePermissions) entries then { } else db.context or { };
          persistent = dbContext.persistent or [ ];
          granted = map stripMode (
            lib.optionals (db != null && !(lib.any (e: e.replacePermissions) entries)) (entryFilesystems db)
            ++ map (lib.removePrefix "--filesystem=") (
              lib.filter (lib.hasPrefix "--filesystem=") (lib.concatMap (e: e.permissions) entries)
            )
          );
          binds = map (b: b.src) (lib.concatMap (e: e.extraBinds) entries);
        in
        {
          inherit binds;
          n = name;
          granted = lib.unique granted;
          names = lib.unique (
            map lower (
              lib.filter (x: x != null && x != "") [
                name
                (stripSuffixes name)
                (u.meta.mainProgram or null)
                (if appId == null then null else lib.last (lib.splitString "." appId))
              ]
            )
          );
          persistent = map (d: lower (lib.removePrefix "." d)) persistent;
        };
      wrapped = map info (
        lib.filter (p: isGuiWrapper p && likelyGui (lib.getName p.unwrapped)) (
          lib.concatMap startedApp packages
        )
      );
      first = p: lower (builtins.head (comps p ++ [ "" ]));
      homeHit =
        a: t:
        let
          named = c: builtins.elem c (a.names ++ a.persistent);
        in
        if under configDir t then
          named (first (below configDir t))
        else if under dataDir t then
          named (first (below dataDir t))
        else
          let
            c = first t;
          in
          lib.hasPrefix "." c && builtins.length (comps t) > 1 && named (lib.removePrefix "." c);
      homeCovered =
        a: t:
        let
          rel = join (comps t);
        in
        builtins.elem "~/${rel}" (a.granted ++ a.binds)
        || (under configDir t && builtins.elem "xdg-config/${below configDir t}" a.granted)
        || (under dataDir t && builtins.elem "xdg-data/${below dataDir t}" a.granted);
      homeFix =
        a: t:
        if under configDir t then
          ''apps.${a.n}.permissions = [ "--filesystem=xdg-config/${below configDir t}:ro" ];''
        else if under dataDir t then
          ''apps.${a.n}.permissions = [ "--filesystem=xdg-data/${below dataDir t}:ro" ];''
        else
          null;
      etcCovered =
        a: e:
        lib.any (
          b:
          let
            bc = comps b;
          in
          lib.hasPrefix "/" b && lib.take (builtins.length bc) (comps "etc/${e}") == bc
        ) a.binds;
      # Files that are not settings the app would read, left out:
      # - placeholders that only make Home Manager create their directory
      #   (`.keep`, `.gitkeep`: empty by convention);
      # - native-messaging host manifests (a `native-messaging-hosts` or
      #   `NativeMessagingHosts` directory, as desktop modules and
      #   `nativeMessagingHosts` options write them for browsers). Each
      #   names a host program for the browser to start; a sandboxed browser
      #   would start it inside its own sandbox, where a host program of the
      #   desktop (such as a browser connector that talks to the shell)
      #   does not work, so a grant of the file does not help (docs/faq.md,
      #   "Do browser extensions that talk to native programs work").
      notSettings =
        f:
        let
          c = comps f;
        in
        builtins.elem (lower (lib.last ([ "" ] ++ c))) [
          ".keep"
          ".gitkeep"
        ]
        || lib.any (x: builtins.replaceStrings [ "-" "_" ] [ "" "" ] (lower x) == "nativemessaginghosts") c;
      hits =
        what: hit: covered: fix: files:
        lib.concatMap (
          a:
          map (f: {
            app = a.n;
            file = what f;
            fix = fix a f;
          }) (lib.filter (f: !(notSettings f) && hit a f && !(covered a f)) files)
        ) wrapped;
    in
    # one line per app and file: a package listed twice (by a
    # `programs.<name>` option and in the list) is one app
    lib.unique (
      hits (t: "~/${join (comps t)}") homeHit homeCovered homeFix homeFiles
      ++
        hits (e: "/etc/${join (comps e)}")
          (a: e: builtins.length (comps e) > 1 && builtins.elem (first e) a.names)
          etcCovered
          (a: e: ''apps.${a.n}.extraBinds = [ { src = "/etc/${first e}"; mode = "ro"; } ];'')
          etcFiles
    );

  # The file sources of environment.etc and home.file entries: `text`, and
  # `source` or, for a derivation, the string `text` (pkgs.writeTextFile)
  # or `buildCommand` (pkgs.runCommand) it was built from. The file's own
  # store path is not a launch.
  fileValues =
    f:
    let
      src = f.source or null;
    in
    [ (f.text or null) ]
    ++ (
      if lib.isDerivation src then
        lib.filter builtins.isString [
          (src.text or null)
          (src.buildCommand or null)
        ]
      else
        [ src ]
    );
}
