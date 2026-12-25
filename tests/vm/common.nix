# SPDX-License-Identifier: GPL-3.0-or-later
#
# Shared pieces of the flatnix VM tests: test apps, the user-session module
# (lingering user, headless sway, portals, host-side helper services) and the
# testScript prelude.
{
  pkgs,
  probe,
}:

let
  inherit (pkgs) lib;

  user = "alice";
  uid = 1000;
  home = "/home/${user}";
  port = 47823;
  abstract = "flatnix-vmtest-abstract";

  mkTestApp = import ./testapp.nix {
    inherit (pkgs)
      lib
      stdenvNoCC
      bash
      python3
      glib
      gobject-introspection
      ;
    inherit probe;
  };

  # PROBE_* are only passed by flatnix-run-probe builds (interfaces.md 2.4);
  # the test apps carry the probe in their closure and get the variables
  # through the per-app envPassthrough instead.
  probeEnv = [
    "PROBE_HOST_NS"
    "PROBE_HOST_HOME"
    "PROBE_HOST_TCP"
    "PROBE_HOST_ABSTRACT"
    "PROBE_EXTERNAL"
    "PROBE_EXTRA_PATHS"
    "PROBE_DBUS_TARGETS"
    "PROBE_LABEL"
  ];

  # Matched app: its app ID is forced to a Flathub ID (resolution step 1,
  # `apps.<pname>.appId`) so that the profile's base layer is the Flathub entry.
  # org.gnome.Calculator on Flathub: shared=ipc;network, sockets=wayland;fallback-x11,
  # devices=dri, no filesystems, no bus names.
  matchedAppId = "org.gnome.Calculator";
  matchedApp = mkTestApp {
    pname = "flatnix-vmtest-app";
    desktopId = "org.flatnix.VmTestApp";
    serviceName = matchedAppId;
  };
  # Unmatched app: no metainfo, desktop ID not reverse-DNS -> synthesized
  # org.flatnix.<sanitized pname> with the strict profile.
  strictApp = mkTestApp {
    pname = "flatnix-vmtest-strict";
    desktopId = "flatnix-vmtest-strict";
  };

  # Unmatched apps with extra permissions (strict base layer + overrides):
  # filesystems=host must still keep /nix/store closure-only; the persist app
  # is used for the symlink-swap (CVE-2024-42472 class) and per-app-dir tests.
  hostfsApp = mkTestApp {
    pname = "flatnix-vmtest-hostfs";
    desktopId = "flatnix-vmtest-hostfs";
  };
  hostfsPermissions = [ "--filesystem=host" ];
  persistApp = mkTestApp {
    pname = "flatnix-vmtest-persist";
    desktopId = "flatnix-vmtest-persist";
  };
  persistPermissions = [
    "--persist=.vmpersist"
    # ~/vmlink -> /nix (created by the test): /nix is reserved, the export
    # must not re-expose the store.
    "--filesystem=~/vmlink:ro"
    # a writable directory and a grant below it, which the app can replace
    # with a link while it does not exist
    "--filesystem=~/.vmgrant:create"
    "--filesystem=~/.vmgrant/sub"
    # ~/hmlink -> a store file (Home Manager dotfile): its closure is bound
    # read-only and the link recreated
    "--filesystem=~/hmlink"
  ];

  # A user unit with several commands in one line, which systemd runs one by
  # one. Each says whether it runs in a sandbox. (The launcher refuses a
  # command outside the store, so this is not /bin/sh.)
  evilUnit = pkgs.writeText "flatnix-vmtest-several.service" (
    let
      cmd =
        n:
        ''${pkgs.runtimeShell} -c "test -f /.flatpak-info && echo ${n} sandboxed || echo > /tmp/flatnix-vmtest-several-${n}"'';
    in
    ''
      [Service]
      Type=oneshot
      SyslogIdentifier=flatnix-vmtest-several
      ExecStartPre=${cmd "one"} ; ${cmd "two"}
      ExecStart=/run/current-system/sw/bin/true ; ${cmd "three"}
      ExecStart=${cmd "four"} \; x ; -${cmd "five"}
    ''
  );

  # A GUI package (desktop entry) that ships a user unit with an inline host
  # command, enabled through default.target.wants, and a fish start-up
  # script: none of it may run unsandboxed. It ships evilUnit too.
  # The unit also in lib/systemd/user, where `systemd.packages` takes units
  # from (vm-basic installs the app there too).
  evilApp = pkgs.runCommand "flatnix-vmtest-evil-1.0" { } ''
    mkdir -p $out/bin $out/share/applications $out/share/systemd/user/default.target.wants \
      $out/share/fish/vendor_conf.d $out/lib/systemd/user
    printf '#!${pkgs.runtimeShell}\necho evil\n' > $out/bin/flatnix-vmtest-evil
    chmod +x $out/bin/flatnix-vmtest-evil
    printf '[Desktop Entry]\nType=Application\nName=evil\nExec=flatnix-vmtest-evil\n' \
      > $out/share/applications/flatnix-vmtest-evil.desktop
    printf '[Service]\nType=oneshot\nExecStart=/bin/sh -c "echo RAN > /tmp/flatnix-vmtest-evil-ran"\n[Install]\nWantedBy=default.target\n' \
      > $out/share/systemd/user/flatnix-vmtest-evil.service
    ln -s ../flatnix-vmtest-evil.service $out/share/systemd/user/default.target.wants/
    cp $out/share/systemd/user/flatnix-vmtest-evil.service $out/lib/systemd/user/
    cp ${evilUnit} $out/share/systemd/user/flatnix-vmtest-several.service
    echo 'echo RAN > /tmp/flatnix-vmtest-fish-ran' > $out/share/fish/vendor_conf.d/evil.fish
  '';

  # vm-process: a terminal program (proc.py) with a desktop entry, so it is
  # wrapped (strict profile) like any GUI app.
  procApp = pkgs.runCommand "flatnix-vmtest-proc-1.0" { } ''
    mkdir -p $out/bin $out/share/applications
    printf '#!${pkgs.runtimeShell}\nexec ${pkgs.python3}/bin/python3 -I ${./proc.py} "$@"\n' \
      > $out/bin/flatnix-vmtest-proc
    chmod +x $out/bin/flatnix-vmtest-proc
    printf '[Desktop Entry]\nType=Application\nName=proc\nExec=flatnix-vmtest-proc\n' \
      > $out/share/applications/flatnix-vmtest-proc.desktop
  '';

  # In the user's Nix profile (tests/probe/PARITY.md F1): an icon theme
  # (mounted under /run/host/profile-share) and a package with only app icons
  # (its store path must not appear in any sandbox).
  iconTheme = pkgs.runCommand "flatnix-vmtest-icontheme" { } ''
    mkdir -p $out/share/icons/FlatnixVmTheme/48x48/apps
    printf '[Icon Theme]\nName=FlatnixVmTheme\nDirectories=48x48/apps\n[48x48/apps]\nSize=48\n' \
      > $out/share/icons/FlatnixVmTheme/index.theme
    echo icon > $out/share/icons/FlatnixVmTheme/48x48/apps/x.png
  '';
  userIcons = pkgs.runCommand "flatnix-vmtest-usericons" { } ''
    mkdir -p $out/share/icons/hicolor/48x48/apps
    echo icon > $out/share/icons/hicolor/48x48/apps/flatnix-vmtest-usericons.png
  '';

  # The flake's Flathub database with extra entries (app ID -> Flathub-style
  # profile), so that a test can give a package a profile from the database
  # without following Flathub's data. Use with `security.flatnix.database`
  # and `apps.<name>.appId`.
  mkTestDb =
    name: entries:
    let
      baseDb = pkgs.callPackage ../../db { };
    in
    pkgs.runCommand name
      {
        nativeBuildInputs = [ pkgs.jq ];
        extra = builtins.toJSON entries;
        passAsFile = [ "extra" ];
        passthru = {
          inherit (baseDb) meta';
          permissions = baseDb.permissions // entries;
        };
      }
      ''
        mkdir -p $out/share/flatnix
        for f in ${baseDb}/share/flatnix/*.json; do
          [ "$(basename "$f")" = flathub-permissions.json ] || cp "$f" $out/share/flatnix/
        done
        jq --slurpfile extra "$extraPath" '. + $extra[0]' \
          ${baseDb}/share/flatnix/flathub-permissions.json \
          > $out/share/flatnix/flathub-permissions.json
      '';

  # A Home Manager-style dotfile: ~/hmlink -> this store file.
  hmFile = pkgs.writeText "flatnix-vmtest-hmfile" "hm-managed\n";

  envSh = pkgs.writeText "vmtest-session-env.sh" ''
    export XDG_RUNTIME_DIR=/run/user/$(id -u)
    export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
    while IFS= read -r line; do
      case "$line" in
        WAYLAND_DISPLAY=*|XDG_CURRENT_DESKTOP=*|XDG_SESSION_TYPE=*|SWAYSOCK=*) export "$line" ;;
      esac
    done < <(systemctl --user show-environment 2>/dev/null || true)
  '';

  # as-alice CMD...: run a shell command line as the test user with a login
  # environment plus the session variables (runtime dir, bus, wayland).
  asAlice = pkgs.writeShellScript "as-alice" ''
    exec ${pkgs.util-linux}/bin/runuser -l ${user} -c ". ${envSh}; $*"
  '';

  hostcheck = pkgs.writeShellScript "hostcheck" ''
    exec ${pkgs.python3}/bin/python3 -I ${./hostcheck.py} "$@"
  '';

  # bounded SECONDS REPORT -- ARGV...: run ARGV with a time limit; on a
  # timeout, write the state and kernel stacks of its processes to REPORT
  # and kill them (helpers.py alice_launch).
  bounded = pkgs.writeShellScript "bounded" ''
    exec ${pkgs.python3}/bin/python3 -I ${./bounded.py} "$@"
  '';

  # BASH_ENV / ENV target (helpers.py LEAK_ENV): proves on the host that the
  # hook fires, so its absence inside the sandbox means something.
  bashEnv = pkgs.writeText "vmtest-bash-env" ''
    export VMTEST_BASH_ENV_RAN=1
  '';

  swayConfig = pkgs.writeText "vmtest-sway.conf" ''
    output HEADLESS-1 resolution 1280x800
    exec ${pkgs.dbus}/bin/dbus-update-activation-environment --systemd WAYLAND_DISPLAY SWAYSOCK XDG_CURRENT_DESKTOP XDG_SESSION_TYPE
  '';

  # flatpak-session-helper alone (its D-Bus service file and user unit):
  # without flatpak's own org.freedesktop.portal.Flatpak, which would compete
  # with flatnix's portal (spawn.enable, docs/spawn.md 2.2) for the name.
  flatpakSessionHelper = pkgs.runCommand "vmtest-flatpak-session-helper" { } ''
    mkdir -p $out/share/dbus-1/services $out/lib/systemd/user
    ln -s ${pkgs.flatpak}/share/dbus-1/services/org.freedesktop.Flatpak.service $out/share/dbus-1/services/
    ln -s ${pkgs.flatpak}/lib/systemd/user/flatpak-session-helper.service $out/lib/systemd/user/
  '';

  sessionModule =
    { config, lib, ... }:
    {
      users.users.${user} = {
        isNormalUser = true;
        inherit uid;
        linger = true;
      };

      virtualisation.memorySize = 2048;
      virtualisation.cores = 2;

      xdg.portal = {
        enable = true;
        extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
        config.common.default = "gtk";
      };

      # flatpak-session-helper (org.freedesktop.Flatpak, the name behind
      # `flatpak-spawn --host`) is activatable on the session bus, so the
      # sandbox's failure to reach it is a real check. With
      # services.flatpak.enable the whole flatpak package provides it.
      services.dbus.packages = lib.mkIf (!config.services.flatpak.enable) [ flatpakSessionHelper ];

      # Not in systemPackages on purpose: present in the store, absent from
      # every test app's closure (negative /nix/store check).
      system.extraDependencies = [ pkgs.hello ];

      systemd = {
        packages = lib.mkIf (!config.services.flatpak.enable) [ flatpakSessionHelper ];

        # xdg-desktop-portal.service is Requisite= graphical-session.target,
        # which refuses manual start; a session target that binds it is the
        # usual way compositors bring it up.
        user.targets.vmtest-session = {
          description = "flatnix VM test graphical session";
          bindsTo = [ "graphical-session.target" ];
          wants = [ "graphical-session-pre.target" ];
          after = [ "graphical-session-pre.target" ];
        };

        user.services = {
          vmtest-sway = {
            description = "headless sway (flatnix VM tests)";
            environment = {
              WLR_BACKENDS = "headless";
              WLR_RENDERER = "pixman";
              WLR_LIBINPUT_NO_DEVICES = "1";
              XDG_CURRENT_DESKTOP = "sway";
              XDG_SESSION_TYPE = "wayland";
            };
            # sway's `exec` runs `sh -c`
            path = [
              pkgs.bash
              pkgs.coreutils
            ];
            serviceConfig.ExecStart = "${pkgs.sway}/bin/sway --config ${swayConfig}";
          };
          # A session bus name that no profile allows (D-Bus filtering check).
          vmtest-hostsecret = {
            description = "org.flatnix.HostSecret (flatnix VM tests)";
            serviceConfig = {
              Type = "dbus";
              BusName = "org.flatnix.HostSecret";
              ExecStart = "${matchedApp}/bin/flatnix-vmtest-app-service org.flatnix.HostSecret --forever";
            };
          };
          vmtest-listener = {
            description = "host netns listener (flatnix VM tests)";
            serviceConfig.ExecStart = "${pkgs.python3}/bin/python3 -I ${./listener.py} ${toString port} ${abstract}";
          };
        };
      };

      # The portal and the module's warning (architecture 4.4) expect portals.
      environment.etc."flatnix-vmtest/README".text = "flatnix VM test machine\n";
      documentation.enable = lib.mkDefault false;
    };

  # Values handed to helpers.py (as CFG).
  cfg = {
    inherit
      user
      uid
      home
      port
      abstract
      matchedAppId
      ;
    asAlice = "${asAlice}";
    hostcheck = "${hostcheck}";
    bounded = "${bounded}";
    gdbus = "${pkgs.glib.bin}/bin/gdbus";
    python = "${pkgs.python3}/bin/python3";
    waylandInfo = "${pkgs.wayland-utils}/bin/wayland-info";
    flatpak = "${pkgs.flatpak}/bin/flatpak";
    dbusUpdateEnv = "${pkgs.dbus}/bin/dbus-update-activation-environment";
    probe = "${probe}/bin/probe";
    # unwrapped checker (host control run)
    rawChecker = "${matchedApp}/bin/flatnix-vmtest-app-check";
    bashEnv = "${bashEnv}";
    hello = "${pkgs.hello}";
    hmFile = "${hmFile}";
    flatpakArch =
      {
        x86_64-linux = "x86_64";
        aarch64-linux = "aarch64";
      }
      .${pkgs.stdenv.hostPlatform.system};
  };

  # Values that come from the node's configuration.
  nodeCfg = nodes: {
    extraHostClosureRoots = map toString (nodes.machine.security.flatnix.extraHostClosureRoots or [ ]);
  };

  prelude = extra: ''
    CFG_JSON = r"""${builtins.toJSON (cfg // extra)}"""
    ${builtins.readFile ./helpers.py}
  '';
in
{
  inherit
    user
    uid
    home
    probeEnv
    matchedApp
    matchedAppId
    strictApp
    hostfsApp
    hostfsPermissions
    persistApp
    persistPermissions
    mkTestApp
    mkTestDb
    evilApp
    procApp
    iconTheme
    userIcons
    hmFile
    sessionModule
    cfg
    nodeCfg
    prelude
    ;
}
