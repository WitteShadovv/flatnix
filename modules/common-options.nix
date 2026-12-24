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
    "share-if"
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
    "usb-list"
  ];

  finishArgType =
    types.addCheck types.str (
      s:
      let
        m = builtins.match "--([a-z0-9-]+)=(.+)" s;
      in
      # `--no-desktop` is the one option without a value: deprecated and
      # ignored by Flatpak, accepted (and ignored) here too.
      s == "--no-desktop" || (m != null && builtins.elem (builtins.head m) acceptedFinishArgs)
    )
    // {
      name = "flatnixFinishArg";
      description = "Flatpak finish-arg: one string `--<option>=<value>` (no space; <option> one of ${lib.concatStringsSep ", " acceptedFinishArgs}), or `--no-desktop` (ignored)";
    };

  # Same as launcher/profile.schema.json $defs/appId and Flatpak's
  # flatpak_is_valid_name(): >= 3 elements, no element starts with a digit,
  # "-" only in the last element.
  appIdType = types.strMatching "[A-Za-z_][A-Za-z0-9_]*(\\.[A-Za-z_][A-Za-z0-9_]*)+\\.[A-Za-z_-][A-Za-z0-9_-]*";

  # Keys of apps.<n>.environment (schema propertyNames: ^[^=\0\n]+$).
  envKeyCheck = attrs: lib.all (k: builtins.match "[^=\n]+" k != null) (builtins.attrNames attrs);

  envNameType = types.strMatching "[A-Za-z_][A-Za-z0-9_]*";

  # A project-relative path (the builder rejects `.`, `..` and empty
  # components).
  relPathType = types.strMatching "[^/].*" // {
    description = "project-relative path";
  };

  # The default of cli.<name>.protectHostExecuted: the documented exception
  # to the no-per-tool-knowledge rule (lib/cli-host-executed.nix).
  hostExecutedDefault = import ../lib/cli-host-executed.nix;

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

  # Absolute source paths that are refused, together with everything below
  # them and every directory above them (`/tmp` holds `/tmp/.X11-unix`).
  # The runtime directory's ancestors (`/`, `/run`, `/run/user`,
  # `/run/user/<n>`) and `~/`, `~/.var` are refused by rules of their own.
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
  # `comps` names a strict ancestor of `p` (binding it would expose `p` too).
  above = p: comps: comps != p && under comps p;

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
          # An ancestor (`/tmp`, `/nix`) exposes the refused path below it.
          # `/` itself has its own message above.
          ++
            lib.optional (sys src && src.comps != [ ] && above p src.comps)
              "src `/${lib.concatStringsSep "/" src.comps}` contains `/${lib.concatStringsSep "/" p}`, which is not allowed"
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
  # The host tools of a NixOS system (lib/wrapPackage.nix defaultTools):
  # the system profile's nix-store and gpgconf, root-owned and present on
  # every NixOS host. Used by the NixOS module and by Home Manager inside
  # NixOS; standalone Home Manager uses store paths instead.
  nixosTools = {
    nixStore = "/run/current-system/sw/bin/nix-store";
    gpgconf = "/run/current-system/sw/bin/gpgconf";
  };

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

  # cli sandbox binds (docs/cli-sandbox.md 5.5): `~/` in src is the real
  # home, in dest the sandbox's private home.
  cliPathType =
    types.addCheck types.str (
      s:
      let
        p = parseBindPath s;
      in
      p != null && p.base != "run"
    )
    // {
      name = "flatnixCliPath";
      description = "absolute or `~/…` path without `.`, `..` or empty components";
    };

  # a bind source: not the runtime directory, in it or above it (/run,
  # /run/user: every host socket there and flatnix's own state); not /nix
  # (above Nix's state); not at, under or above a path of sysSecret, as for
  # extraBinds; not `/`, the whole home or `~/.var` (the data of the
  # sandboxes). The launcher repeats this on the resolved path.
  cliSrcPathType =
    types.addCheck cliPathType (
      s:
      let
        p = parseBindPath s;
        sys = p.base == "/";
      in
      !(
        (sys && p.comps == [ ])
        || (
          sys
          && lib.elem p.comps [
            [ "run" ]
            [
              "run"
              "user"
            ]
            [ "nix" ]
          ]
        )
        || (sys && lib.any (q: under q p.comps || above q p.comps) sysSecret)
        || (p.base == "~" && (p.comps == [ ] || under [ ".var" ] p.comps))
      )
    )
    // {
      name = "flatnixCliSrcPath";
      description = "absolute or `~/…` path without `.`, `..` or empty components; not /, /run, /run/user, the runtime directory, /nix, the whole home, ~/.var, or at, under or above /run/dbus, /run/systemd, /run/flatpak, /proc, /nix/var or /tmp/.X11-unix";
    };

  cliBindType = types.submodule {
    options = {
      src = mkOption {
        type = cliSrcPathType;
        description = "Host path: absolute or `~/…` (your real home). Not `/`, `/run`, `/run/user`, the runtime directory or a path in it, `/nix`, your whole home or `~/.var`, and not at, under or above `/run/dbus`, `/run/systemd`, `/run/flatpak`, `/proc`, `/nix/var` or `/tmp/.X11-unix`.";
      };
      dest = mkOption {
        type = types.nullOr cliPathType;
        default = null;
        description = "Sandbox path: absolute or `~/…` (the sandbox's private home). `null`: the same as `src`.";
      };
      mode = mkOption {
        type = types.enum [
          "ro"
          "rw"
        ];
        default = "ro";
        description = "`ro` or `rw`.";
      };
      optional = mkOption {
        type = types.bool;
        default = false;
        description = "Skip the bind when `src` does not exist.";
      };
      create = mkOption {
        type = types.bool;
        default = false;
        description = "Create `src` (a directory, mode 0700) before binding.";
      };
      readOnly = mkOption {
        type = types.listOf relPathType;
        default = [ ];
        example = [
          "hooks"
          "settings.json"
        ];
        description = ''
          Paths relative to `src` (a directory bound with `mode = "rw"`)
          that stay read-only, for files inside a writable directory that
          a program on your host later runs or loads (hooks, plugins, a
          settings file that defines commands). They are protected like
          `projectReadOnly`: a missing path is masked by an empty
          read-only directory, so the tool cannot create it (bubblewrap
          leaves that directory in `src` on the host; create a file there
          first if a host program expects a file), the directories above
          it cannot be renamed, and a symbolic link on the way refuses the
          launch.
        '';
      };
    };
  };

  cliType = types.submodule (
    { name, ... }:
    {
      options = {
        enable = mkOption {
          type = types.bool;
          default = true;
          description = "Whether to build this cli sandbox.";
        };
        package = mkOption {
          type = types.nullOr types.package;
          default = null;
          example = literalExpression "pkgs.some-tool";
          description = ''
            The tool. Its programs (`programs`) are installed as wrappers
            that start them in the sandbox `org.flatnix.cli.${name}`, with
            priority over an unwrapped copy of the same package in the same
            profile (an unwrapped copy in a profile earlier on `PATH`, such
            as a per-user one, still wins; see "Module options" in
            docs/cli-sandbox.md).
            `null`: no programs, a sandbox for `flatnix-shell -s ${name}`
            only.
          '';
        };
        programs = mkOption {
          type = types.nullOr (types.listOf (types.strMatching "[^/.][^/]*"));
          default = null;
          description = ''
            Names in the package's `bin/` to wrap; `null` wraps every
            executable. Programs not listed are not installed (never exposed
            unsandboxed).
          '';
        };
        extraPackages = mkOption {
          type = types.listOf types.package;
          default = [ ];
          example = literalExpression "[ pkgs.git pkgs.ripgrep ]";
          description = "Packages on the sandbox's `PATH` (and in its closure): the tools the program may run.";
        };
        shell = mkOption {
          type = types.package;
          default = pkgs.bashInteractive;
          defaultText = literalExpression "pkgs.bashInteractive";
          description = "`$SHELL` inside, and the default command of `flatnix-shell` (`meta.mainProgram`).";
        };
        projectDir = mkOption {
          type = types.either (types.enum [ "cwd" ]) (types.strMatching "/.*");
          default = "cwd";
          description = ''
            The project directory, bound read-write at its real path:
            `"cwd"`, the working directory (or, with `projectRootMarkers`,
            the nearest directory at or above it that has a marker); or an
            absolute path. `/`, your home directory and its ancestors,
            `~/.var`, the runtime directory and system directories are
            refused, and so is a working directory reached through a
            symbolic link that leads out of the directory holding it.
          '';
        };
        projectRootMarkers = mkOption {
          type = types.listOf (types.strMatching "[^/]+" // { description = "file name"; });
          default = [ ];
          example = [ "flake.nix" ];
          description = ''
            With `projectDir = "cwd"`: names of files or directories that
            mark the root of your projects. The project is then the nearest
            directory at or above the working directory that has one (else
            the working directory, with a notice). Empty: the working
            directory itself.
          '';
        };
        projectReadOnly = mkOption {
          type = types.listOf relPathType;
          default = [ ];
          example = [
            "conf/run.sh"
            ".envrc"
          ];
          description = ''
            Further project-relative paths made read-only, in addition to
            `protectHostExecuted`: files in your projects that something on
            your host runs or reads as configuration. A missing path (or
            its first missing parent) is masked by an empty read-only
            directory, so the tool cannot create it; bubblewrap leaves that
            directory in the project on the host as a mount point. The
            directories above a path cannot be renamed, and a symbolic link
            on the way refuses the launch. Files the tool creates elsewhere
            in the project are not covered.
          '';
        };
        protectHostExecuted = mkOption {
          type = types.listOf relPathType;
          default = hostExecutedDefault;
          defaultText = literalExpression (
            "[ " + lib.concatMapStringsSep " " (p: ''"${p}"'') hostExecutedDefault + " ]"
          );
          example = [
            ".git/config"
            ".git/hooks"
          ];
          description = ''
            Project-relative paths that programs on your host run or obey by
            themselves (a repository's configuration and hooks, direnv's
            `.envrc`), made read-only when they exist at launch, so the tool
            cannot get code run outside its sandbox through them. This
            built-in list is the one exception to flatnix's rule of no
            per-tool knowledge (see "Read-only project paths" in
            docs/cli-sandbox.md).

            A missing path is left alone: the tool can create it (list it in
            `projectReadOnly` to mask it). Paths are relative to the project
            root. The directories directly below it get the same protection
            (at most 32; with more, none does and the launcher prints a
            notice). Deeper repositories are not protected. A symbolic link on
            the way refuses the launch. Set a shorter list to drop entries, or `[ ]`
            to turn the protection off (the report then flags the entry).
            This is not a boundary: "Residual host escape: code you run
            later" in docs/cli-sandbox.md lists what no list of paths covers.
          '';
        };
        homePerProject = mkOption {
          type = types.bool;
          default = false;
          description = ''
            One private home per project (`~/.var/cli/${name}/by-project/…`)
            instead of one per tool (`~/.var/cli/${name}`). State and history
            of one project are then invisible in another, but you log in
            once per project.
          '';
        };
        network = mkOption {
          type = types.bool;
          default = false;
          description = ''
            Share the host network namespace (Flatpak's `--share=network`).
            Without it the sandbox has loopback only.
          '';
        };
        networkMode = mkOption {
          type = types.nullOr (
            types.enum [
              "host"
              "no-loopback"
              "no-lan"
            ]
          );
          default = null;
          example = "no-lan";
          description = ''
            Network control with `network = true`, as `apps.<name>.network`
            for apps. `null` or `"host"`: the host's network namespace.
            `"no-loopback"`: a private network namespace connected to the
            outside through `pasta` (passt): the internet and the LAN, but
            not the host's loopback (`127.0.0.1`, `::1`, so no local
            databases, dev servers or admin interfaces) nor its abstract
            Unix sockets, and no port of the tool is reachable from outside.
            `"no-lan"`: as `"no-loopback"`, and no private, link-local,
            shared-address or multicast destination, nor any network the
            host's interfaces are on at launch (a public IPv4 subnet, a
            global IPv6 /64). DNS goes to the host's resolver. Off by
            default. Login callbacks to `127.0.0.1` and LAN services break;
            an error without `network = true`. See docs/cli-sandbox.md 5.7
            and docs/security-tradeoffs.md 6.5.
          '';
        };
        portals = mkOption {
          type = types.bool;
          default = false;
          description = ''
            A session bus filtered to the desktop portals (opening URLs,
            notifications, file chooser) and the document portal. Without it
            the sandbox has no session bus.
          '';
        };
        binds = mkOption {
          type = types.listOf cliBindType;
          default = [ ];
          example = literalExpression ''
            [
              { src = "~/.ssh/known_hosts"; dest = "~/.ssh/known_hosts"; }
              { src = "~/.config/some-tool"; mode = "rw"; readOnly = [ "hooks" "settings.json" ]; }
            ]
          '';
          description = ''
            Further host paths. `~/` in `src` is your real home, in `dest`
            the private home. Your home directory itself, `~/.var` and
            `/nix/var` are refused. `readOnly` keeps paths inside a
            read-write bind read-only.
          '';
        };
        env = mkOption {
          type = types.addCheck (types.attrsOf (types.nullOr types.str)) envKeyCheck;
          default = { };
          description = "Variables set inside (`null` unsets).";
        };
        envPassthrough = mkOption {
          type = types.listOf envNameType;
          default = [ ];
          example = [ "MY_API_KEY" ];
          description = ''
            Names of host variables copied in when set, e.g. an API key.
            The environment is otherwise an allowlist.
          '';
        };
        inheritPath = mkOption {
          type = types.bool;
          default = false;
          description = ''
            Keep the caller's `PATH` entries that are store directories (a
            `nix shell`/`nix develop` environment; never a profile such as
            `/run/current-system/sw/bin`) and bind their closures read-only.
          '';
        };
        nixStore = mkOption {
          type = types.enum [
            "closure"
            "all"
          ];
          default = "closure";
          description = ''
            `"closure"`: only the store paths the sandbox needs.
            `"all"`: the whole `/nix/store` read-only (forced by
            `allowNixDaemon`).
          '';
        };
        allowNixDaemon = mkOption {
          type = types.bool;
          default = false;
          description = ''
            Bind the Nix daemon socket, the host's Nix configuration (the
            files in `/etc/nix` that every user can read, at their resolved
            targets; a `netrc` only you or root can read stays out) and the
            whole store, and put Nix on `PATH`: `nix build` and
            `nix develop` work inside, with the host's settings.
            The tool can then build and realise arbitrary derivations, and
            the daemon fetches from the network even when `network` is
            false. The tool reaches the daemon as an untrusted client (see
            `nixDaemonTrust`).
          '';
        };
        nixDaemonTrust = mkOption {
          type = types.enum [
            "untrusted"
            "inherit"
          ];
          default = "untrusted";
          description = ''
            How the tool reaches the Nix daemon with `allowNixDaemon`.
            `"untrusted"`: through a per-launch `nix daemon --force-untrusted`
            from Nix's package, so the daemon treats the tool as an
            untrusted client even when you are in
            `nix.settings.trusted-users`. Restricted settings such as
            `substituters` and `sandbox` from the tool are ignored, and
            unsigned imports are refused. If Nix cannot run that proxy
            (checked at build time), the tool gets the daemon socket itself,
            and each launch warns when you are a trusted user.
            `"inherit"`: the daemon socket itself, with your own trust. If
            you are a trusted user, the tool is then equivalent to root.
            Each launch warns when that is the case.
          '';
        };
        allowSshAgent = mkOption {
          type = types.bool;
          default = false;
          description = ''
            Your SSH agent (Flatpak's `--socket=ssh-auth`): the tool can use
            every key in it, for any host, while it runs.
          '';
        };
        ioUring = mkOption {
          type = types.nullOr ioUringType;
          default = null;
          example = "allow";
          description = ''
            io_uring for this tool (see `security.flatnix.hardening.ioUring`);
            `null` uses the global value.
          '';
        };
        allowUserNamespaces = mkOption {
          type = types.bool;
          default = false;
          description = ''
            Let the tool create user and mount namespaces, for tools that
            start their own bubblewrap sandbox. Drops `--disable-userns` and
            uses a flatnix-only seccomp filter that allows `unshare`,
            `mount`, `umount`, `pivot_root`, `chroot` and
            `clone(CLONE_NEWUSER)`: more kernel attack surface. Prefer
            turning the tool's own sandbox off.
          '';
        };
        permissions = mkOption {
          type = types.listOf finishArgType;
          default = [ ];
          example = [ "--socket=wayland" ];
          description = ''
            Further Flatpak finish-args, applied last (as for
            `apps.<name>.permissions`).
          '';
        };
        landlock = mkOption {
          type = types.nullOr landlockType;
          default = null;
          example = "require";
          description = ''
            Landlock IPC scoping for this entry (see
            `security.flatnix.landlock`); `null` uses the global value.
            With `network`, the sandbox shares the host's abstract sockets,
            the X server's `@/tmp/.X11-unix/X0` among them; only Landlock's
            abstract-socket scope keeps the tool off them. Without it the
            launcher warns at each launch while `$DISPLAY` names a local
            display (not with `"off"`). `"require"` refuses to start
            without Landlock: recommended for networked tools on a kernel
            that has it (docs/cli-sandbox.md §5.12). `"off"` lets a tool
            that needs a host abstract socket reach it without turning
            Landlock off for every app; the report marks it with a CHECK
            when the entry has `network`.
          '';
        };
      };
    }
  );

  x11Type = types.enum [
    "flatpak"
    "wayland-preferred"
    "deny"
  ];
  # Filesystems whose grant is broad (docs/security-tradeoffs.md 4.2).
  # Mirrors context.py BROAD_FILESYSTEMS.
  broadFilesystems = [
    "host"
    "host-os"
    "host-root"
    "home"
    "xdg-config"
    "xdg-data"
    "~/.config"
    "~/.local"
    "~/.local/share"
  ];

  landlockType = types.enum [
    "auto"
    "require"
    "off"
  ];
  ioUringType = types.enum [
    "allow"
    "deny"
  ];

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
            ID is used for `~/.var/app/<appId>`, `/.flatpak-info` and portal
            permissions, and its Flathub permissions are used if it is in the
            database (otherwise the strict profile). An ID set here is
            confirmed: the app also gets the entry's broad grants (`home`,
            `host`, `--device=all` and the like), which a match that the
            package's own signals do not confirm goes without. See "A Flathub
            ID the package ships" in `docs/security-tradeoffs.md` (4.11).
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
            `--<option>=<value>`): ${lib.concatMapStringsSep ", " (o: "`${o}`") acceptedFinishArgs},
            and `--no-desktop` (ignored, as by Flatpak). Anything else (also
            `--env-fd`, `--usb-list-file`, `--require-version`) is rejected
            at evaluation time; invalid values and refused filesystems are a
            build error naming the app. Instead of `--usb-list-file`, read
            the file into `--usb-list`:
            `"--usb-list=''${builtins.readFile ./usb-devices}"`.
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
            not filtered. With `chromiumSandbox = "disabled"`, Electron
            apps get `ELECTRON_DISABLE_SANDBOX = "1"` from flatnix (Chromium's
            own sandbox cannot start inside flatnix without zypak); setting
            it to `null` here removes it again, and the app then fails to
            start. Chromium-family browsers get `--no-sandbox` on their
            command line instead. See `chromiumSandbox`.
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
            make (profile `options.spawn`; see "Who may spawn what" in
            docs/spawn.md): `none`,
            `sandbox` (sub-sandboxes only, each strictly narrower than the
            app; `flatpak-spawn --sandbox`, zypak) or `all` (also relaunches
            of the app itself with the same permissions, optionally with its
            own `/usr`; Flatpak allows this to every app). Launchers that run
            their games in a container runtime through Spawn need `all`, e.g.
            Steam (`apps.steam.spawn = "all"`: the Steam Linux Runtime,
            pressure-vessel, needed by Proton). `null` uses
            `security.flatnix.spawn.defaultAccess`. Apps in zypak mode get
            at least `sandbox`. Any value other than `none` needs Spawn to be
            available (`security.flatnix.spawn.available`): on by default,
            but next to `services.flatpak.enable` only with
            `security.flatnix.spawn.interceptFlatpakPortal = true`. Without
            Spawn the app is still sandboxed, but its Spawn calls fail (for
            Steam: pressure-vessel cannot start games on the Steam Linux
            Runtime, and Steam's own start-up check fails); the report marks
            it with a `CHECK`.
          '';
        };
        chromiumSandbox = mkOption {
          type = types.nullOr chromiumSandboxType;
          default = null;
          description = ''
            What happens to Chromium's own sandbox for this app, if it is a
            Chromium-family browser or an Electron app (see "Policy and
            option" in docs/spawn.md):
            `zypak`, `disabled` or `unsandboxed-app`; see
            `security.flatnix.chromiumSandbox`. `null` uses that global
            setting for the app's kind.
          '';
        };
        hostTheming = mkOption {
          type = types.nullOr types.bool;
          default = null;
          example = false;
          description = "Override `security.flatnix.hostTheming` for this app (`null` = the global setting).";
        };
        x11 = mkOption {
          type = types.nullOr x11Type;
          default = null;
          example = "flatpak";
          description = ''
            The X11 policy for this entry (see `security.flatnix.x11`);
            `null` uses the global value. It is the only way to give an app
            raw X11 next to Wayland under `wayland-preferred`: an
            `--socket=x11` in `permissions` is rewritten by the policy too.
            It also overrides the X11 client detection: an explicit
            `"wayland-preferred"` takes X11 away from an app that the build
            found to be an X11-only client.
          '';
        };
        landlock = mkOption {
          type = types.nullOr landlockType;
          default = null;
          example = "off";
          description = ''
            Landlock IPC scoping for this entry (see
            `security.flatnix.landlock`); `null` uses the global value.
          '';
        };
        ioUring = mkOption {
          type = types.nullOr ioUringType;
          default = null;
          example = "allow";
          description = ''
            io_uring for this entry (see `security.flatnix.hardening.ioUring`);
            `null` uses the global value. Its Spawn sub-sandboxes get the
            same setting.
          '';
        };
        dynamicLauncher = mkOption {
          type = types.bool;
          default = false;
          example = true;
          description = ''
            Let the app reach the DynamicLauncher portal
            (`org.freedesktop.portal.DynamicLauncher`, profile
            `options.dynamicLauncher`): web apps and launchers that add
            their own desktop entries (`PrepareInstall`, `Install`,
            `Launch`). Off by default as defence in depth. All other
            portals stay reachable either way. Without it, a session-bus
            `talk`/`own` grant that covers the portal's connection
            (`org.freedesktop.portal.Desktop`,
            `org.freedesktop.background.Monitor`, or a wildcard over them)
            is lowered to `see` with a warning, and an app ID that covers
            one does not start (see "D-Bus proxy" in docs/architecture.md).
            The report marks an app that opts in with a `NOTE` (a `CHECK`
            while the shim is off). The launchers start the app
            only through the `flatpak` shim (`flatpakShim`): while it does
            not serve flatnix apps, a warning names every app with this
            option, because its launchers then do not start, or start an
            installed Flatpak of the same ID with that Flatpak's
            permissions.
          '';
        };
        acknowledgedBroadGrants = mkOption {
          type = types.listOf (types.enum (broadFilesystems ++ map (f: "${f}:ro") broadFilesystems));
          default = [ ];
          example = [ "home" ];
          description = ''
            Broad filesystem grants of the app's Flathub entry that you
            accept for `security.flatnix.broadGrantsCheck = "error"`:
            `"home"` accepts the `home` grant in any mode, `"home:ro"` only
            the read-only one, so an update that makes it writable stops the
            build again. An acknowledged grant is also left out of the
            `warnBroadGrants` warning; nothing else changes, and the grant
            is applied either way. Both kinds of key work: the package name
            (the build error suggests it for a package's own app) and the
            app ID, which reaches the app however the builder finds its ID,
            also from its metainfo or desktop file.
            See "Flathub's broad grants and `warnBroadGrants`" in
            docs/security-tradeoffs.md.
          '';
        };
        strictness = mkOption {
          type = types.nullOr (
            types.enum [
              "flathub"
              "narrowed"
            ]
          );
          default = null;
          example = "narrowed";
          description = ''
            This app's `security.flatnix.strictness`; `null` (the default)
            uses the global option. `"narrowed"` replaces the app's broad
            Flathub filesystem grants by narrow ones (see the global
            option); `"flathub"` keeps them for this app when the global
            option narrows. The package-name entry wins over the app-ID one.
            See docs/security-tradeoffs.md 4.14.
          '';
        };
        allowUserNamespaces = mkOption {
          type = types.bool;
          default = false;
          description = ''
            Let the app create user namespaces and `chroot`, for apps that
            build their own sandbox from them: Gecko-based browsers and
            mail clients (Firefox, LibreWolf, Thunderbird, ...). Without it
            (the default, as on Flathub) Gecko keeps its seccomp-bpf filter
            and file broker, but its content processes share the browser's
            namespaces and root directory. With it they also get their own
            user, network and IPC namespaces and a `chroot` into an empty
            directory.

            What changes: bwrap gets no `--disable-userns`, and the filter
            is the flatnix-only `nsnomount` variant of the app's filter.
            `clone(CLONE_NEWUSER)`, `unshare` and `chroot` are allowed;
            `mount`, `umount`, `umount2`, `pivot_root`, `setns`, `clone3`
            and the new mount API stay blocked (the cli sandbox's
            `allowUserNamespaces` also allows the mount calls). Everything
            else of the sandbox is unchanged.

            What it costs: (1) more kernel attack surface: the app reaches
            the kernel's user-namespace code, as the browser does without
            any sandbox. flatnix needs unprivileged user namespaces on the
            host, so unsandboxed processes of your user reach that code
            already; leave the option off if you treat the flatnix sandbox
            as your kernel-surface boundary (hardened kernel, shared
            machine). (2) With `chroot` a compromised app can hide or
            forge its `/.flatpak-info` towards services that identify a
            directly connected client by `/proc/<pid>/root/.flatpak-info`:
            PipeWire (`xdg-run/pipewire-0`, `host`, `host-root`: a hidden
            identity gets a host app's unrestricted access to cameras,
            microphones and screen-cast streams), PipeWire's PulseAudio
            server (measured: no gain there, since any of its clients may
            declare itself a sound manager), and Wayland compositors
            without the security context (under
            `wayland.securityContext = "auto"` the launcher warns when the
            app gets the raw socket; `"require"` refuses to start
            instead). Portals, D-Bus,
            Spawn and compositors with the security context are not
            affected. Flatpak forbids user namespaces for this class of
            problem. (3) Spawn requests that would join the app's pid
            namespace (zypak, `--share-pids`) are refused, and together
            with `chromiumSandbox = "zypak"` it is a build error.

            flatnix never sets this automatically. With it, flatnix
            withholds every direct PipeWire socket grant
            (`xdg-run/pipewire-*` or `/run/user/<uid>/pipewire-*`, such as
            `pipewire-0` and `pipewire-0-manager`, read-only too) that
            the Flathub profile, nix-overrides or another generated layer
            makes (profile layer `nix-userns:pipewire`, a report `NOTE`).
            The PulseAudio socket stays; add
            `permissions = [ "--nosocket=pulseaudio" ]` for an app that
            needs neither sound nor the microphone. Camera and screen
            sharing go through the portals, which hand the app a PipeWire
            connection of their own (not tested end to end), and sound goes
            through the PulseAudio socket. An app that needs a direct
            connection gets it back with
            `permissions = [ "--filesystem=xdg-run/pipewire-0" ]`, which
            merges later and wins. `host` and `host-root` still reach the
            socket and are not withheld. The report marks the app with a
            `CHECK`. See docs/apps.md, "Firefox-based browsers", for the
            evidence, a decision table and how to read the `CHECK`.
          '';
        };
        notifyBlocked = mkOption {
          type = types.nullOr types.bool;
          default = null;
          example = true;
          description = ''
            Override `security.flatnix.notifyBlocked` for this app (`null` =
            the global setting).
          '';
        };
        ephemeral = mkOption {
          type = types.bool;
          default = false;
          description = ''
            Start every instance of the app with a fresh, empty
            `~/.var/app/<appId>` (its data, configuration and cache) that
            lives in memory, in the user's runtime directory, and is deleted
            when the instance exits. The real `~/.var/app/<appId>` is neither
            shown nor created. `flatnix-run --ephemeral <appId>` does the same
            for one launch. Not a security boundary: files the app gets
            through the document portal or a filesystem grant are the real
            ones, and changes to them stay. A launch is refused while an
            instance of the same app runs in the other mode. See
            docs/configuration.md, "Ephemeral runs", and
            docs/security-tradeoffs.md 4.12.
          '';
        };
        limits = mkOption {
          type = types.submodule {
            options = {
              memoryMax = mkOption {
                type = types.nullOr (types.either types.ints.positive (types.strMatching "[1-9][0-9]*[KMGT]"));
                default = null;
                example = "4G";
                description = "`MemoryMax=` of the app's systemd scope: bytes, or a number with `K`, `M`, `G` or `T` (powers of 1024). At least 1 MiB.";
              };
              cpuQuota = mkOption {
                type = types.nullOr types.ints.positive;
                default = null;
                example = 200;
                description = "`CPUQuota=` of the app's systemd scope, in percent of one CPU (`200`: two CPUs).";
              };
              ioWeight = mkOption {
                type = types.nullOr (types.ints.between 1 10000);
                default = null;
                example = 50;
                description = "`IOWeight=` of the app's systemd scope, 1 to 10000 (systemd's default is 100).";
              };
              tasksMax = mkOption {
                type = types.nullOr types.ints.positive;
                default = null;
                example = 512;
                description = "`TasksMax=` of the app's systemd scope: the most processes and threads.";
              };
            };
          };
          default = { };
          description = ''
            Resource limits of the transient systemd scope the app runs in
            (`app-flatnix-<appId>-<instance>.scope`), one scope per instance
            and per Spawn sub-sandbox. No limits by default. They need
            `systemdScope = true`; with limits set, an instance that cannot
            get its scope does not start. See docs/configuration.md,
            "Resource limits".
          '';
        };
        network = mkOption {
          type = types.nullOr (
            types.enum [
              "host"
              "no-loopback"
              "no-lan"
            ]
          );
          default = null;
          example = "no-lan";
          description = ''
            Network control for an app that has the network
            (`--share=network`). `null` or `"host"`: the host's network
            namespace, as in Flatpak. `"no-loopback"`: a private network
            namespace connected to the outside through `pasta` (passt):
            the internet and the LAN, but not the host's loopback
            (`127.0.0.1`, `::1`) nor its abstract Unix sockets, and no port
            of the app is reachable from outside. `"no-lan"`: as
            `"no-loopback"`, and no private, link-local, shared-address or
            multicast destination either (`10/8`, `172.16/12`, `192.168/16`,
            `100.64/10`, `169.254/16`, `fc00::/7`, `fe80::/10`, multicast),
            nor any network the host's interfaces are on at launch (a global
            IPv6 /64, a public IPv4 subnet).
            DNS goes to the host's resolver. Off by default. LAN discovery
            (mDNS, printers, casting) and login callbacks to `127.0.0.1`
            break; Spawn sub-sandboxes of the app get no network. See
            docs/configuration.md, "Network control", and
            docs/security-tradeoffs.md 6.5.
          '';
        };
        audio = mkOption {
          type = types.nullOr (
            types.enum [
              "full"
              "playback-only"
            ]
          );
          default = null;
          example = "playback-only";
          description = ''
            Sound access of an app whose profile has the PulseAudio socket
            (`sockets=pulseaudio`). `null` or `"full"`: the session's
            PulseAudio socket and the sound cards' nodes (`/dev/snd`), as
            in Flatpak (docs/security-tradeoffs.md 6.7). `"playback-only"`:
            the app gets the socket of a separate PipeWire PulseAudio
            server that flatnix's NixOS module runs per user
            (`security.flatnix.audio.playbackOnlyServer`). On it the app
            plays sound, but cannot record from any source (microphones
            and monitors), change the volume of devices, load modules, or
            change, move or end what is not its own; it sees no
            microphones. It never gets `/dev/snd`, also not with
            `devices=all`, and a build error names any grant that reaches
            the session's sound server another way (`host`, `host-root`,
            the runtime directory, `xdg-run/pulse`). Grants of PipeWire's
            own socket (`xdg-run/pipewire-*`) from the app's profile are
            withheld. Needs PipeWire with WirePlumber; without the
            server's socket the app has no sound. Off by default. See
            docs/configuration.md, "Audio: playback only", and
            docs/security-tradeoffs.md 6.7.
          '';
        };
      };
    }
  );

  chromiumSandboxType = types.enum [
    "zypak"
    "disabled"
    "unsandboxed-app"
  ];

  spawnAccessType = types.enum [
    "none"
    "sandbox"
    "all"
  ];

  # The default of a package option: built from the configuration's own
  # `pkgs` (not taken from flatnix's flake outputs), from `rel` in the
  # flatnix source.
  builtFromPkgs = rel: literalExpression ''pkgs.callPackage "''${flatnix}/${rel}" { }'';

  # A package option built from `path` (`rel` in the flatnix source).
  pkgOpt =
    attr: path: rel: desc:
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
            defaultText = builtFromPkgs rel;
          }
      )
    );
