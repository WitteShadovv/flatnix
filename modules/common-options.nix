# SPDX-License-Identifier: GPL-3.0-or-later
#
# Option declarations shared by the NixOS and the Home Manager module
# (docs/interfaces.md section 5). Both modules mount the result under
# `security.flatnix`.
#
# Arguments:
#   lib, pkgs
#   variant  "nixos" | "home-manager"
#   osCfg    Home Manager inside NixOS only: `osConfig.security.flatnix`
#            (or null). Scalar options take their default from it. The
#            collection options (apps, exclude, extraPackagesToWrap) default
#            to empty and are merged with the NixOS values by the HM module.
{
  lib,
  pkgs,
  variant ? "nixos",
  osCfg ? null,
}:
let
  inherit (lib) mkOption types literalExpression;

  isNixOS = variant == "nixos";
  inherit' = osCfg != null;

  # Default that is inherited from the NixOS configuration when the HM module
  # runs inside NixOS (and the NixOS side imports flatnix).
  dflt =
    path: value: text:
    if inherit' then
      {
        default = lib.attrByPath path value osCfg;
        defaultText = literalExpression "osConfig.security.flatnix.${lib.concatStringsSep "." path}";
      }
    else
      {
        default = value;
      }
      // lib.optionalAttrs (text != null) { defaultText = literalExpression text; };

  # finish-args accepted for `apps.<name>.permissions` (interfaces.md 5.3).
  # The build-time parser is authoritative; this list only gives an early,
  # readable eval-time error.
  acceptedFinishArgs = [
    "share"
    "unshare"
    "socket"
    "nosocket"
    "socket-if"
    "device"
    "nodevice"
    "device-if"
    "allow"
    "disallow"
    "allow-if"
    "filesystem"
    "nofilesystem"
    "persist"
    "env"
    "unset-env"
    "own-name"
    "talk-name"
    "no-talk-name"
    "system-own-name"
    "system-talk-name"
    "system-no-talk-name"
    "a11y-own-name"
    "add-policy"
    "remove-policy"
    "usb"
    "nousb"
  ];

  finishArgType =
    types.addCheck types.str (
      s:
      let
        m = builtins.match "--([a-z0-9-]+)=(.+)" s;
      in
      m != null && builtins.elem (builtins.head m) acceptedFinishArgs
    )
    // {
      name = "flatnixFinishArg";
      description = "Flatpak finish-arg: one string `--<option>=<value>` (no space; <option> one of ${lib.concatStringsSep ", " acceptedFinishArgs})";
    };

  # Same as launcher/profile.schema.json $defs/appId and Flatpak's
  # flatpak_is_valid_name(): >= 3 elements, no element starts with a digit,
  # "-" only in the last element.
  appIdType = types.strMatching "[A-Za-z_][A-Za-z0-9_]*(\\.[A-Za-z_][A-Za-z0-9_]*)+\\.[A-Za-z_-][A-Za-z0-9_-]*";

  # Keys of apps.<n>.environment (schema propertyNames: ^[^=\0\n]+$).
  envKeyCheck = attrs: lib.all (k: builtins.match "[^=\n]+" k != null) (builtins.attrNames attrs);

  envNameType = types.strMatching "[A-Za-z_][A-Za-z0-9_]*";

  # ---------------------------------------------------------------------
  # extraBinds validation (architecture.md 6.11). Purely lexical: it cannot
  # see symlinks or an absolute spelling of $HOME / $XDG_RUNTIME_DIR, so the
  # launcher must repeat these checks on realpath(src) at launch (the rule
  # list is exported as `bindRules` for that purpose).

  # "/a/b", "~/a", "$XDG_RUNTIME_DIR/a" -> { base = "/" | "~" | "run"; comps = [ ... ]; }
  # or null when the path is malformed: empty, "." or ".." components,
  # "//", a trailing "/" (except on the bare prefix) or a newline.
  parseBindPath =
    s:
    let
      m = builtins.match "(/|~/|\\$XDG_RUNTIME_DIR/)([^\n]*)" s;
      prefix = builtins.head m;
      rest = builtins.elemAt m 1;
      comps = if rest == "" then [ ] else lib.splitString "/" rest;
      base =
        if prefix == "/" then
          "/"
        else if prefix == "~/" then
          "~"
        else
          "run";
      # /run/user/<n>/x and /var/run/... are the same places as
      # $XDG_RUNTIME_DIR/x and /run/...
      canon =
        if
          base == "/"
          && comps != [ ]
          && builtins.head comps == "var"
          && builtins.elemAt (comps ++ [ "" ]) 1 == "run"
        then
          lib.drop 1 comps
        else
          comps;
      isUserRun =
        base == "/"
        && builtins.length canon >= 3
        &&
          lib.take 2 canon == [
            "run"
            "user"
          ];
    in
    if m == null || lib.any (c: c == "" || c == "." || c == "..") comps then
      null
    else if isUserRun then
      {
        base = "run";
        comps = lib.drop 3 canon;
      }
    else
      {
        inherit base;
        comps = canon;
      };

  bindPathType = types.addCheck types.str (s: parseBindPath s != null) // {
    name = "flatnixBindPath";
    description = "absolute, `~/…` or `$XDG_RUNTIME_DIR/…` path without `.`, `..` or empty components";
  };

  # Runtime-dir entries that hold flatnix/Flatpak instance data, other apps'
  # data or raw sockets that the launcher only exposes filtered: binding them
  # in (or over) defeats the D-Bus / a11y proxies, the Wayland security
  # context, the document portal's per-app view or the portal's view of
  # /.flatpak-info.
  #   at-spi      raw accessibility bus (read / inject input in other apps)
  #   doc         the whole document store instead of doc/by-app/<appId>
  #   app         $XDG_RUNTIME_DIR/app/<other appId>
  #   wayland-*   raw compositor socket (matched as a prefix, see isRuntimeSecret)
  runtimeSecret = [
    ".flatpak"
    ".flatpak-helper"
    ".dbus-proxy"
    ".flatnix"
    "bus"
    "systemd"
    "at-spi"
    "doc"
    "app"
  ];
  isRuntimeSecret = c: builtins.elem c runtimeSecret || lib.hasPrefix "wayland-" c;

  # Absolute source paths that are refused (prefix match on components).
  #   /run/dbus        raw system bus
  #   /run/systemd     systemd's private/notify sockets
  #   /run/flatpak     Flatpak's own runtime state
  #   /proc            host processes
  #   /nix/var         the nix-daemon socket (root-equivalent for trusted users)
  #                    and the profiles / GC roots
  #   /tmp/.X11-unix   raw X11 sockets (bypasses `--nosocket=x11`)
  sysSecret = [
    [
      "run"
      "dbus"
    ]
    [
      "run"
      "systemd"
    ]
    [
      "run"
      "flatpak"
    ]
    [ "proc" ]
    [
      "nix"
      "var"
    ]
    [
      "tmp"
      ".X11-unix"
    ]
  ];

  under = prefix: comps: lib.take (builtins.length prefix) comps == prefix;

  # List of error strings for one extraBinds entry (dest already defaulted).
  bindErrors =
    b:
    let
      src = parseBindPath b.src;
      dst = parseBindPath (if b.dest == null then b.src else b.dest);
      sys = p: p.base == "/";
      run = p: p.base == "run";
      srcErr =
        lib.optional (sys src && src.comps == [ ]) "src `/` (the whole host) is not allowed"
        ++ lib.optional (
          src.base == "~" && src.comps == [ ]
        ) "src `~/` (the whole home) is not allowed; use `--filesystem=home`"
        ++ lib.optional (run src && src.comps == [ ]) "src is the whole runtime directory"
        ++ lib.optional (
          sys src
          && (
            src.comps == [ "run" ]
            ||
              src.comps == [
                "run"
                "user"
              ]
          )
        ) "src `/run` or `/run/user` is not allowed"
        ++ lib.optional (
          run src && src.comps != [ ] && isRuntimeSecret (builtins.head src.comps)
        ) "src under `$XDG_RUNTIME_DIR/${builtins.head src.comps}` is not allowed"
        ++ lib.concatMap (
          p:
          lib.optional (
            sys src && under p src.comps
          ) "src at or under `/${lib.concatStringsSep "/" p}` is not allowed"
        ) sysSecret
        ++ lib.optional (
          src.base == "~" && (src.comps == [ ".var" ] || under [ ".var" "app" ] src.comps)
        ) "src under `~/.var/app` (other apps' private data) is not allowed";
      dstErr =
        lib.optional (sys dst && dst.comps == [ ]) "dest `/` is not allowed"
        ++
          lib.concatMap
            (
              p:
              lib.optional (
                sys dst && under p dst.comps
              ) "dest at or under `/${lib.concatStringsSep "/" p}` is not allowed"
            )
            [
              [ ".flatpak-info" ]
              [ "proc" ]
              [
                "run"
                "flatpak"
              ]
              [
                "run"
                "host"
              ]
              [
                "run"
                "dbus"
              ]
            ]
        ++ lib.optional (
          sys dst
          && (
            dst.comps == [ "run" ]
            ||
              dst.comps == [
                "run"
                "user"
              ]
          )
        ) "dest `/run` or `/run/user` is not allowed"
        ++ lib.optional (run dst && dst.comps == [ ]) "dest is the whole runtime directory"
        ++ lib.optional (
          run dst && dst.comps != [ ] && isRuntimeSecret (builtins.head dst.comps)
        ) "dest under `$XDG_RUNTIME_DIR/${builtins.head dst.comps}` is not allowed"
        ++ lib.optional (
          sys dst && under [ "nix" "store" ] dst.comps && b.mode != "ro"
        ) "dest under `/nix/store` must be mode `ro`"
        ++ lib.optional (sys dst && dst.comps == [ "nix" ]) "dest `/nix` is not allowed";
      devErr = lib.optional (
        b.mode == "dev"
        && !(
          sys src
          && sys dst
          && builtins.length src.comps >= 2
          && builtins.length dst.comps >= 2
          && under [ "dev" ] src.comps
          && under [ "dev" ] dst.comps
        )
      ) "mode `dev` is only allowed when src and dest are both under `/dev/`";
    in
    if src == null || dst == null then [ "malformed path" ] else srcErr ++ dstErr ++ devErr;

  # "app <name>, extraBinds[<i>] (src -> dest): <error>" for every bad bind.
  appBindErrors =
    apps:
    lib.concatLists (
      lib.mapAttrsToList (
        name: a:
        lib.concatLists (
          lib.imap0 (
            i: b:
            map (
              e:
              "security.flatnix.apps.\"${name}\".extraBinds[${toString i}] (src = \"${b.src}\"${
                lib.optionalString (b.dest != null) ", dest = \"${b.dest}\""
              }, mode = ${b.mode}): ${e}"
            ) (bindErrors b)
          ) a.extraBinds
        )
      ) apps
    );

  # ---------------------------------------------------------------------
  # tools.* (setuid guard). Store paths cannot be setuid/setgid or carry
  # file capabilities, so the eval-time rule is: a lexically clean store
  # path (or null = flatnix default). A store symlink to a setuid wrapper
  # is still possible; the launcher must stat() the resolved binary.
  normalisePath =
    s:
    let
      parts = lib.filter (c: c != "" && c != ".") (lib.splitString "/" s);
      step =
        acc: c: if c == ".." then lib.take (lib.max 0 (builtins.length acc - 1)) acc else acc ++ [ c ];
    in
    "/" + lib.concatStringsSep "/" (builtins.foldl' step [ ] parts);

  toolErrors =
    tools:
    lib.concatMap
      (
        n:
        let
          v = tools.${n} or null;
          norm = normalisePath v;
        in
        lib.optional
          (
            v != null
            && !(
              lib.hasPrefix "/" v
              && lib.hasPrefix "${builtins.storeDir}/" norm
              && builtins.unsafeDiscardStringContext norm == builtins.unsafeDiscardStringContext v
            )
          )
          ''
            security.flatnix: `security.flatnix.tools.${n} = "${v}"` must be a plain
            /nix/store path (or unset). flatnix requires an unprivileged
            bubblewrap: it relies on `--unshare-user --disable-userns` (Flatpak
            invariant I4), which a setuid bwrap such as /run/wrappers/bin/bwrap
            breaks. Leave `tools.${n}` unset to use the flatnix default.
          ''
      )
      [
        "bwrap"
        "xdgDbusProxy"
      ];

  extraBindType = types.submodule {
    options = {
      src = mkOption {
        type = bindPathType;
        description = "Host path. Absolute, `~/…` (host `$HOME`) or `$XDG_RUNTIME_DIR/…`; expanded at launch.";
      };
      dest = mkOption {
        type = types.nullOr bindPathType;
        default = null;
        description = "Sandbox path (same expansion). `null` means the same as `src`.";
      };
      mode = mkOption {
        type = types.enum [
          "ro"
          "rw"
          "dev"
        ];
        default = "ro";
        description = "`ro` = `--ro-bind`, `rw` = `--bind`, `dev` = `--dev-bind`.";
      };
      optional = mkOption {
        type = types.bool;
        default = false;
        description = "Use the `--*-bind-try` variant: a missing `src` is skipped.";
      };
      create = mkOption {
        type = types.bool;
        default = false;
        description = "Create `src` (mode 0755, `mkdir -p`) before binding.";
      };
    };
  };

  appType = types.submodule (
    { name, ... }:
    {
      options = {
        appId = mkOption {
          type = types.nullOr (types.addCheck appIdType (s: builtins.stringLength s <= 255));
          default = null;
          example = "org.mozilla.firefox";
          description = ''
            Force the app ID (resolution step 1). Only meaningful when the
            attribute name `${name}` is a package name (`lib.getName`). The
            ID is used for `~/.var/app/<id>`, `/.flatpak-info` and portal
            permissions, and its Flathub permissions are used if it is in the
            database (otherwise the strict profile).
          '';
        };
        enable = mkOption {
          type = types.bool;
          default = true;
          description = ''
            `false` disables sandboxing for this entry: a package name key
            makes the package pass through unwrapped at evaluation time, an
            app ID key makes the matching group pass through at build time.
          '';
        };
        permissions = mkOption {
          type = types.listOf finishArgType;
          default = [ ];
          example = [
            "--filesystem=xdg-download"
            "--talk-name=org.freedesktop.secrets"
            "--nosocket=x11"
          ];
          description = ''
            Flatpak finish-args in `flatpak override` syntax, applied in
            order on top of the Flathub (or strict) permissions and the
            curated nixpkgs fixes. Accepted options (each as
            `--<option>=<value>`): ${lib.concatMapStringsSep ", " (o: "`${o}`") acceptedFinishArgs}.
            Anything else (also `--env-fd`, `--usb-list-file`,
            `--require-version`) is rejected at evaluation time; invalid
            values and refused filesystems are a build error naming the app.
          '';
        };
        replacePermissions = mkOption {
          type = types.bool;
          default = false;
          description = "Start from an empty context instead of the Flathub entry or the strict profile.";
        };
        extraBinds = mkOption {
          type = types.listOf extraBindType;
          default = [ ];
          example = literalExpression ''[ { src = "/run/media"; mode = "ro"; optional = true; } ]'';
          description = ''
            Extra bind mounts (flatnix extension; not representable in Flatpak
            metadata and not written to `/.flatpak-info`). Prefer
            `--filesystem=` permissions, which portals understand.
          '';
        };
        environment = mkOption {
          type = types.addCheck (types.attrsOf (types.nullOr types.str)) envKeyCheck // {
            description = "attribute set of (null or string) whose names contain no `=` or newline";
          };
          default = { };
          example = {
            MOZ_ENABLE_WAYLAND = "1";
            GTK_THEME = null;
          };
          description = ''
            Environment variables set in the sandbox, like `--env=K=V`.
            `null` unsets the variable (`--unset-env=K`). These values are
            not filtered. Electron apps get `ELECTRON_DISABLE_SANDBOX = "1"`
            from flatnix, because Chromium's own sandbox cannot start inside
            flatnix (no user namespaces, no setuid helper, no Spawn portal);
            their renderers are then isolated only by the flatnix sandbox.
            Setting it to `null` here removes it again, and the app then
            fails to start. Chromium-family browsers get `--no-sandbox` on
            their command line instead, which has no option.
          '';
        };
        envPassthrough = mkOption {
          type = types.listOf envNameType;
          default = [ ];
          example = [ "MOZ_LOG" ];
          description = "Host environment variables copied into the sandbox in addition to the built-in allowlist.";
        };
        spawn = mkOption {
          type = types.nullOr spawnAccessType;
          default = null;
          description = ''
            Which `org.freedesktop.portal.Flatpak` Spawn requests this app may
            make (profile `options.spawn`, docs/spawn.md 5.1): `none`,
            `sandbox` (sub-sandboxes only, e.g. zypak) or `all`. `null` uses
            `security.flatnix.spawn.defaultAccess`.
          '';
        };
      };
    }
  );

  spawnAccessType = types.enum [
    "none"
    "sandbox"
    "all"
  ];

  pkgOpt =
    attr: path: text: desc:
    mkOption (
      {
        type = types.package;
        description = desc;
      }
      // (
        if inherit' then
          {
            default = osCfg.${attr};
            defaultText = literalExpression "osConfig.security.flatnix.${attr}";
          }
        else
          {
            default = pkgs.callPackage path { };
            defaultText = literalExpression text;
          }
      )
    );
