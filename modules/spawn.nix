# SPDX-License-Identifier: GPL-3.0-or-later
#
# Spawn wiring shared by the NixOS and Home Manager modules (docs/spawn.md
# 2.2). flatpak-portal starts `$FLATPAK run …` with the caller instance's
# run-environ as its environment, so the configuration of flatnix-spawn
# cannot travel in the portal unit's environment: it is baked into a
# program in the store. That program is a compiled wrapper
# (makeBinaryWrapper, no shell: run-environ may carry BASH_ENV/ENV) that
# runs `flatnix-spawn --flatnix-config=<json> -- "$@"`.
{
  lib,
  pkgs,
  cfg, # security.flatnix
  realFlatpak, # absolute path or null
}:
let
  configJson = pkgs.writeText "flatnix-spawn-config.json" (
    builtins.toJSON {
      schemaVersion = 1;
      inherit realFlatpak;
      inherit (cfg.spawn) maxInstances;
    }
  );

  program =
    pkgs.runCommand "flatnix-spawn-program"
      {
        nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
        meta.mainProgram = "flatnix-spawn-program";
      }
      ''
        makeBinaryWrapper ${cfg.package}/bin/flatnix-spawn $out/bin/flatnix-spawn-program \
          --add-flags "--flatnix-config=${configJson} --"
      '';

  portalPackage = cfg.spawn.flatpakPortalPackage;
  unitName = "flatnix-flatpak-portal";

  portalVersionSafe =
    v: (lib.versionAtLeast v "1.18.6" && lib.versionOlder v "1.19") || lib.versionAtLeast v "1.19.4";