in
{
  inherit
    acceptedFinishArgs
    broadFilesystems
    finishArgType
    bindErrors
    appBindErrors
    toolErrors
    nixosTools
    ;

  # Read-only options that the modules declare next to `options` (kept here
  # so that modules/options-doc.nix renders them too). `wrap` is the wrap
  # function; `report` the report derivation (Home Manager only).
  wrapPackageOption =
    wrap:
    mkOption {
      # functionTo raw renders as "function that evaluates to a(n) raw value"
      type = types.functionTo types.raw // {
        description = "function from a package to that package, wrapped or unchanged";
      };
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
  # realpath() re-check (see the comment above parseBindPath). A sysSecret
  # entry refuses the path itself, everything below it and every ancestor.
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
          } in a bubblewrap sandbox built like Flatpak's. Packages are
          wrapped, not rebuilt. The built-in excludes (`exclude`) stay
          unsandboxed by default, and so does anything installed or started
          outside these lists. Desktop components are sandboxed unless
          `desktopComponents` says otherwise.
        '';
      }
      // dflt [ "enable" ] false null
    );

    package =
      pkgOpt "package" ../launcher/package.nix "launcher/package.nix"
        "flatnix launcher package (provides `bin/flatnix-run`).";

    database = pkgOpt "database" ../db "db" "Flathub permission database (see `db/README.md`).";

    seccompFilters = mkOption (
      {
        type = types.package;
        description = "Pre-generated seccomp BPF filters: the 16 Flatpak variants, and the same 16 with flatnix's `userns` and `nsnomount` flags (48 files), and the stacked `stacked/no-io-uring.bpf` of `hardening.ioUring`.";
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
            defaultText = builtFromPkgs "seccomp/filters.nix";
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
          "sandboxed"
          "unsandboxed"
          # deprecated name of "sandboxed" (since: 0.3.0); it
          # works and warns (modules/nixos.nix, modules/home-manager.nix)
          # for the deprecation window of CONTRIBUTING.md
          "report-only"
        ];
        description = ''
          What to do with a desktop component: a package that is part of
          the session itself (bar, shell, launcher, notification daemon,
          lock screen, display tool and others) and may not work in a
          Flatpak-style sandbox. `sandboxed` (the default) sandboxes
          it like any other app and only reports it; `unsandboxed` leaves
          every detected component unwrapped. Either way the report lists
          it with the evidence, and the build output names it.

          To run one component you trust unsandboxed (your panel, launcher
          or notification daemon), list it in `exclude` instead of setting
          `unsandboxed` for all of them: the report's
          "Sandboxed: desktop components" section names the `exclude` entry
          for each one. Many common bars, shells, launchers and
          notification daemons are already among the built-in excludes
          (`useBuiltinExcludes`).

          A desktop component is detected from generic signals, never from
          program names (see "Desktop components" in
          docs/architecture.md): its programs (and the
          wrapper chains and libraries of its own) carry the client code of
          privileged Wayland protocols of at least two kinds (layer shell,
          session lock, window management, screen capture, output control,
          input injection; a library of another package counts for one kind
          at most, so apps that link a toolkit library such as
          gtk-layer-shell are not taken for components), it ships a systemd
          user unit bound to `graphical-session.target` (other than the
          activation unit of one of its own D-Bus names), or a D-Bus service
          for `org.freedesktop.Notifications`,
          `org.kde.StatusNotifierWatcher`, `org.freedesktop.ScreenSaver`,
          `org.a11y.Bus` or `org.freedesktop.impl.portal.*`. The package
          declares these signals itself, so with `unsandboxed` any package
          could use them to escape the sandbox; with `sandboxed` they only
          put it on the report's list (docs/security-tradeoffs.md 5.1).
          Before 0.3 the default was `unsandboxed`, and `sandboxed` was
          called `report-only`; that name still works, with a warning.
        '';
      }
      // dflt [ "desktopComponents" ] "sandboxed" null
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
        trusted like the configuration itself (see "Launcher-only packages"
        in docs/architecture.md):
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
          "Inside NixOS these are merged over `osConfig.security.flatnix.apps`: the Home Manager entry replaces a NixOS entry of the same key as a whole, and evaluation warns about each NixOS setting that is lost that way (docs/security-tradeoffs.md 4.21)."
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
          the same). Narrow one by revoking each grant it lists and adding
          back what the app needs, e.g.
          `apps.<name>.permissions = [ "--nofilesystem=home" "--filesystem=xdg-documents" ];`
          (revoking `host` leaves a separate `home` grant in place).
          The warning only knows app IDs that are fixed at evaluation time
          (`apps.<name>.appId` or a curated alias in `lib/data/aliases.json`);
          the `broadGrants` section of
          ${if isNixOS then "`system.build.flatnixReport`" else "`home.flatnixReport`"}
          (`report.json`, `report.txt`) lists every app after app ID
          resolution, and `broadGrantsCheck` checks every app at build time.
          Grants listed in `apps.<name>.acknowledgedBroadGrants` are left
          out. It may list a grant of a curated alias that the build
          withholds because the package's signals do not confirm the app ID
          (`docs/security-tradeoffs.md` 4.11; the report has the result).
        '';
      }
      // dflt [ "warnBroadGrants" ] false null
    );

    warnIgnoredConfig = mkOption (
      {
        type = types.bool;
        description = ''
          Warn about configuration files that this configuration writes for a
          sandboxed app where the app does not read them:
          ${
            if isNixOS then
              "`environment.etc` files below a directory named like a wrapped app (`/etc/chromium/...`, which `programs.chromium.extraOpts` writes), since the sandbox has its own `/etc`"
            else
              "`home.file` targets (`xdg.configFile`, `xdg.dataFile` and the files of `programs.*`) below `$XDG_CONFIG_HOME/<name>`, `$XDG_DATA_HOME/<name>` or `~/.<name>` of a wrapped app, since the app's own directories are under `~/.var/app/<appId>`"
          }.
          An app is matched by its names only: `lib.getName`,
          `meta.mainProgram`, the last component of an app ID known at
          evaluation time and the persistent directories of its Flathub
          entry. A file that a grant brings to where the app reads it is not
          listed (`--filesystem=xdg-config/<path>`, `xdg-data/<path>`,
          `~/<path>`, or an `extraBinds` source). See
          `docs/security-tradeoffs.md` 4.20.
        '';
      }
      // dflt [ "warnIgnoredConfig" ] true null
    );

    broadGrantsCheck = mkOption (
      {
        type = types.enum [
          "off"
          "error"
        ];
        description = ''
          `"error"` stops the build of a wrapper whose app keeps a broad
          filesystem grant of its Flathub entry (`home`, `host`, `host-os`,
          `host-root`, the whole `xdg-config`, `xdg-data` or `~/.local`)
          that no `apps.<name>.acknowledgedBroadGrants` of the app lists.
          The check runs after the builder has found the app ID, so it covers
          every wrapped app, also those that `warnBroadGrants` cannot see.
          A grant that your `apps.<name>.permissions` revoke does not count;
          a read-only one still does. The error names the package, the app
          ID, the grant, and the two lines that fix it: the narrowing one
          and the acknowledging one. A database update that adds a broad
          grant to an app you use then fails the build instead of passing
          unnoticed. Apps that pass through unwrapped never fail.
          `"off"` (the default) applies the grants as Flatpak does.
          See docs/security-tradeoffs.md 4.2 and 4.8.
        '';
      }
      // dflt [ "broadGrantsCheck" ] "off" null
    );

    cves = {
      enable = mkOption (
        {
          type = types.bool;
          description = ''
            Turn on `flatnix cves [appId...]`, which lists known
            vulnerabilities (CVEs) in the package closure of each installed
            flatnix app next to the app's broad grants. It runs `vulnix`
            (`cves.package`) on request only, never during a build: vulnix
            downloads the NVD feed into `$XDG_RUNTIME_DIR/.flatnix/vulnix`
            (out of every sandbox's reach; a large download on the first
            run of each login session) and matches package names and versions
            locally, so the list of installed software is not sent
            anywhere. Matching by name and version gives false positives
            and misses code an app bundles. No sandbox changes. See
            docs/cves.md.
          '';
        }
        // dflt [ "cves" "enable" ] false null
      );
      package = mkOption (
        {
          type = types.package;
          description = "The vulnix package `flatnix cves` runs.";
        }
        // dflt [ "cves" "package" ] pkgs.vulnix "pkgs.vulnix"
      );
    };

    strictness = mkOption (
      {
        type = types.enum [
          "flathub"
          "narrowed"
        ];
        description = ''
          `"flathub"` (the default) applies the broad filesystem grants of
          an app's Flathub entry as Flatpak does. `"narrowed"` (opt-in)
          replaces each of them by the narrow grants that the curated table
          `lib/data/narrowing.json` gives for that grant, when the app can
          use the FileChooser portal: `home`, `host` and `host-root` become
          `xdg-documents` and `xdg-download` in the grant's own mode, and
          the app opens every other file through the file chooser and the
          document portal. The rules are keyed by grant, never by app; the
          other broad grants (`host-os`, the whole `xdg-config`,
          `xdg-data`, `~/.local`) have no rule yet and are kept. The signal
          is generic: a program of the app, or a library or plugin it
          loads, carries the portal's client code (GTK, Qt's portal
          platform theme, Chromium, Electron). A grant your
          `apps.<name>.permissions` add, or that an
          `apps.<name>.acknowledgedBroadGrants` lists, is never narrowed,
          and `broadGrantsCheck` treats a narrowed grant as resolved; a
          grant whose key your `apps.<name>.permissions` grant again or
          revoke is left to them, with no directories added.
          Narrowing only removes access. It protects little for an app that
          also keeps a writable `xdg-config` or `~/.config`, which can point
          `xdg-documents` and `xdg-download` elsewhere through
          `user-dirs.dirs`. The cost is breakage for apps
          that open files by path on their own (photo and music libraries,
          folders opened by path, recent-file lists). The report marks each
          narrowed grant with `NOTE: narrowed`, and each broad grant it kept
          with `NOTE: not narrowed` and the reason. Per app:
          `apps.<name>.strictness`.
          See docs/security-tradeoffs.md 4.14.
        '';
      }
      // dflt [ "strictness" ] "flathub" null
    );

    permissionOrigins = mkOption (
      {
        type = types.bool;
        description = ''
          Record in each app's profile what every permission layer set: the
          Flathub entry, flatnix's base and overrides, your
          `apps.<name>` entries and the X11 policy. `flatnix permissions
          <appId>` then shows where each of the app's permissions comes
          from, and `flatnix permissions <appId> --nix` prints your
          `apps.<name>.permissions` list with the line that revokes each
          other grant. The record is informational: the launcher never
          reads it and no permission changes. Turning it on or off rebuilds
          every wrapper (the profiles change). Off (the default),
          `flatnix permissions` still lists the permissions, without their
          source when the app has more than one layer.
          See docs/configuration.md, "Where a permission comes from".
        '';
      }
      // dflt [ "permissionOrigins" ] false null
    );

    databaseMaxAgeDays = mkOption (
      {
        type = types.nullOr types.ints.positive;
        example = 30;
        description = ''
          Warn at evaluation time when the Flathub permission database
          (`database`) was generated more than this many days before the
          date of the nixpkgs you build with (from
          `lib.trivial.versionSuffix`, set by the nixpkgs flake). Evaluation
          never reads the clock, so a pure and an impure evaluation agree;
          `flatnix doctor` checks the same limit against the current date at
          run time. A database that old no longer describes the apps you install:
          permissions Flathub added or removed since then are missing. The
          report (${if isNixOS then "`system.build.flatnixReport`" else "`home.flatnixReport`"})
          always shows when the database was generated. Without a reference
          date (a nixpkgs that is not a flake) nothing is
          checked. `null` turns the check off. See `docs/updates.md`.
        '';
      }
      // dflt [ "databaseMaxAgeDays" ] 90 null
    );

    permissionChanges = {
      onActivation = mkOption (
        {
          type = types.bool;
          description = ''
            Print, when a new generation is activated
            (${
              if isNixOS then "`nixos-rebuild switch`, `test` and `dry-activate`" else "`home-manager switch`"
            }), the sandboxed apps whose permissions were added, widened,
            narrowed or removed compared with the running generation. The
            comparison reads the permission manifests of both generations
            (${
              if isNixOS then "`/etc/flatnix/permissions.json`" else "`<generation>/flatnix-permissions.json`"
            }), needs no network and never fails the activation.
            `flatnix-permissions-diff OLD NEW` shows the same for any two
            generations or a build result. See `docs/updates.md`.
          '';
        }
        // dflt [ "permissionChanges" "onActivation" ] true null
      );

      baseline = mkOption (
        {
          type = types.nullOr types.path;
          example = literalExpression "./flatnix-permissions.json";
          description = ''
            A permission manifest you reviewed (a copy of
            ${
              if isNixOS then "`/etc/flatnix/permissions.json`" else "`<generation>/flatnix-permissions.json`"
            }, kept with your configuration). At evaluation time, for every
            app in it whose base layer is a Flathub entry, the Flathub
            permissions in the current `database` are compared with the
            ones the baseline recorded, and every app whose Flathub entry
            changed or disappeared is listed (`baselineCheck`). This catches
            permission changes that a flatnix or database update brings
            before anything is built. It covers the Flathub layer only:
            changes of your own `apps.*` settings, of the app ID that a
            package resolves to and newly installed apps are shown at
            activation (`onActivation`) and by `flatnix-permissions-diff`.
            Refresh the file after reviewing the changes.
          '';
        }
        // dflt [ "permissionChanges" "baseline" ] null null
      );

      baselineCheck = mkOption (
        {
          type = types.enum [
            "warn"
            "error"
          ];
          description = ''
            What a Flathub permission change against `baseline` does:
            `warn` (an evaluation warning) or `error` (a failed assertion,
            for configurations that must not pick up new permissions
            unreviewed).
          '';
        }
        // dflt [ "permissionChanges" "baselineCheck" ] "warn" null
      );
    };

    exclude = mkOption {
      type = types.listOf (types.either types.str types.package);
      default = [ ];
      example = literalExpression ''[ "kitty" pkgs.thunderbird ]'';
      description = ''
        Never wrap these. Strings are package names; packages are compared by
        `lib.getName`. A string that matches no installed package has no
        effect, and evaluation warns about it. Listing a package that opts
        itself out (`passthru.flatnixSkip`) acknowledges it and silences
        its warning.
        ${lib.optionalString (!isNixOS) "Inside NixOS the NixOS list is appended."}
      '';
    };

    useBuiltinExcludes = mkOption (
      {
        type = types.bool;
        description = ''
          Apply the curated exclude list `lib/data/excludes.json`. Excluded
          packages run **unsandboxed**, including many apps that Flathub
          ships sandboxed. Categories:

          - terminal emulators
          - desktop shells, panels, notification daemons and portal backends
          - application launchers
          - file managers
          - editors and IDEs (VS Code and forks, the JetBrains IDEs, Sublime
            Text, Zed, Emacs, gVim and others)
          - FHS and game launchers (Lutris, Heroic, Bottles, itch, steam-run
            and others)
          - system administration tools (virt-manager, GNOME Boxes,
            Seahorse, GNOME Logs, GParted, OpenRGB, Solaar, pavucontrol-qt
            and others)
          - input methods, screen lockers, desktop appearance tools
          - Nix and Flatpak tooling

          `fhs.enable` can sandbox `buildFHSEnv` packages, but the FHS and
          game launchers stay excluded until each one is tested. Steam is not
          excluded and runs in FHS mode as `com.valvesoftware.Steam`.

          flatnix warns about installed editors, game launchers and
          administration tools excluded this way. List them in `exclude` to
          acknowledge, or in `extraPackagesToWrap` to sandbox them anyway.
        '';
      }
      // dflt [ "useBuiltinExcludes" ] true null
    );

    extraPackagesToWrap = mkOption {
      type = types.listOf types.package;
      default = [ ];
      description = ''
        Force-wrap these packages, ignoring the no-GUI and system-component
        heuristics, the built-in excludes, `passthru.flatnixSkip` and the
        shape of a flatnix wrapper that this configuration did not make (but
        not `exclude`). Packages are matched by `lib.getName`: the name of
        one of flatnix's own helper packages (`flatnix-migrate`) forces that
        helper too. They are
        also installed (added to ${if isNixOS then "`environment.systemPackages`" else "`home.packages`"}).
      '';
    };

    fhs.enable = mkOption (
      {
        type = types.bool;
        description = ''
          Wrap `buildFHSEnv` packages (a `passthru.fhsenv` root, such as
          `steam-run`) in FHS mode. flatnix builds the package's FHS root
          (`/usr`, `/lib*`, `/bin`, the root's own `/etc` entries, an
          `ld.so.cache` on a small writable tmpfs) inside its single sandbox.
          It never runs the package's own bubblewrap script and does not
          apply that script's options; each one is a report `CHECK`.
          Multi-arch roots get the `multiarch` seccomp filter, which, as in
          Flatpak, does not filter socket families (the report marks it; remove it
          with `apps.<name>.permissions = [ "--disallow=multiarch" ]`).

          The package's `unshare*`, `privateTmp`, `dieWithParent` and
          `chdirToPwd` settings are not read; flatnix's own namespaces apply.

          With `false`, every such package is passed through UNSANDBOXED
          (reason `fhs-disabled`), Steam included, and an evaluation warning
          names each one in `environment.systemPackages`,
          `users.users.*.packages` and `home.packages` (not one propagated
          by another package or wrapped with `wrapPackage`). To take a single package that does not work in
          FHS mode out of the sandbox, add it to `exclude` instead. The
          built-in excludes (Lutris, steam-run and others) apply either way.
        '';
      }
      // dflt [ "fhs" "enable" ] true null
    );

    fhs.x11 = mkOption (
      {
        type = types.enum [
          "policy"
          "declared"
        ];
        example = "declared";
        description = ''
          X11 for apps in FHS mode (`buildFHSEnv` packages) that declare
          both Wayland and X11 (docs/security-tradeoffs.md 2.4).

          - `"policy"` (default): the global `x11` policy applies to them
            as to every other app. Under `wayland-preferred` such an app
            keeps X11 only when the build shows that it is an X11-only
            client, which for an FHS app is often impossible: much of what
            it runs is downloaded at run time.
          - `"declared"`: under `wayland-preferred`, an FHS app keeps the
            X11 it declares, as with `apps.<name>.x11 = "flatpak"` for each
            of them. It never adds an X11 grant the app did not declare. It
            changes nothing for non-FHS apps, for `x11 = "flatpak"` or
            `"deny"`, or for an app whose `apps.<name>.x11` is set.

          X11 gives an app the input and windows of every other X11
          client, and together with the network it turns Landlock's
          abstract-socket scope off. The report marks each app that keeps
          X11 this way with `NOTE: X11 kept (fhs.x11 = declared)`
          (the same as under Flatpak).
        '';
      }
      // dflt [ "fhs" "x11" ] "policy" null
    );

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

    hardening.ioUring = mkOption (
      {
        type = ioUringType;
        example = "deny";
        description = ''
          io_uring in the sandboxes (docs/security-tradeoffs.md 1.5). seccomp
          cannot inspect the operations an app submits through io_uring, so
          the argument rules of Flatpak's filter do not apply to them.

          `allow`: as Flatpak, which does not filter io_uring.

          `deny`: a second, flatnix-only seccomp filter is stacked on top of
          Flatpak's (unchanged) one, so `io_uring_setup`, `io_uring_enter`
          and `io_uring_register` return `ENOSYS`, as on a kernel built
          without io_uring. Most programs fall back to other I/O. Programs
          that need io_uring fail (QEMU with `aio=io_uring`, some databases
          and storage tools). Applies to apps, command-line sandboxes and
          their Spawn sub-sandboxes; the report marks each sandbox with a
          `NOTE`. Per app: `apps.<name>.ioUring`; per tool:
          `cli.<name>.ioUring`.

          Recommended: `deny`, or the host-wide sysctl
          `boot.kernel.sysctl."kernel.io_uring_disabled" = 2`, which turns
          io_uring off for every process on the machine.
        '';
      }
      // dflt [ "hardening" "ioUring" ] "allow" null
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
          Flatpak does) and prints a warning naming the privileged globals
          (screen capture, clipboard, input injection, ...) that socket
          gives the app, if it offers any (docs/security-tradeoffs.md 2.3);
          `require` refuses to start without it; `off` always binds the raw
          socket, without a warning. Under `auto`, an app with
          `allowUserNamespaces` that gets the raw socket also starts with a
          warning: with `chroot` it can hide or forge its app ID towards a
          compositor that identifies clients by `/.flatpak-info`. `auto`
          protects such apps only where the compositor offers the protocol;
          `require` guarantees it (docs/security-tradeoffs.md 1.1).
          The setting applies to every app: `require` stops every app with
          Wayland access on compositors without the protocol (Mutter/GNOME,
          Weston, Wayfire, Cage, gamescope) and in X11 sessions; set it only
          when every session you use supports the protocol.
        '';
      }
      // dflt [ "wayland" "securityContext" ] "auto" null
    );

    x11 = mkOption (
      {
        type = x11Type;
        description = ''
          X11 policy (docs/wayland-only.md). Per app: `apps.<name>.x11`.

          `flatpak`: the permissions as declared.

          `wayland-preferred`: an app that declares Wayland
          (`--socket=wayland`, also conditionally) gets no X11 while the
          session has a Wayland display. Its `x11` grant becomes
          `fallback-x11`, so it still gets X11 on a session without Wayland.
          Only an X11-only client keeps its X11 as declared (report
          `NOTE: X11 kept`). That needs all three: nothing the app runs
          carries xdg-shell client code, that search was complete, and a
          program it runs, a file of that program's package or a library it
          links directly imports an X11 connection call (`XOpenDisplay`,
          `xcb_connect`, the X Toolkit's). In every unclear case X11 is
          removed (fail-closed). An app that declares Wayland and needs X11
          anyway (a Python or Java app the build cannot see through, a
          toolkit whose Wayland backend is present but unused) then has no
          window on a Wayland session. The report marks every rewritten app
          (`CHECK` when it may show no window), and `apps.<name>.x11 = "flatpak"` keeps its X11. Apps
          without Wayland keep X11 (the report flags them). The policy never
          adds Wayland (grant it with `apps.<name>.permissions`). For an app
          that shares the network, withholding X11 needs Landlock (see
          `landlock`): without it the X server's abstract socket stays
          reachable and the launcher only warns. "The session has a Wayland
          display" is Flatpak's test of `$WAYLAND_DISPLAY` (`wayland-0` when
          unset): an app started from an environment without the session's
          `WAYLAND_DISPLAY` on a compositor listening on `wayland-1` gets
          X11, and the launcher warns, naming the live socket and how to
          import the variable (docs/security-tradeoffs.md 2.1).

          `deny`: no app gets the X11 socket or `DISPLAY`. X11-only apps do
          not start, and apps that share the network refuse to start without
          Landlock (`landlock = "auto"` acts as `"require"` for them).

          Not covered: an X server that listens on TCP (`-listen tcp`,
          `ssh -X`) stays reachable for apps with the network, and an app
          that can also read the X authority cookie (home or host access)
          gets X11 there. The report marks such apps, and the launcher warns
          at start when something listens on TCP ports 6000 to 6063.
        '';
      }
      // dflt [ "x11" ] "wayland-preferred" null
    );

    landlock = mkOption (
      {
        type = landlockType;
        description = ''
          Landlock IPC scoping (Linux 6.12+, Landlock ABI 6): the sandbox
          cannot connect to abstract unix sockets created outside it (the X
          server's, other sandboxes', host services') nor signal processes
          outside it. Stricter than Flatpak. `auto` uses it when the kernel
          supports it, `require` refuses to start without it, `off` never
          uses it. An app that is granted X11 and shares the network only
          gets the signal scope (libxcb cannot fall back from a refused
          abstract X11 socket). Without Landlock a network app can reach the
          X server's abstract socket even when the X11 policy withholds X11,
          and so can a CLI sandbox with `network`; the launcher warns then
          (for a CLI sandbox not with `"off"`). On Linux 6.12 or later, where upstream
          Landlock has ABI 6, `auto` also warns at each launch without it and names the
          cause (not in `lsm=`, not built in, or blocked by seccomp); on
          older kernels it logs at debug level only. `off` is silent at
          launch; the report marks every app that shares the network and has
          `off` with a NOTE. `require` refuses to start on an older or
          rescue kernel too, including the old kernel that keeps running
          after a switch until the reboot. On NixOS, evaluation warns when
          the configured kernel is 6.12 or later and the last `lsm=` in
          `boot.kernelParams` leaves out `landlock`; a configured kernel
          older than 6.12 gets a CHECK in the report instead. To check:
          `cat /sys/kernel/security/lsm`, and `FLATNIX_DEBUG=1 <app>` prints
          `landlock: ABI N, scoped ...`. Per app: `apps.<name>.landlock`;
          per CLI sandbox: `cli.<name>.landlock`.
        '';
      }
      // dflt [ "landlock" ] "auto" null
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
        description = "Expose the document portal (`$XDG_RUNTIME_DIR/doc/by-app/<appId>`) and forward files opened through the app's desktop entry.";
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
          Experimental (see "Per-user permission overrides (`flatpak
          override`, Flatseal)" in docs/roadmap-v2.md): at every launch, merge
          `/etc/flatnix/overrides/{global,<appId>}` and
          `~/.local/share/flatnix/overrides/{global,<appId>}` (the
          `flatpak override` keyfile format) over the profile's permissions.
          The files can grant as well as restrict. The user directory is
          hidden from every sandbox whether or not this is enabled; an app
          with read-write `home` or `xdg-data` can still replace a parent
          directory and plant files there (the "Limit of the mask" item of
          "flatnix design" in docs/roadmap-v2.md), so enable this only if no sandboxed app you
          distrust has such a grant.
        '';
      }
      // dflt [ "runtimeOverrides" ] false null
    );

    imperativeRun.enable = mkOption (
      {
        type = types.bool;
        description = ''
          Enable `flatnix run <installable> [-- args]` (docs/configuration.md,
          "Running a package imperatively"): build the flake output with
          this configuration's builder and global settings and run it
          sandboxed, where `nix run` would run it unsandboxed. The run gets
          the strict profile and the app ID `org.flatnix.run.<pname>`; no
          `apps.<name>` entry applies and no Flathub entry is taken from the
          package's own files. `flatnix run --app-id <id>` names the app ID
          (and with a Flathub entry, its permissions). Installs a small Nix
          file (${
            if isNixOS then
              "`/etc/flatnix/wrap.nix`"
            else
              "`$XDG_DATA_HOME/flatnix/wrap.nix`, standalone only: inside NixOS the system's setting serves `flatnix run`"
          }) that refers to the nixpkgs source this configuration is built
          with, so the closure grows by that source. Evaluating the flake
          runs its Nix code in pure mode, as `nix run` does
          (docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7).
        '';
      }
      // dflt [ "imperativeRun" "enable" ] false null
    );

    notifyBlocked = mkOption (
      {
        type = types.bool;
        example = true;
        description = ''
          Send a desktop notification when the session bus proxy refuses an
          app a D-Bus name: a call to a name it may not see, or a request to
          own a name it may not own. The notification names the app and the
          name and shows the line of Nix configuration that would grant it;
          flatnix never adds that line for you. Names that run code or inject
          input on the host (docs/security-tradeoffs.md 4.3) and portal names
          that the `dynamicLauncher` and `spawn` settings withhold get an
          explanation instead of a line. Each name is notified once per
          launch, at most five times per launch and not more often than
          every five seconds. Off while `FLATNIX_LOG_DBUS` is set. Per app:
          `apps.<name>.notifyBlocked`. See docs/configuration.md,
          "Notifications for refused D-Bus names".
        '';
      }
      // dflt [ "notifyBlocked" ] false null
    );

    dconf.enable = mkOption (
      {
        type = types.bool;
        description = ''
          Give each GUI app the host's dconf defaults and locks for its own
          settings path (its app ID with `.` as `/`) and the `paths` of its
          `[X-DConf]` entry, at `/etc/glib-2.0/settings/{defaults,locks}`,
          and on its first start copy the user's dconf values under its
          `migrate-path` into `~/.var/app/<appId>/config/glib-2.0/settings/keyfile`,
          as Flatpak does (`flatpak_run_add_dconf_args`). GLib's keyfile
          settings backend, which apps without access to dconf use in a
          sandbox, reads these files. The launcher reads the user's whole
          dconf database to do this; the app gets only values under its own
          path. Off by default; see "dconf defaults, locks and
          `migrate-path`" in docs/security-tradeoffs/04-identity-permissions-and-data.md.
        '';
      }
      // dflt [ "dconf" "enable" ] false null
    );

    flatpakShim.enable = mkOption (
      {
        type = types.nullOr types.bool;
        description = ''
          Install flatnix's `flatpak` shim first in `PATH` (docs/architecture.md
          6.15). xdg-desktop-portal's Background portal (autostart) and
          DynamicLauncher portal (app-installed launchers) write command lines
          `flatpak run [--command=…] <appId> …`. For the app ID of an
          installed flatnix app the shim starts the flatnix app (its profile
          from a store-backed index, the arguments only as the sandboxed
          command's arguments). It passes every other call to the real
          `flatpak` with its arguments unchanged. Without a real flatpak it
          answers `flatpak ps` and `flatpak kill` for flatnix instances
          itself.

          `null` (default): ${
            if isNixOS then
              ''
                on, unless `services.flatpak.enable` is set: next to a system
                Flatpak it is off and a warning says what that costs
                (autostart and app-installed launchers of flatnix apps do
                not start, and the real Flatpak runs their lines without
                the shim's checks). `true` puts it in front of the
                system's flatpak, `false` turns it off without a warning.''
            else
              ''
                inside NixOS the NixOS setting decides (the system installs
                the shim for every user and indexes Home Manager's packages
                too). Standalone: installed, but if a host `flatpak` is
                found (in `PATH`, `/run/current-system/sw/bin`, `/usr/local/bin`,
                `/usr/bin`, `/bin`) it
                passes every call to it unchanged and activation prints a
                warning saying what that costs. `true`: the shim also
                serves flatnix apps next to a host Flatpak; `false`: not
                installed. When it serves flatnix apps, activation also
                warns if the systemd user manager's `PATH` does not find it
                first.''
          }
        '';
      }
      // dflt [ "flatpakShim" "enable" ] null null
    );
    flatpakShim.active = mkOption {
      type = types.bool;
      readOnly = true;
      description = ''
        Read-only: whether the `flatpak` shim serves flatnix apps (`enable`
        on and `flatpakShim.enable` resolved to on). ${
          if isNixOS then
            ""
          else
            ''
              Standalone Home Manager with `flatpakShim.enable = null`:
              `true`, but a host flatpak found at run time takes every
              call (activation warns).''
        }
      '';
    };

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
                  warning says what that affects (see "Mode A next to a
                  system Flatpak" in docs/spawn.md). Set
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
                  that affects (see "Mode A next to a system Flatpak" in
                  docs/spawn.md). Set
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
            `none` (default: Spawn requests exit 125), `sandbox`
            (sub-sandboxes, each strictly narrower than its caller) or `all`
            (also relaunches; Flatpak parity). Grant Spawn per app instead:
            Flatpak has no permission for it, so nothing tells which app
            needs it, and relaunches (`all`, e.g. Steam's pressure-vessel)
            in particular (see "Who may spawn what" in docs/spawn.md).
            `all` gives an evaluation warning; the report's `Spawn:` line
            names any level other than `none`.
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
          Flatpak: see "Mode A next to a system Flatpak" in docs/spawn.md).
          Features that depend on Spawn read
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
      yielded = mkOption {
        type = types.bool;
        readOnly = true;
        description = ''
          Read-only: whether Spawn is off because the NixOS module gave way
          to `services.flatpak` (neither `interceptFlatpakPortal` nor an
          explicit `spawn.enable` set; "Mode A next to a system Flatpak" in
          docs/spawn.md). The report carries it as `spawn.yielded`, which
          `flatnix doctor` reads; `status` is the same for people.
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
          # absolute: flatnix-spawn execs it as given, never through PATH
          type = types.nullOr (types.strMatching "/.*");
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

    chromiumSandbox =
      let
        modeDoc = ''
          `zypak`: wrapped, and Chromium's own sandbox is kept through zypak
          and Spawn sub-sandboxes (needs Spawn, `spawn.available`; an
          evaluation error otherwise). `disabled`: wrapped, Chromium's own sandbox switched
          off (`ELECTRON_DISABLE_SANDBOX=1` / `--no-sandbox`); renderers are
          isolated only by the flatnix sandbox. `unsandboxed-app`: not
          wrapped at all (build-time passthrough, reason
          `chromium-own-sandbox`), so Chromium's own sandbox works on the
          host; the report marks it `CHECK`. `null` (default): automatic,
          see "Policy and option" in docs/spawn.md.
        '';
      in
      {
        browsers = mkOption (
          {
            type = types.nullOr chromiumSandboxType;
            description = ''
              Chromium-family browsers (Chromium, Chrome, Brave, Edge,
              Vivaldi, ...). ${modeDoc} Automatic: `zypak` when
              `spawn.available`, else `unsandboxed-app` (e.g. with
              `services.flatpak.enable` and no `spawn.interceptFlatpakPortal`).
            '';
          }
          // dflt [ "chromiumSandbox" "browsers" ] null null
        );
        electron = mkOption (
          {
            type = types.nullOr chromiumSandboxType;
            description = ''
              Electron apps. ${modeDoc} Automatic: `zypak` when
              `spawn.available`, else `disabled`.
            '';
          }
          // dflt [ "chromiumSandbox" "electron" ] null null
        );
      };

    zypakPackage =
      pkgOpt "zypakPackage" ../zypak/package.nix "zypak/package.nix"
        "zypak (with flatnix's entry into it) for apps in zypak mode (see \"Package\" in docs/spawn.md).";

    hostTheming = mkOption (
      {
        type = types.bool;
        description = ''
          Make sandboxed apps follow the host's theme. This is a flatnix
          extension: Flatpak shows none of this, and `false` gives Flatpak's
          behaviour. Per app: `apps.<name>.hostTheming`.

          At every launch, flatnix mounts read-only:

          - the GTK themes and KDE colour schemes of the system profile and
            the user's Nix profiles (one theme directory or file each, never
            the profile), and the same from `$XDG_DATA_HOME`, `~/.themes` and
            `~/.icons`. Each entry is resolved on the host; symlinks are
            followed only into the store or those theme directories.
          - the host's `$XDG_CONFIG_HOME/gtk-3.0` and `gtk-4.0`
            (`settings.ini`, `gtk.css`; not `bookmarks` and `servers`), over
            the app's own `~/.var/app/<appId>/config/gtk-{3,4}.0` inside the
            sandbox.
          - `$XDG_CONFIG_HOME/kdeglobals`.
          - for Qt apps, the Qt platform-theme and style plugins that the
            host's `QT_QPA_PLATFORMTHEME`, `QT_STYLE_OVERRIDE` and the
            platform theme's configuration select (an app's own environment
            only narrows that), with the `$XDG_CONFIG_HOME/<key>` and
            `share/<key>` directories named like the chosen plugins' keys.
            They are taken from the store paths behind the host's Nix
            profiles (with their closures), and only when linked against the
            qtbase build in the app's closure.

          Entries outside the store are bound by fd, opened without following
          symlinks. `XCURSOR_PATH` covers the mounted icon directories. The
          only write on the host is an empty mount point
          `~/.var/app/<appId>/config/<dir>`.
        '';
      }
      // dflt [ "hostTheming" ] true null
    );

    hostClosureFallback = mkOption (
      {
        type = types.enum [
          "nix-store"
          "none"
        ];
        description = ''
          Launcher behaviour for a host store path (GPU drivers, fonts and
          others) that is not in the host closure index: `nix-store` runs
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

    cli = mkOption {
      type = types.attrsOf cliType;
      default = { };
      example = literalExpression ''
        {
          my-agent = {
            package = pkgs.some-agent;
            network = true;
            extraPackages = [ pkgs.git ];
          };
        }
      '';
      description = ''
        Sandboxes for command-line tools (docs/cli-sandbox.md), independent
        of `enable`. Each entry installs its programs as wrappers that run
        them in a sandbox with the project directory (read-write), a private
        home `~/.var/cli/<name>` as `$HOME` (the tool keeps its
        configuration, state and login there) and nothing else of your home,
        no desktop session and no network unless granted. Also installs
        `flatnix-shell`, which starts a shell or command in an entry's
        sandbox. The entry name must match `[A-Za-z_][A-Za-z0-9_-]{0,63}`.
      '';
    };

    cliShell.default = mkOption {
      type = types.nullOr types.str;
      default = null;
      description = ''
        The `cli` entry `flatnix-shell` uses without `-s NAME` (when there
        is more than one).
      '';
    };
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

    warnHostX11Exposure = mkOption {
      type = types.bool;
      default = true;
      description = ''
        Warn at evaluation when a host option makes X11 reachable over TCP,
        where sandboxed apps that share the network can connect to it under
        every `x11` mode: `services.openssh.settings.X11Forwarding = true`
        with `services.openssh.enable`, or `-listen tcp` in
        `services.xserver.displayManager.xserverArgs` with
        `services.xserver.enable`. Xorg reads them in order and a later
        `-nolisten tcp` turns it off; NixOS adds one after the user's
        arguments unless `services.xserver.enableTCP = true`, so neither
        option alone opens a listener or warns. It warns when flatnix wraps
        GUI apps, Home Manager users' apps or cli sandboxes. `false`
        silences this warning only:
        the report still marks the apps that could use such a display, and
        the launcher still warns at start when it finds a listener on TCP
        ports 6000 to 6063. Home Manager cannot see these host options and
        has no such warning. See `docs/security-tradeoffs.md` 2.2.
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