in
{
  inherit
    acceptedFinishArgs
    bindErrors
    appBindErrors
    toolErrors
    ;

  # Read-only options that the modules declare next to `options` (kept here
  # so that modules/options-doc.nix renders them too). `wrap` is the wrap
  # function; `report` the report derivation (Home Manager only).
  wrapPackageOption =
    wrap:
    mkOption {
      type = types.functionTo types.raw;
      readOnly = true;
      default = wrap;
      defaultText = literalExpression "<flatnix wrap function configured by these options>";
      description =
        if isNixOS then
          ''
            The wrap function used by the `apply` hooks (read-only), for
            packages that reach the system through other options, e.g.
            `services.foo.package = config.security.flatnix.wrapPackage pkgs.foo;`.
            It is the identity for non-derivations and for packages that are
            already wrapped, skipped or excluded. It wraps even when `enable`
            is false.
          ''
        else
          ''
            The wrap function used by the `home.packages` hook (read-only), for
            packages installed through other options, e.g.
            `services.flameshot.package = config.security.flatnix.wrapPackage pkgs.flameshot;`.
          '';
    };
  hmReportOption =
    report:
    mkOption {
      type = types.package;
      readOnly = true;
      default = report;
      defaultText = literalExpression "<report derivation>";
      description = ''
        Read-only: a derivation with `report.json` and `report.txt` listing
        every candidate package of `home.packages`, its decision, reason, app
        ID, match method and source, and (`broadGrants`) the wrapped apps that
        keep a home/host filesystem grant of their Flathub entry. Build it with
        `nix build .#homeConfigurations.<user>.config.home.flatnixReport`
        (standalone) or `nix build .#nixosConfigurations.<host>.config.home-manager.users.<user>.home.flatnixReport`
        (inside NixOS, where `system.build.flatnixReport` appends it as a
        section of its own). Lines marked `CHECK` need a look, among them
        unknown apps on the strict profile, and Electron apps and
        Chromium-family browsers that run with Chromium's own sandbox
        disabled. Desktop components and launcher entries that stay
        unsandboxed are listed in sections of their own, with the evidence.
      '';
    };

  # Machine-readable form of the extraBinds refusal rules, for the launcher's
  # realpath() re-check (see the comment above parseBindPath).
  bindRules = {
    inherit runtimeSecret sysSecret;
    runtimeSecretPrefixes = [ "wayland-" ];
    homeSecret = [
      [ ".var" ]
      [
        ".var"
        "app"
      ]
    ];
  };

  options = {
    enable = mkOption (
      {
        type = types.bool;
        description = ''
          Whether to run every graphical application installed through
          ${
            if isNixOS then
              "`environment.systemPackages` and `users.users.<name>.packages`"
            else
              "`home.packages`"
          } in a Flatpak-equivalent bubblewrap sandbox. Packages are wrapped,
          not rebuilt.
        '';
      }
      // dflt [ "enable" ] false null
    );

    package =
      pkgOpt "package" ../launcher/package.nix "flatnix.packages.\${system}.flatnix-run"
        "flatnix launcher package (provides `bin/flatnix-run`).";

    database =
      pkgOpt "database" ../db "flatnix.packages.\${system}.flathub-db"
        "Flathub permission database (see `db/README.md`).";

    seccompFilters = mkOption (
      {
        type = types.package;
        description = "Pre-generated seccomp BPF filters (the 16 Flatpak variants).";
      }
      // (
        if inherit' then
          {
            default = osCfg.seccompFilters;
            defaultText = literalExpression "osConfig.security.flatnix.seccompFilters";
          }
        else
          {
            default = pkgs.callPackage ../seccomp/filters.nix { };
            defaultText = literalExpression "flatnix.packages.\${system}.seccomp-filters";
          }
      )
    );

    defaultPolicy = mkOption (
      {
        type = types.enum [
          "strict"
          "unsandboxed"
        ];
        description = ''
          What to do with a graphical app that has no Flathub entry and no
          override: `strict` sandboxes it with the strict default profile
          (`shared=ipc`, `sockets=wayland;fallback-x11`, `devices=dri`, file
          access only through portals); `unsandboxed` leaves it unwrapped.
          The report marks every app on the strict profile this way with a
          `CHECK` line, until an `apps.<name>` entry grants what it needs.
        '';
      }
      // dflt [ "defaultPolicy" ] "strict" null
    );

    desktopComponents = mkOption (
      {
        type = types.enum [
          "unsandboxed"
          "report-only"
        ];
        description = ''
          What to do with a desktop component: a package that is part of
          the session itself (bar, shell, launcher, notification daemon,
          lock screen, display tool, ...) and cannot work in a
          Flatpak-equivalent sandbox. It is detected from generic signals,
          never from program names (docs/architecture.md 5.1.1): its
          programs (and the wrapper chains and libraries of its own) carry
          the client code of privileged Wayland protocols of at least two
          kinds (layer shell, session lock, window management, screen
          capture, output control, input injection; a library of another
          package counts for one kind at most, so apps that link a toolkit
          library such as gtk-layer-shell are not taken for components), it
          ships a systemd user unit bound to `graphical-session.target`
          (other than the activation unit of one of its own D-Bus names), or
          a D-Bus service for `org.freedesktop.Notifications`,
          `org.kde.StatusNotifierWatcher`, `org.freedesktop.ScreenSaver`,
          `org.a11y.Bus` or `org.freedesktop.impl.portal.*`. `unsandboxed`
          leaves it unwrapped; `report-only` sandboxes it anyway. Either way
          the report lists it with the evidence. The signals are declared by
          the package: a malicious package could use them to stay
          unsandboxed (as it could ship a session file to be taken for a
          system component), so check the report's list.
        '';
      }
      // dflt [ "desktopComponents" ] "unsandboxed" null
    );

    userLaunchers = mkOption {
      type = types.listOf types.package;
      default = [ ];
      example = literalExpression ''
        [
          (pkgs.makeDesktopItem {
            name = "notes";
            desktopName = "Notes";
            exec = "''${pkgs.writeShellScript "notes" "..."}";
          })
        ]
      '';
      description = ''
        Launcher packages (nothing but desktop entries) that this
        configuration wrote, compared by store path. Their entries are
        trusted like the configuration itself (docs/architecture.md 5.1.2):
        one that starts an app's program takes that app's identity and
        permissions whatever its arguments and actions, one that starts a
        script or small helper without an app identity, or a program from
        `PATH`, stays unsandboxed. Without this, a launcher entry gets an
        app's identity only if every command it runs is one of that app's
        own entries' commands, and is otherwise sandboxed as an unknown app.
        ${
          if isNixOS then
            "Home Manager's `xdg.desktopEntries` are recognised without this (in the Home Manager module), by name and by the entry saying what is configured (its commands, name, icon)."
          else
            "`xdg.desktopEntries` are recognised without this, by name and by the entry saying what is configured (its commands, name, icon)."
        } They must also be installed.
      '';
    };

    apps = mkOption {
      type = types.attrsOf appType;
      default = { };
      example = literalExpression ''
        {
          # keyed by package name (evaluation time)
          firefox.permissions = [ "--filesystem=xdg-download" ];
          gimp.enable = false;
          # keyed by app ID (build time)
          "org.gnome.TextEditor".permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ];
        }
      '';
      description = ''
        Per-app overrides. The key is either a package name (`lib.getName`,
        matched at evaluation time) or an app ID (contains a dot, matched at
        build time after app ID resolution). If both match, the package name
        entry is applied last. Changing an app ID keyed entry rebuilds every
        wrapper (they are tiny).
        ${lib.optionalString (!isNixOS)
          "Inside NixOS these are merged over `osConfig.security.flatnix.apps` (the Home Manager entry replaces a NixOS entry of the same key)."
        }
      '';
    };

    warnBroadGrants = mkOption (
      {
        type = types.bool;
        description = ''
          Emit one informational warning listing the wrapped apps that keep a
          `filesystems=home`, `host`, `host-os` or `host-root` grant of their
          Flathub entry (about a quarter of Flathub uses one; Flatpak grants
          the same). Narrow one with e.g.
          `apps.<name>.permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ];`.
          The warning only knows app IDs that are fixed at evaluation time
          (`apps.<name>.appId` or a curated alias in `lib/data/aliases.json`);
          the `broadGrants` section of
          ${if isNixOS then "`system.build.flatnixReport`" else "`home.flatnixReport`"}
          (`report.json`, `report.txt`) lists every app after app ID
          resolution.
        '';
      }
      // dflt [ "warnBroadGrants" ] false null
    );

    exclude = mkOption {
      type = types.listOf (types.either types.str types.package);
      default = [ ];
      example = literalExpression ''[ "kitty" pkgs.thunderbird ]'';
      description = ''
        Never wrap these. Strings are package names; packages are compared by
        `lib.getName`.
        ${lib.optionalString (!isNixOS) "Inside NixOS the NixOS list is appended."}
      '';
    };

    useBuiltinExcludes = mkOption (
      {
        type = types.bool;
        description = ''
          Apply the curated exclude list `lib/data/excludes.json`. Excluded
          packages run **unsandboxed**, including many apps that Flathub
          ships sandboxed. Categories: terminal emulators; desktop shells,
          panels, notification daemons and portal backends; application
          launchers; file managers; editors and IDEs (VS Code and forks, the
          JetBrains IDEs, Sublime Text, Zed, Emacs, gVim, …); FHS / game
          launchers that nest their own bubblewrap (Steam, Lutris, Heroic,
          Bottles, itch, …); system administration tools (virt-manager,
          GNOME Boxes, Seahorse, GNOME Logs, GParted, OpenRGB, Solaar,
          pavucontrol-qt, …); input methods; screen lockers; desktop
          appearance tools; Nix and Flatpak tooling. flatnix warns
          about installed editors, game launchers and administration tools
          excluded this way; list them in `exclude` to acknowledge, or in
          `extraPackagesToWrap` to sandbox them anyway.
        '';
      }
      // dflt [ "useBuiltinExcludes" ] true null
    );

    extraPackagesToWrap = mkOption {
      type = types.listOf types.package;
      default = [ ];
      description = ''
        Force-wrap these packages, ignoring the no-GUI and system-component
        heuristics and the built-in excludes (but not `exclude`). They are
        also installed (added to ${if isNixOS then "`environment.systemPackages`" else "`home.packages`"}).
      '';
    };

    hardening.readOnlyRoot = mkOption (
      {
        type = types.bool;
        description = ''
          Add `--remount-ro /` (and mount `$HOME` as a tmpfs so it stays
          writable). Stricter than Flatpak.
        '';
      }
      // dflt [ "hardening" "readOnlyRoot" ] true null
    );

    wayland.securityContext = mkOption (
      {
        type = types.enum [
          "auto"
          "require"
          "off"
        ];
        description = ''
          Wayland security-context-v1 (engine `org.flatpak`): `auto` uses it
          when the compositor supports it, else binds the raw socket (as
          Flatpak does); `require` refuses to start without it; `off` always
          binds the raw socket.
        '';
      }
      // dflt [ "wayland" "securityContext" ] "auto" null
    );

    systemdScope = mkOption (
      {
        type = types.bool;
        description = "Move each app into a transient `app-flatnix-<appId>-<id>.scope` (skipped inside a `.service`).";
      }
      // dflt [ "systemdScope" ] true null
    );

    documentPortal = mkOption (
      {
        type = types.bool;
        description = "Expose the document portal (`$XDG_RUNTIME_DIR/doc/by-app/<appId>`) and forward files given on the command line.";
      }
      // dflt [ "documentPortal" ] true null
    );

    a11yBus = mkOption (
      {
        type = types.bool;
        description = "Proxy the accessibility bus into the sandbox (`false` gives Flatpak's `no-a11y-bus`).";
      }
      // dflt [ "a11yBus" ] true null
    );

    runtimeOverrides = mkOption (
      {
        type = types.bool;
        description = ''
          Experimental (docs/roadmap-v2.md section 5): at every launch, merge
          `/etc/flatnix/overrides/{global,<appId>}` and
          `$XDG_DATA_HOME/flatnix/overrides/{global,<appId>}` (the
          `flatpak override` keyfile format) over the profile's permissions.
          The files can grant as well as restrict. The user directory is
          hidden from every sandbox whether or not this is enabled.
        '';
      }
      // dflt [ "runtimeOverrides" ] false null
    );

    spawn = {
      enable = mkOption (
        {
          type = types.bool;
          description = ''
            Spawn support for flatnix apps (`org.freedesktop.portal.Flatpak`:
            sub-sandboxes, `flatpak-spawn --sandbox`, zypak; docs/spawn.md
            2.2). flatnix runs its own copy of flatpak-portal
            (`flatnix-flatpak-portal.service`, owning
            `org.freedesktop.portal.Flatpak`) with `FLATPAK` set to
            `flatnix-spawn`; Spawn calls from anything that is not a flatnix
            instance are refused. Which apps may call Spawn is
            `spawn.defaultAccess` / `apps.<name>.spawn`.

            There is only one owner of that bus name per session, and every
            Spawn client hard-codes it. ${
              if isNixOS then
                ''
                  With `services.flatpak.enable` the system's flatpak-portal
                  owns it. Unless you choose, flatnix gives way: its own
                  service is not installed, Flatpak is untouched, Spawn for
                  flatnix apps is off (`spawn.available = false`) and a
                  warning says what that affects (docs/spawn.md 2.4). Set
                  `spawn.interceptFlatpakPortal = true` to get Spawn through
                  the system's portal, or `spawn.enable = false` to silence
                  the warning. Setting this to `true` explicitly next to
                  `services.flatpak.enable` without `interceptFlatpakPortal`
                  is an evaluation error.''
              else
                ''
                  Standalone, activation looks for another
                  `org.freedesktop.portal.Flatpak.service` (a host Flatpak).
                  If it finds one, flatnix gives way: its D-Bus service file
                  is removed again, Flatpak is untouched, Spawn for flatnix
                  apps is off and activation prints a warning that says what
                  that affects (docs/spawn.md 2.4). Set
                  `spawn.interceptFlatpakPortal = true` (plus
                  `spawn.realFlatpak`) to get Spawn anyway, or
                  `spawn.enable = false` to silence the warning. Setting this
                  to `true` explicitly makes a host portal an activation
                  error instead.''
            }
          '';
        }
        // dflt [ "spawn" "enable" ] true null
      );
      interceptFlatpakPortal = mkOption (
        {
          type = types.bool;
          description = ''
            Opt-in: route the Spawn calls of the real Flatpak's portal through
            `flatnix-spawn`, so that flatnix apps get Spawn while a Flatpak
            installation owns `org.freedesktop.portal.Flatpak`.
            flatnix-spawn starts sub-sandboxes for flatnix callers and
            `execv`s `spawn.realFlatpak` with argv, environment and fds
            unchanged for every other caller (real Flatpak apps), so a bug
            in flatnix-spawn's caller check would affect them.
            ${
              if isNixOS then
                ''
                  Needs `services.flatpak.enable`; adds a drop-in with
                  `FLATPAK=<flatnix-spawn>` to the user unit
                  `flatpak-portal.service`. Run `systemctl --user restart
                  flatpak-portal` once after switching. Without
                  `services.flatpak.enable` it is ignored with a warning and
                  flatnix runs its own portal for flatnix apps.''
              else
                ''
                  Needs `spawn.realFlatpak` (without it, it is ignored with a
                  warning); flatnix's own portal unit then also serves real
                  Flatpak apps (its D-Bus service file in `$XDG_DATA_HOME`
                  shadows the host's).''
            }
          '';
        }
        // dflt [ "spawn" "interceptFlatpakPortal" ] false null
      );
      defaultAccess = mkOption (
        {
          type = spawnAccessType;
          description = ''
            Profile `options.spawn` for apps without `apps.<name>.spawn`:
            `none` (default: Spawn requests exit 125), `sandbox` or `all`
            (Flatpak parity).
          '';
        }
        // dflt [ "spawn" "defaultAccess" ] "none" null
      );
      maxInstances = mkOption (
        {
          type = types.ints.positive;
          description = "Live sub-instances per top-level app instance.";
        }
        // dflt [ "spawn" "maxInstances" ] 256 null
      );
      flatpakPortalPackage = mkOption (
        {
          type = types.package;
          description = "Provides `libexec/flatpak-portal` for flatnix's own portal unit (`flatnix-flatpak-portal.service`; not used with `interceptFlatpakPortal` on NixOS).";
        }
        // dflt [ "spawn" "flatpakPortalPackage" ] pkgs.flatpak "pkgs.flatpak"
      );
      available = mkOption {
        type = types.bool;
        readOnly = true;
        description = ''
          Read-only: whether Spawn for flatnix apps is wired (`enable` and
          `spawn.enable` on, and, on NixOS, not given way to a system
          Flatpak: docs/spawn.md 2.4). Features that depend on Spawn read
          this, not `spawn.enable`. ${
            if isNixOS then
              ""
            else
              ''
                Standalone Home Manager cannot see a host Flatpak at
                evaluation time: this is the configured value, and
                activation turns Spawn off (with a warning) if it finds a
                host portal.''
          }
        '';
      };
      status = mkOption {
        type = types.str;
        readOnly = true;
        description = ''
          Read-only: `available` as one line for the report (`Spawn: <status>`),
          e.g. `off (Flatpak enabled, see warning)`.
        '';
      };
      realFlatpak = mkOption (
        {
          type = types.nullOr types.str;
          description = ''
            The real `flatpak` for Spawn calls from non-flatnix callers, used
            only with `spawn.interceptFlatpakPortal` (`null`: such calls are
            refused). NixOS: `''${services.flatpak.package}/bin/flatpak` when
            `null`; standalone Home Manager: required with
            `interceptFlatpakPortal`. Set when it is not used, it is ignored
            with a warning.
          '';
        }
        // dflt [ "spawn" "realFlatpak" ] null null
      );
    };

    hostClosureFallback = mkOption (
      {
        type = types.enum [
          "nix-store"
          "none"
        ];
        description = ''
          Launcher behaviour for a host store path (GPU drivers, fonts, …)
          that is not in the host closure index: `nix-store` runs
          `nix-store -qR` once and caches the result; `none` binds the path
          alone.
        '';
      }
      // dflt [ "hostClosureFallback" ] "nix-store" null
    );

    tools = mkOption (
      {
        type = types.submodule {
          options = lib.genAttrs [ "bwrap" "xdgDbusProxy" "nixStore" "gpgconf" ] (
            n:
            mkOption {
              type = types.nullOr types.str;
              default = null;
              description = "Absolute path of `${n}` (`null` = flatnix default).";
            }
          );
        };
        internal = true;
        visible = false;
        description = ''
          Host-side tool paths written into every profile. `null` keeps the
          library default (store paths, never looked up in `PATH`). `bwrap`
          must not be setuid.
        '';
      }
      // (
        if inherit' then
          {
            default = osCfg.tools;
            defaultText = literalExpression "osConfig.security.flatnix.tools";
          }
        else
          { default = { }; }
      )
    );
  }
  // lib.optionalAttrs isNixOS {
    wrapServicePackages = mkOption {
      type = types.bool;
      default = true;
      description = ''
        Also wrap `services.dbus.packages`, so that a graphical app's
        session D-Bus service is sandboxed whichever copy the bus activates.
        Non-GUI and system packages pass through as symlinks at build time.
        `false` makes the hook the identity; the hook itself (an `apply` on
        the option) is always declared, so another module that also declares
        an `apply` on it still fails with "is already declared".
      '';
    };

    wrapSystemdPackages = mkOption {
      type = types.bool;
      default = true;
      description = ''
        Also wrap `systemd.packages`, so that user units shipped by a
        graphical app run sandboxed. Packages with system units pass through
        unchanged at build time.
        `false` makes the hook the identity; the hook itself (an `apply` on
        the option) is always declared, so another module that also declares
        an `apply` on it still fails with "is already declared".
      '';
    };

    homeManager.enable = mkOption {
      type = types.bool;
      default = true;
      description = ''
        When Home Manager's NixOS module is imported, add the flatnix Home
        Manager module to `home-manager.sharedModules`, so that every user's
        `home.packages` is wrapped with the settings of this module.
      '';
    };

    extraHostClosureRoots = mkOption {
      type = types.listOf types.package;
      default = [ ];
      example = literalExpression ''
        '''
                # /run/opengl-driver set up by a custom tmpfiles rule instead of
                # hardware.graphics (so flatnix cannot find it on its own)
                [ myDriversEnv ]
              ''''';
      description = ''
        Additional host store paths whose closures are precomputed into
        `/etc/flatnix/host.json` (besides the graphics drivers, fonts and
        ALSA configuration, which are added automatically). Only useful for
        a store root that the launcher reaches through one of the host paths
        it resolves against the index (`/run/opengl-driver{,-32}`,
        `/etc/fonts`, `/etc/alsa`, `/etc/asound.conf`), e.g. when that path
        is redirected outside the options flatnix reads. Paths bound by
        following symlinks (`LOCALE_ARCHIVE`, CA bundles, zoneinfo) never
        consult the index.
      '';
    };
  };
}