in
{
  inherit configJson program;

  # The value of FLATPAK for flatpak-portal.
  flatpakProgram = "${program}/bin/flatnix-spawn-program";

  # Mode A (the default): flatnix runs the portal itself, for flatnix apps.
  inherit unitName;
  execStart = "${portalPackage}/libexec/flatpak-portal";

  dbusService = pkgs.writeTextDir "share/dbus-1/services/org.freedesktop.portal.Flatpak.service" ''
    [D-BUS Service]
    Name=org.freedesktop.portal.Flatpak
    Exec=${portalPackage}/libexec/flatpak-portal
    SystemdService=${unitName}.service
  '';

  dbusServiceText = ''
    [D-BUS Service]
    Name=org.freedesktop.portal.Flatpak
    Exec=${portalPackage}/libexec/flatpak-portal
    SystemdService=${unitName}.service
  '';

  # Default mode next to a system Flatpak (docs/spawn.md 2.2, 2.4): both
  # would own org.freedesktop.portal.Flatpak, the name every Spawn client
  # (zypak, pressure-vessel, flatpak-spawn) hard-codes and xdg-dbus-proxy
  # cannot rename. Unless the user chose, flatnix gives way (D2a): its own
  # service is not installed, Flatpak is left untouched, and this warning
  # says what that costs and how to change it.
  # `why`: what was found (ends the first sentence); `enable`: the lines
  # (settings indented by two) that turn interception on, and what it does;
  # `affects`: what this costs where the warning is given, one string per
  # bullet (lines unindented). They say what flatnix does with Spawn off
  # here, nothing more: a change that makes wrapping depend on Spawn adds
  # its own bullet.
  offWarning =
    {
      why,
      enable,
      affects,
    }:
    let
      bullet = b: "  - " + lib.concatStringsSep "\n    " (lib.splitString "\n" b);
      bullets = lib.concatMapStringsSep "\n" bullet (
        affects
        ++ [
          ''
            Apps that do not use Spawn are unaffected; real Flatpak apps are
            untouched.''
        ]
      );
    in
    ''
      security.flatnix: Spawn for flatnix apps is OFF: ${why}
      Flatpak owns org.freedesktop.portal.Flatpak, the D-Bus name every Spawn
      client (zypak, Steam's pressure-vessel, flatpak-spawn) hard-codes, so
      flatnix's own Spawn service (flatnix-flatpak-portal) is not installed
      and Flatpak is left untouched. What this affects:
      ${bullets}
      To turn Spawn for flatnix apps on, set
      ${enable}
      To keep Spawn off and silence this warning, set
        security.flatnix.spawn.enable = false;
      See "Mode A next to a system Flatpak" in docs/spawn.md.
    '';

  # What Spawn off costs where it is decided when the configuration is
  # evaluated (NixOS): `spawn.available` is false, and the report marks
  # every app whose `apps.<name>.spawn` asks for Spawn.
  offAffectsEvaluated = [
    ''
      flatnix apps that start processes through Spawn (flatpak-spawn;
      `apps.<name>.spawn` or `spawn.defaultAccess` "sandbox"/"all") cannot:
      their Spawn calls fail. The flatnix report marks each app that sets
      `apps.<name>.spawn`.''
  ];

  # The same, decided only at activation (standalone Home Manager): the
  # configuration was built with Spawn on, and the host's portal answers
  # the Spawn calls of flatnix apps instead.
  offAffectsActivation = [
    ''
      flatnix apps that start processes through Spawn (flatpak-spawn;
      `apps.<name>.spawn` or `spawn.defaultAccess` "sandbox"/"all") reach
      the host's flatpak-portal instead, which does not know flatnix's
      runtime: their Spawn calls fail. Only activation can see the host's
      Flatpak, so `spawn.available` and home.flatnixReport still say "on".''
  ];

  # Chromium's own sandbox (docs/spawn.md 6.4): the automatic
  # chromiumSandbox values follow `spawn.available`. `auto`: which kinds
  # (`browsers`, `electron`) the configuration leaves automatic.
  offAffectsChromiumEvaluated =
    auto:
    lib.optional auto.browsers ''
      Chromium-family browsers are not wrapped (chromiumSandbox "unsandboxed-app"):
      they keep only Chromium's own sandbox and have your whole home and
      session. zypak, which keeps that sandbox inside flatnix, needs Spawn.
      The flatnix report marks each such browser. The detection reads names
      the package's programs contain, which any package can forge: set
      security.flatnix.chromiumSandbox.browsers = "disabled" to keep every
      detected browser wrapped.''
    ++ lib.optional auto.electron ''
      Electron apps run with Chromium's own sandbox off
      (chromiumSandbox "disabled", ELECTRON_DISABLE_SANDBOX=1): only the
      flatnix sandbox isolates their renderers. zypak needs Spawn. The
      flatnix report marks each such app.'';

  # The same, decided only at activation: apps in zypak mode were built for
  # Spawn, and stay wrapped. `requests`: the settings that resolve to zypak.
  # "disabled" comes first: it keeps the apps wrapped. "unsandboxed-app"
  # unwraps browsers on a signal the package controls (docs/spawn.md 6.4,
  # security-tradeoffs.md 3.4), and spawn.enable = false (the way to
  # silence this warning) makes automatic browsers "unsandboxed-app" on the
  # next build without an evaluation warning.
  offAffectsChromiumActivation =
    requests:
    lib.optional (requests != [ ]) ''
      Chromium-family browsers and Electron apps in zypak mode cannot start
      their sandboxed child processes (renderers) through zypak: they fail.
      Set to "zypak" here: ${lib.concatStringsSep ", " requests}. To run
      them without Spawn and keep them wrapped (Chromium's own sandbox off,
      the flatnix sandbox still isolates them), set
        security.flatnix.chromiumSandbox.browsers = "disabled";
        security.flatnix.chromiumSandbox.electron = "disabled";
      and the same for any apps.<name>.chromiumSandbox named here.
      "unsandboxed-app" for browsers instead leaves them unwrapped, with your
      whole home and session and only Chromium's own sandbox, and trusts
      names the package's programs contain, which any package can forge.
      With security.flatnix.spawn.enable = false, browsers left automatic
      become "unsandboxed-app" on the next build: set browsers = "disabled"
      with it.'';

  # `spawn.defaultAccess = "all"` (docs/spawn.md 5.1, security-tradeoffs.md
  # 3.3): relaunches for every app without its own `apps.<name>.spawn`. The
  # report marks only per-app `all`, so this warning is where the global
  # value shows. "sandbox" does not warn: sub-sandboxes are strictly
  # narrower than their caller. `report`: the option path of the report.
  defaultAccessWarnings =
    report:
    lib.optional (cfg.spawn.defaultAccess == "all") ''
      security.flatnix: `spawn.defaultAccess = "all"`: every app without its own
      `apps.<name>.spawn` may relaunch itself through Spawn, with a /usr and /app
      of its choosing and optionally inside its own pid namespace. A sub-process
      that confined itself (a renderer, a helper with its own seccomp filter)
      can then start an unconfined copy of the app. Grant Spawn per app instead:
      keep `spawn.defaultAccess = "none"` and set `apps.<name>.spawn = "all"`
      only for apps that relaunch themselves (Steam), or "sandbox" for apps
      that start sub-sandboxes. The `Spawn:` line of `${report}` shows the
      default access.
    '';

  # The same situation with `spawn.enable = true` set explicitly: the user
  # asked for flatnix's own service, which cannot coexist, so it is an error.
  conflictMessage = ''
    security.flatnix.spawn: spawn.enable = true is set explicitly, but
    services.flatpak.enable is on, so the system's flatpak-portal owns
    org.freedesktop.portal.Flatpak. flatnix's own Spawn service needs the
    same bus name (every Spawn client, e.g. zypak and Steam's
    pressure-vessel, hard-codes it), and a session bus has only one owner
    per name. Choose one:

      security.flatnix.spawn.interceptFlatpakPortal = true;
        The system's flatpak-portal starts flatnix-spawn (a drop-in on
        flatpak-portal.service). flatnix apps get Spawn; Spawn calls of real
        Flatpak apps are passed to the real flatpak with argv, environment
        and fds unchanged.

      security.flatnix.spawn.enable = false; (or remove the setting)
        Flatpak stays untouched; flatnix apps get no Spawn (no zypak, no
        flatpak-spawn --sandbox). Without the setting a warning says so.

    See "Mode A next to a system Flatpak" in docs/spawn.md.
  '';

  # Standalone Home Manager cannot see a host Flatpak at evaluation time.
  # Before writeBoundary, look in every session service directory other
  # than $XDG_DATA_HOME for an org.freedesktop.portal.Flatpak.service that
  # is not flatnix's own: ours (in $XDG_DATA_HOME, searched first) would
  # shadow it and refuse its real Flatpak apps. `explicit`: spawn.enable
  # was set by the user, and a host portal is then an error. Otherwise
  # `warning` is printed (@FOUND@ replaced by the file found) and
  # flatnixSpawnOff is set for `hostPortalRemove`.
  hostPortalCheck =
    { explicit, warning }:
    ''
      flatnixServiceDirs() {
        local conf d
        for conf in /etc/dbus-1/session.conf /usr/share/dbus-1/session.conf; do
          if [ -r "$conf" ]; then
            ${pkgs.gnugrep}/bin/grep -o '<servicedir>[^<]*' "$conf" | ${pkgs.gnused}/bin/sed 's|^<servicedir>||' || true
          fi
        done
        local IFS=:
        for d in ''${XDG_DATA_DIRS:-/usr/local/share:/usr/share} /usr/local/share /usr/share /run/current-system/sw/share; do
          if [ -n "$d" ]; then printf '%s/dbus-1/services\n' "$d"; fi
        done
      }
      flatnixForeignPortal=
      flatnixSpawnOff=
      while IFS= read -r dir; do
        f="$dir/org.freedesktop.portal.Flatpak.service"
        if [ -e "$f" ] && ! ${pkgs.gnugrep}/bin/grep -qx 'SystemdService=${unitName}.service' "$f"; then
          flatnixForeignPortal=$f
          break
        fi
      done < <(flatnixServiceDirs)
      if [ -n "$flatnixForeignPortal" ]; then
    ''
    + (
      if explicit then
        ''
            echo "security.flatnix.spawn: spawn.enable = true is set explicitly, but a host" >&2
            echo "Flatpak provides org.freedesktop.portal.Flatpak:" >&2
            echo "  $flatnixForeignPortal" >&2
            echo "  flatnix's own Spawn service would shadow it and refuse the Spawn calls of" >&2
            echo "  real Flatpak apps. Set one of:" >&2
            echo "    security.flatnix.spawn.interceptFlatpakPortal = true; plus spawn.realFlatpak" >&2
            echo "      (flatnix's portal then also serves real Flatpak apps, passing their calls" >&2
            echo "      to that flatpak unchanged)" >&2
            echo "    security.flatnix.spawn.enable = false; or remove the setting (no Spawn for" >&2
            echo "      flatnix apps; without the setting a warning says so)" >&2
            echo "  See \"Mode A next to a system Flatpak\" in docs/spawn.md." >&2
            exit 1
          fi
        ''
      else
        ''
            flatnixSpawnOff=1
            flatnixWarning=${lib.escapeShellArg warning}
            warnEcho "''${flatnixWarning//@FOUND@/"$flatnixForeignPortal"}"
          fi
        ''
    );

  # After linkGeneration, without an explicit spawn.enable: if a host portal
  # was found, take flatnix's service file (a Home Manager link) out of the
  # session service directory again, so the bus activates the host's
  # portal. The next activation links it again and repeats the check.
  # flatnix's portal may still be running from before the host Flatpak
  # appeared: it would keep the name and refuse the Spawn calls of real
  # Flatpak apps, so it is stopped (its ConditionPathExists keeps it from
  # being started again while the file is out).
  hostPortalRemove = serviceFile: ''
    if [ -n "''${flatnixSpawnOff:-}" ] && [ -L ${lib.escapeShellArg serviceFile} ] \
      && ${pkgs.gnugrep}/bin/grep -qx 'SystemdService=${unitName}.service' ${lib.escapeShellArg serviceFile}; then
      run rm $VERBOSE_ARG ${lib.escapeShellArg serviceFile}
    fi
    if [ -n "''${flatnixSpawnOff:-}" ] \
      && ${pkgs.systemd}/bin/systemctl --user is-active --quiet ${unitName}.service 2>/dev/null; then
      if ! run ${pkgs.systemd}/bin/systemctl --user stop ${unitName}.service; then
        warnEcho "security.flatnix: could not stop ${unitName}.service; run 'systemctl --user stop ${unitName}' once."
      fi
    fi
  '';

  # NixOS default mode (docs/spawn.md 2.2): a package installed without
  # services.flatpak.enable (environment.systemPackages, a user's packages)
  # can still bring its own org.freedesktop.portal.Flatpak.service, and the
  # bus would then pick one of the two. Checked when the system is built,
  # not evaluated: the module only looks at what the packages contain, by
  # file name and the generic D-Bus key, never at a program name. Any such
  # file whose SystemdService= is not flatnix's unit fails the build.
  portalConflictCheck =
    packages:
    pkgs.runCommand "flatnix-spawn-portal-conflict"
      {
        packages = map toString packages;
        __structuredAttrs = true;
      }
      ''
        for p in "''${packages[@]}"; do
          f="$p/share/dbus-1/services/org.freedesktop.portal.Flatpak.service"
          if [ -e "$f" ] && ! grep -qx 'SystemdService=${unitName}.service' "$f"; then
            echo "security.flatnix.spawn: a package of this system provides its own" >&2
            echo "org.freedesktop.portal.Flatpak D-Bus service without" >&2
            echo "services.flatpak.enable:" >&2
            echo "  $f" >&2
            echo "flatnix's own Spawn service (flatnix-flatpak-portal.service) needs the" >&2
            echo "same bus name, and which of the two the session bus would start is not" >&2
            echo "defined. Choose one:" >&2
            echo "  - remove that package (or its D-Bus service) from the system or user" >&2
            echo "    packages;" >&2
            echo "  - set services.flatpak.enable = true; plus" >&2
            echo "    security.flatnix.spawn.interceptFlatpakPortal = true; (the system's" >&2
            echo "    flatpak-portal then serves flatnix apps through flatnix-spawn);" >&2
            echo "  - set security.flatnix.spawn.enable = false; (no Spawn for flatnix apps)." >&2
            echo "See \"Wiring (modules)\" in docs/spawn.md." >&2
            exit 1
          fi
        done
        touch "$out"
      '';

  # Whether a flatpak-portal version may front flatnix-spawn: Spawn version
  # 6 (usr-fd, SHARE_PIDS; >= 1.12), the CVE-2021-21261 fix (env-fd) and
  # the CVE-2026-133845 fix (each fd handle of a Spawn call used once;
  # 1.18.6 (1.18.5 was not released), 1.19.4 and later). flatnix-spawn
  # passes every fd the portal gives it to the payload, so it relies on the
  # portal for that (docs/spawn.md 9.4).
  inherit portalVersionSafe;

  portalVersionOk = portalVersionSafe (lib.getVersion portalPackage);

  portalVersionMessage = v: ''
    security.flatnix.spawn: flatpak-portal ${v} is too old for Spawn. It needs
    flatpak >= 1.18.6 (1.19.x: >= 1.19.4), which fixes CVE-2026-133845: older
    portals let a sandboxed caller pass the portal's own fds (its session bus
    connection) to the spawned process, a sandbox escape.
  '';
}
