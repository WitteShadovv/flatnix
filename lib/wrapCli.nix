# SPDX-License-Identifier: GPL-3.0-or-later
#
# Sandboxes for command-line tools (docs/cli-sandbox.md): one derivation per
# `security.flatnix.cli.<name>` entry, built by `flatnix-mkprofile wrap-cli`.
# Nothing here knows any particular tool: the profile is the empty base
# context plus the entry's own options.
{
  lib,
  pkgs,
  mkprofile,
  flatnix-run,
  seccomp-filters,
  shared,
}:
let
  inherit (shared)
    defaultTools
    defaultHostClosures
    checkProfileNames
    normBinds
    closureRoots
    flatpakArch
    bash
    coreutils
    xdgUtils
    ;

  outputsToInstallOf =
    p:
    let
      outs = p.outputs or [ "out" ];
      oti = p.meta.outputsToInstall or [ (builtins.head outs) ];
    in
    if p.outputSpecified or false then
      [ p.outputName ]
    else
      builtins.filter (o: builtins.elem o outs) oti;

  mainProgramOf = p: p.meta.mainProgram or (lib.getName p);

  # One bind entry with the defaults of the option type.
  normBind =
    {
      src,
      dest ? null,
      mode ? "ro",
      optional ? false,
      create ? false,
      readOnly ? [ ],
    }:
    {
      inherit
        src
        dest
        mode
        optional
        create
        readOnly
        ;
    };

  # wrapCli { name; package ? null; ... } (docs/cli-sandbox.md 6.1). The
  # result is the wrapper (hiPrio, so that it shadows an unwrapped copy of
  # the package elsewhere in the profile) with passthru `profile` (the
  # profile path, for flatnix-shell) and `shellPath`.
  wrapCli =
    args@{
      name,
      package ? null,
      programs ? null,
      extraPackages ? [ ],
      shell ? pkgs.bashInteractive,
      projectDir ? "cwd",
      projectRootMarkers ? [ ],
      projectReadOnly ? [ ],
      protectHostExecuted ? import ./cli-host-executed.nix,
      homePerProject ? false,
      network ? false,
      # null, "host", "no-loopback" or "no-lan" (docs/cli-sandbox.md 5.7)
      networkMode ? null,
      portals ? false,
      binds ? [ ],
      env ? { },
      envPassthrough ? [ ],
      inheritPath ? false,
      nixStore ? "closure",
      allowNixDaemon ? false,
      nixDaemonTrust ? "untrusted",
      nixPackage ? null,
      allowSshAgent ? false,
      allowUserNamespaces ? false,
      permissions ? [ ],
      hostClosures ? defaultHostClosures,
      tools ? { },
      options ? { },
      # internal (`rewrap` below): the priority an override gave the package
      flatnixPriority ? null,
    }:
    let
      outs = if package == null then [ ] else outputsToInstallOf package;
      extra = extraPackages ++ lib.optional (allowNixDaemon && nixPackage != null) nixPackage;
      shellPath = "${lib.getExe shell}";
      spec = {
        specVersion = 1;
        inherit
          name
          programs
          network
          networkMode
          portals
          allowSshAgent
          allowUserNamespaces
          permissions
          env
          envPassthrough
          ;
        package =
          if package == null then
            null
          else
            {
              inherit (package) name;
              pname = package.pname or null;
              version = package.version or null;
              mainProgram = package.meta.mainProgram or null;
              outputs = lib.genAttrs outs (o: "${package.${o}}");
            };
        extraPackages = map (p: "${lib.getBin p}") extra;
        shell = shellPath;
        cli = {
          inherit
            projectDir
            projectRootMarkers
            projectReadOnly
            protectHostExecuted
            homePerProject
            inheritPath
            nixStore
            allowNixDaemon
            nixDaemonTrust
            ;
          # the `nix` of the untrusted daemon proxy (docs/cli-sandbox.md
          # 5.9): the builder checks that it runs one
          nixDaemonNix =
            if allowNixDaemon && nixPackage != null then "${lib.getBin nixPackage}/bin/nix" else null;
          binds = normBinds "cli.${name}.binds" normBind binds;
        };
        launcher = "${flatnix-run}/bin/flatnix-run";
        wrapperShell = pkgs.runtimeShell;
        fhs = {
          binSh = "${bash}/bin/sh";
          usrBinEnv = "${coreutils}/bin/env";
        };
        extraPath = [
          "${xdgUtils}/bin"
          "${coreutils}/bin"
          "${bash}/bin"
        ];
        closureRoots = map toString closureRoots;
        profileDefaults = {
          hostClosures = defaultHostClosures // checkProfileNames "cli.${name}." "hostClosures" hostClosures;
          seccomp.filtersDir = "${seccomp-filters}";
          tools =
            defaultTools
            // checkProfileNames "cli.${name}." "tools" tools
            // {
              waylandSecurityContext = "builtin";
            }
            # pasta (passt) only for a private network mode, so that the
            # default leaves every wrapper's spec as it was
            // lib.optionalAttrs (network && networkMode != null && networkMode != "host") {
              pasta = "${pkgs.passt}/bin/pasta";
            };
          flatpakInfo = {
            runtime = "runtime/org.flatnix.Platform/${flatpakArch}/${lib.trivial.release}";
            branch = "stable";
            arch = flatpakArch;
            flatpakVersion = pkgs.flatpak.version;
          };
          options = checkProfileNames "cli.${name}." "options" options;
        };
      };
      drv = derivation {
        name = "flatnix-cli-${name}";
        system = pkgs.stdenv.buildPlatform.system;
        builder = "${mkprofile}/bin/flatnix-mkprofile";
        args = [ "wrap-cli" ];
        __structuredAttrs = true;
        allowSubstitutes = false;
        preferLocalBuild = true;
        exportReferencesGraph.closure =
          map (o: "${package.${o}}") outs
          ++ spec.extraPackages
          ++ [ "${shell}" ]
          ++ map toString closureRoots;
        flatnix = spec;
      };
      appId = "org.flatnix.cli.${name}";
      # `override`, `overrideAttrs` and `overrideDerivation` of the wrapper
      # (docs/cli-sandbox.md, Outputs): a module that takes the wrapper as
      # its `package` and calls `package.override` gets the overridden
      # original wrapped again with the same entry, never the plain
      # package. What the overridden package says about itself
      # (flatnixSkip, its name) changes nothing: wrapCli reads neither.
      # `override` keeps the original's argument names (lib.functionArgs),
      # which modules read to choose what to pass. Each is evaluated only
      # when used.
      # lib.setPrio, lowPrio and hiPrio call `overrideAttrs` to change
      # meta.priority: a priority the override gives the package becomes
      # the wrapper's, kept through later overrides (`flatnixPriority`,
      # internal). Otherwise the wrapper keeps its own (hiPrio by
      # default). A priority the package already had is not a change.
      rewrap =
        p:
        let
          prio = p.meta.priority or null;
        in
        wrapCli (
          args
          // {
            package =
              if
                (package.outputSpecified or false) && !(p.outputSpecified or false) && p ? ${package.outputName}
              then
                p.${package.outputName}
              else
                p;
            flatnixPriority =
              if prio != null && prio != (package.meta.priority or null) then prio else flatnixPriority;
          }
        );
      overriders = lib.optionalAttrs (package != null) (
        lib.optionalAttrs (package ? override) {
          override = lib.mirrorFunctionArgs package.override (a: rewrap (package.override a));
        }
        // lib.optionalAttrs (package ? overrideAttrs) {
          overrideAttrs = f: rewrap (package.overrideAttrs f);
        }
        // lib.optionalAttrs (package ? overrideDerivation) {
          overrideDerivation = f: rewrap (package.overrideDerivation f);
        }
      );
    in
    # the overriders after setPrio: lib.addMetaAttrs calls a package's
    # overrideAttrs when it has one
    lib.setPrio (if flatnixPriority == null then -10 else flatnixPriority) (
      drv
      // {
        flatnixWrapped = true;
        flatnixCli = {
          inherit name appId shellPath;
          profile = "${drv}/share/flatnix/${appId}.profile.json";
        };
        meta = lib.optionalAttrs (package != null) {
          mainProgram = mainProgramOf package;
          description = "${package.name or name} in a flatnix cli sandbox";
        };
      }
    )
    // overriders;

  # flatnix-shell [-s NAME] [DIR] [-- CMD...] for a set of wrapCli results
  # (docs/cli-sandbox.md 5.11): a generated script, no host state. --help
  # goes to stdout (exit 0), usage errors to stderr (exit 125, as
  # flatnix-run); bash and zsh complete the sandbox names of this build.
  mkCliShell =
    {
      entries,
      default ? null,
    }:
    let
      names = builtins.attrNames entries;
      namesWords = lib.escapeShellArg (lib.concatStringsSep " " names);
      # the names the completions offer (the modules allow no others)
      plainNames = builtins.filter (n: builtins.match "[A-Za-z0-9_-]+" n != null) names;
      dflt =
        if default != null then
          default
        else if builtins.length names == 1 then
          builtins.head names
        else
          "";
      cases = lib.concatMapStrings (n: ''
        ${lib.escapeShellArg n})
          profile=${lib.escapeShellArg entries.${n}.flatnixCli.profile}
          shell=${lib.escapeShellArg entries.${n}.flatnixCli.shellPath}
          ;;
      '') names;
      script = pkgs.writeShellScriptBin "flatnix-shell" ''
        # flatnix-shell: run a shell (or CMD) in a flatnix cli sandbox.
        usage() {
          echo "usage: flatnix-shell [-s|--sandbox NAME] [DIR] [-- CMD [ARG...]]"
          echo "       flatnix-shell --help | --version"
          echo "sandboxes: "${namesWords}
        }
        # a usage error: the message and the usage on stderr, exit 125
        bad() {
          echo "flatnix-shell: $1" >&2
          usage >&2
          exit 125
        }
        name=${lib.escapeShellArg dflt}
        dir=
        while [ $# -gt 0 ]; do
          case "$1" in
            -s|--sandbox)
              [ $# -ge 2 ] || bad "$1 needs a sandbox name"
              name=$2; shift 2 ;;
            --sandbox=*) name=''${1#--sandbox=}; shift ;;
            -h|--help) usage; exit 0 ;;
            --version) echo ${lib.escapeShellArg "flatnix-shell ${flatnix-run.version or "unknown"}"}; exit 0 ;;
            --) shift; break ;;
            -*) bad "unknown option '$1'" ;;
            *)
              if [ -n "$dir" ]; then bad "more than one DIR: '$dir' and '$1'"; fi
              dir=$1; shift ;;
          esac
        done
        case "$name" in
        ${cases}
          "") bad "several sandboxes exist, choose one with -s NAME" ;;
          *) bad "no cli sandbox named '$name'" ;;
        esac
        if [ $# -eq 0 ]; then set -- "$shell"; fi
        if [ -n "$dir" ]; then
          exec ${flatnix-run}/bin/flatnix-run --profile "$profile" --project "$dir" -- "$@"
        fi
        exec ${flatnix-run}/bin/flatnix-run --profile "$profile" -- "$@"
      '';
      # static completions: the options, the sandbox names after -s, a
      # directory, and after `--` a command
      bashCompletion = pkgs.writeText "flatnix-shell.bash" ''
        _flatnix_shell() {
          local cur=''${COMP_WORDS[COMP_CWORD]} prev=''${COMP_WORDS[COMP_CWORD-1]} i
          for ((i = 1; i < COMP_CWORD; i++)); do
            if [[ ''${COMP_WORDS[i]} == -- ]]; then
              if ((i == COMP_CWORD - 1)); then
                mapfile -t COMPREPLY < <(compgen -c -- "$cur")
              else
                compopt -o default
                COMPREPLY=()
              fi
              return
            fi
          done
          case $prev in
            -s | --sandbox)
              mapfile -t COMPREPLY < <(compgen -W ${lib.escapeShellArg (toString plainNames)} -- "$cur")
              return
              ;;
          esac
          if [[ $cur == -* ]]; then
            mapfile -t COMPREPLY < <(compgen -W '-s --sandbox -h --help --version --' -- "$cur")
          else
            compopt -o dirnames
            mapfile -t COMPREPLY < <(compgen -d -- "$cur")
          fi
        }
        complete -F _flatnix_shell flatnix-shell
      '';
      zshCompletion = pkgs.writeText "_flatnix-shell" ''
        #compdef flatnix-shell
        _arguments -s -S \
          '(-s --sandbox)'{-s+,--sandbox=}'[the cli sandbox]:sandbox:(${lib.concatStringsSep " " plainNames})' \
          '(- *)'{-h,--help}'[show the usage]' \
          '(- *)--version[show the version]' \
          '1::project directory:_directories' \
          '*::command:_normal'
      '';
    in
    pkgs.runCommand "flatnix-shell"
      {
        nativeBuildInputs = [ pkgs.installShellFiles ];
        meta.mainProgram = "flatnix-shell";
      }
      ''
        mkdir -p $out/bin
        ln -s ${script}/bin/flatnix-shell $out/bin/flatnix-shell
        installShellCompletion --cmd flatnix-shell \
          --bash ${bashCompletion} --zsh ${zshCompletion}
      '';
  # The cli section of the report (docs/cli-sandbox.md 6.1), built by
  # `flatnix-mkprofile cli-report`: `entries` = [ { name; appId; package;
  # grants; spec; } ], `grants` the lines known at evaluation time, `spec`
  # what the CHECKs of the generic classifiers read ({ name; permissions;
  # allowUserNamespaces; cli.binds; }). `out` holds report.txt and
  # report.json; the `txt` output is report.txt alone.
  cliReport =
    entries:
    derivation {
      name = "flatnix-cli-report";
      system = pkgs.stdenv.buildPlatform.system;
      builder = "${mkprofile}/bin/flatnix-mkprofile";
      args = [ "cli-report" ];
      outputs = [
        "out"
        "txt"
      ];
      __structuredAttrs = true;
      preferLocalBuild = true;
      allowSubstitutes = false;
      flatnix = { inherit entries; };
    };
in
{
  inherit wrapCli mkCliShell cliReport;
}
