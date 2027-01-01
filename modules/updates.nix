# SPDX-License-Identifier: GPL-3.0-or-later
#
# The age of the Flathub database and the changes against a reviewed
# permission manifest, with their warnings and assertions (docs/updates.md).
# The modules find all of it in ./wrap.nix.
{
  lib,
  pkgs,
  cfg, # security.flatnix (NixOS or HM)
  # as in ./wrap.nix
  flatnixLib,
  broadDb,
}:
let
  # ---------------------------------------------------------------------
  # Updates and the Flathub DB (docs/updates.md). Pure evaluation has no
  # clock: the reference date is the date of the nixpkgs the packages come
  # from (the nixpkgs flake writes it into lib.trivial.versionSuffix,
  # ".YYYYMMDD.<rev>"), in a pure and an impure evaluation alike.

  # Days since 1970-01-01 of "YYYY-MM-DD..." or "YYYYMMDD" (days_from_civil,
  # http://howardhinnant.github.io/date_algorithms.html), or null.
  daysOf =
    s:
    let
      m = builtins.match "([0-9]{4})-?([0-9]{2})-?([0-9]{2}).*" s;
      int = i: lib.toIntBase10 (builtins.elemAt m i);
      y0 = int 0;
      mo = int 1;
      d = int 2;
      y = if mo <= 2 then y0 - 1 else y0;
      era = y / 400;
      yoe = y - era * 400;
      mp = if mo > 2 then mo - 3 else mo + 9;
      doy = (153 * mp + 2) / 5 + d - 1;
      doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    in
    if m == null then null else era * 146097 + doe - 719468;
  # "YYYY-MM-DD" of a day number (civil_from_days).
  dateOf =
    days:
    let
      z = days + 719468;
      era = z / 146097;
      doe = z - era * 146097;
      yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
      doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
      mp = (5 * doy + 2) / 153;
      d = doy - (153 * mp + 2) / 5 + 1;
      m = if mp < 10 then mp + 3 else mp - 9;
      y = yoe + era * 400 + (if m <= 2 then 1 else 0);
      pad = lib.fixedWidthNumber 2;
    in
    "${toString y}-${pad m}-${pad d}";
  # The module system's `lib` carries the flake's date (nixosSystem passes
  # nixpkgs.lib); `pkgs.lib` of a NixOS system does not ("pre-git"), that of
  # a Home Manager configuration does.
  nixpkgsDate = lib.findFirst (m: m != null) null (
    map (v: builtins.match "\\.([0-9]{8})\\..*" v) [
      lib.trivial.versionSuffix
      pkgs.lib.trivial.versionSuffix
    ]
  );
  nixpkgsDay = if nixpkgsDate == null then null else daysOf (builtins.head nixpkgsDate);
  dbMeta = cfg.database.meta' or { };
  dbGenerated = dbMeta.generated or null;
  # The age of the database against the nixpkgs date: the same in a pure
  # and an impure evaluation (no clock). The age against the current time
  # is `flatnix doctor`'s, at run time (launcher/src/doctor.rs).
  databaseAge =
    let
      ref =
        if nixpkgsDay != null then
          {
            day = nixpkgsDay;
            source = "the date of the nixpkgs you build with";
          }
        else
          null;
      genDay = if dbGenerated == null then null else daysOf dbGenerated;
      days = if ref == null || genDay == null then null else ref.day - genDay;
      maxDays = cfg.databaseMaxAgeDays;
    in
    {
      generated = dbGenerated;
      inherit days maxDays;
      reference = if ref == null then null else dateOf ref.day;
      referenceSource =
        if ref != null then
          ref.source
        else if dbGenerated == null then
          "the database has no generation date"
        else
          "a nixpkgs without a date in lib.trivial.versionSuffix";
      stale = days != null && maxDays != null && days > maxDays;
    };

  # permissionChanges.baseline (docs/updates.md 2): the Flathub permissions
  # a reviewed manifest recorded against the current database. The keys and
  # the archOverrides rule are those of launcher/src/permdiff.rs
  # (flathub_permissions), which writes the manifests.
  inherit (lib.importJSON ../lib/data/shared-lists.json) flathubKeys;
  flathubPermissions =
    e:
    let
      ov = (e.archOverrides or { }).${flatnixLib.flatpakArch} or { };
    in
    lib.filterAttrs (_: v: v != null) (
      # an override's null drops the key (`or` keeps a present null)
      lib.genAttrs flathubKeys (k: ov.${k} or e.${k} or null)
    );
  listDelta =
    key: old: new:
    map (x: "+${key}=${toString x}") (lib.subtractLists old new)
    ++ map (x: "-${key}=${toString x}") (lib.subtractLists new old);
  busDelta =
    what: old: new:
    lib.concatMap (
      n:
      let
        a = old.${n} or "none";
        b = new.${n} or "none";
      in
      lib.optional (a != b) "${what} ${n}: ${a} -> ${b}"
    ) (lib.unique (builtins.attrNames old ++ builtins.attrNames new));
  flathubDelta =
    old: new:
    let
      oc = old.context or { };
      nc = new.context or { };
    in
    lib.concatMap (k: listDelta k (oc.${k} or [ ]) (nc.${k} or [ ])) (
      lib.unique (builtins.attrNames oc ++ builtins.attrNames nc)
    )
    ++ busDelta "sessionBus" (old.sessionBus or { }) (new.sessionBus or { })
    ++ busDelta "systemBus" (old.systemBus or { }) (new.systemBus or { })
    ++ lib.optional ((old.usb or null) != (new.usb or null)) "usb changed"
    ++ lib.optional ((old.policy or null) != (new.policy or null)) "policy changed";
  baselineFile = cfg.permissionChanges.baseline;
  baselineManifest = if baselineFile == null then null else lib.importJSON baselineFile;
  baselineChanges =
    if baselineManifest == null then
      [ ]
    else if (baselineManifest.kind or null) != "flatnix-permissions" then
      [ "${toString baselineFile} is not a flatnix permissions manifest" ]
    else
      lib.filter (x: x != null) (
        lib.mapAttrsToList (
          key: a:
          let
            id = a.appId or key;
            e = broadDb.${id} or null;
            delta = flathubDelta a.flathub (flathubPermissions e);
            renamed = lib.optional (e != null && e ? eolRebase) "renamed on Flathub (${e.eolRebase})";
          in
          if (a.source or null) != "flathub" || !(a ? flathub) then
            null
          else if e == null then
            "${id}: no longer in the Flathub database"
          else if delta == [ ] && renamed == [ ] then
            null
          else
            "${id}: ${lib.concatStringsSep " " (delta ++ renamed)}"
        ) (baselineManifest.apps or { })
      );

  baselineMessage = manifestPath: ''
    security.flatnix: the Flathub permissions of these apps differ from
    `permissionChanges.baseline` (${toString baselineFile}):
      ${lib.concatStringsSep "\n  " baselineChanges}
    Review them (the activation output and `flatnix-permissions-diff` show
    the effective change of each sandbox), then refresh the baseline from
    ${manifestPath} of the new generation.
  '';
in
{
  inherit dbGenerated;
  # docs/updates.md 1: the database age (report and warning).
  inherit databaseAge;
  # docs/updates.md 2: [ "appId: change ..." ] against permissionChanges.baseline.
  inherit baselineChanges;
  # the date arithmetic (tests/flake-checks.nix eval-updates)
  inherit daysOf dateOf;
  # The warnings and assertions of both modules (docs/updates.md 1, 2).
  # `manifestPath`: where the generation's manifest is, for the messages.
  updateWarnings =
    manifestPath:
    let
      age = databaseAge;
    in
    lib.optional age.stale ''
      security.flatnix: the Flathub permission database was generated
      ${age.generated}, ${toString age.days} days before ${age.reference}
      (${age.referenceSource}). `databaseMaxAgeDays` is ${toString age.maxDays}.
      Its permissions may no longer match the apps you install (permissions
      Flathub added or removed since then are missing). Update the flatnix
      input (e.g. `nix flake update flatnix`) or refresh the database
      (db/README.md). `security.flatnix.databaseMaxAgeDays = null` turns
      this check off.
    ''
    ++ lib.optional (baselineChanges != [ ] && cfg.permissionChanges.baselineCheck == "warn") (
      baselineMessage manifestPath
    );
  updateAssertions = manifestPath: [
    {
      assertion = baselineChanges == [ ] || cfg.permissionChanges.baselineCheck != "error";
      message = baselineMessage manifestPath;
    }
  ];
}
