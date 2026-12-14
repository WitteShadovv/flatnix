# SPDX-License-Identifier: GPL-3.0-or-later
#
# Checks for lib/ (wrapPackage & co). Every attribute is a derivation that
# builds a wrapper and verifies it (lib/tests/check_wrapper.py), or runs the
# mkprofile unit tests. `all` depends on every check.
#
#   nix build --impure --expr 'import ./lib/tests { pkgs = import <nixpkgs> {}; }' -A all
#
# The launcher is a stub by default (these tests only exercise the wrapper
# builder; the stub fails closed with exit 126 if anything runs it).
{
  pkgs,
  lib ? pkgs.lib,
  flatnix-run ? pkgs.writeShellScriptBin "flatnix-run" ''
    echo "flatnix-run (test stub): refusing to run" >&2
    exit 126
  '',
  seccomp-filters ? pkgs.callPackage ../../seccomp/filters.nix { },
  database ? pkgs.callPackage ../../db { },
}:
let
  fl = import ../. {
    inherit
      pkgs
      flatnix-run
      seccomp-filters
      database
      ;
  };
  schema = ../../launcher/profile.schema.json;
  examples = ../../docs/examples;
  # The swayimg store path the docs example was generated with (another
  # nixpkgs revision): the package directory of its command.
  # The docs examples were generated with the flake's own nixpkgs revision.
  # Map their store paths (the app's package directory, then the sandbox
  # helpers after the app's bin in command.path, in wrapPackage.nix's extraPath
  # order) to this nixpkgs' packages, so the comparison holds on any nixpkgs
  # (CI also tests nixos-26.11).
  exampleReplace =
    file: pkg:
    let
      ex = lib.importJSON (examples + "/${file}");
    in
    lib.listToAttrs (
      lib.zipListsWith (old: new: lib.nameValuePair (dirOf old) "${new}") (lib.tail ex.command.path) [
        pkgs.flatpak-xdg-utils
        pkgs.coreutils
        pkgs.bash
      ]
    )
    // lib.optionalAttrs (ex ? tools) {
      ${dirOf (dirOf ex.tools.bwrap)} = "${pkgs.bubblewrap}";
      ${dirOf (dirOf ex.tools.xdgDbusProxy)} = "${pkgs.xdg-dbus-proxy}";
    }
    // {
      ${dirOf (dirOf (builtins.head ex.command.default))} = "${pkg}";
    };
  py = pkgs.python3.withPackages (ps: [ ps.jsonschema ]);
  mkprofileLib = "${fl.mkprofile}/lib/flatnix-mkprofile";
  launcherPath = "${flatnix-run}/bin/flatnix-run";

  outputsOf = drv: lib.genAttrs (drv.outputs or [ "out" ]) (o: "${drv.${o}}");

  check =
    name: wrapper: original: expect:
    let
      case = pkgs.writeText "flatnix-case-${name}.json" (
        builtins.toJSON {
          inherit name expect;
          wrapper = outputsOf wrapper;
          original = outputsOf original;
          launcher = launcherPath;
          # the launcher runs outside the sandbox (architecture.md 5.8)
          forbiddenInClosure = [ "${flatnix-run}" ];
        }
      );
    in
    pkgs.runCommand "flatnix-lib-check-${name}" { nativeBuildInputs = [ py ]; } ''
      python3 -I -B ${./check_wrapper.py} ${mkprofileLib} ${schema} ${case}
      touch $out
    '';

  # ---------------------------------------------------------------- fixtures
  desktop =
    {
      id,
      exec,
      extra ? "",
    }:
    ''
      mkdir -p $out/share/applications
      cat > $out/share/applications/${id}.desktop <<'EOF'
      [Desktop Entry]
      Type=Application
      Name=${id}
      Exec=${exec}
      ${extra}
      EOF
    '';
  script = name: ''
    mkdir -p $out/bin
    printf '#!/bin/sh\necho ${name}\n' > $out/bin/${name}
    chmod +x $out/bin/${name}
  '';

  # Unmatched app with a valid reverse-DNS desktop ID -> own-id + strict.
  fakeOwnId = pkgs.runCommand "fake-ownid-1.0" { } (
    script "fakeapp"
    + desktop {
      id = "io.example.FakeApp";
      exec = "fakeapp %f";
      extra = "MimeType=text/x-fake;";
    }
  );
  # Electron apps (architecture.md 8.3): a bundled chrome-sandbox helper in
  # the app's own output, or an electron package in its closure.
  fakeElectronBundled = pkgs.runCommand "fake-electron-bundled-1.0" { } (
    script "elbundled"
    + desktop {
      id = "io.example.ElBundled";
      exec = "elbundled";
    }
    + ''
      mkdir -p $out/lib/elbundled
      touch $out/lib/elbundled/chrome-sandbox
    ''
  );
  fakeElectronRuntime = pkgs.runCommand "electron-99.0.0" { } ''
    mkdir -p $out/bin
    printf '#!/bin/sh\n' > $out/bin/electron
  '';
  fakeElectronApp = pkgs.runCommand "fake-electron-app-1.0" { } (
    desktop {
      id = "io.example.ElApp";
      exec = "elapp";
    }
    + ''
      mkdir -p $out/bin
      printf '#!/bin/sh\nexec ${fakeElectronRuntime}/bin/electron "$@"\n' > $out/bin/elapp
      chmod +x $out/bin/elapp
    ''
  );
  # Chromium-family browser (architecture.md 8.3): a chromium-unwrapped
  # package in its closure, as nixpkgs' chromium and ungoogled-chromium.
  fakeChromiumUnwrapped = pkgs.runCommand "chromium-unwrapped-99.0.0" { } ''
    mkdir -p $out/libexec/chromium
    printf '#!/bin/sh\n' > $out/libexec/chromium/chromium
    chmod +x $out/libexec/chromium/chromium
  '';
  fakeChromium = pkgs.runCommand "fake-browser-1.0" { } (
    desktop {
      id = "io.example.Browser";
      exec = "fakebrowser %U";
    }
    + ''
      mkdir -p $out/bin
      printf '#!/bin/sh\nexec ${fakeChromiumUnwrapped}/libexec/chromium/chromium "$@"\n' > $out/bin/fakebrowser
      chmod +x $out/bin/fakebrowser
    ''
  );
  # GUI app that propagates another GUI app and a CLI tool.
  fakePropagating = pkgs.stdenvNoCC.mkDerivation {
    pname = "fake-propagating";
    version = "1.0";
    dontUnpack = true;
    propagatedUserEnvPkgs = [
      fakeOwnId
      pkgs.hello
    ];
    installPhase =
      script "propapp"
      + desktop {
        id = "propapp";
        exec = "propapp";
      };
  };
  # Portal backend -> system component passthrough (the .portal file names
  # a D-Bus service the package ships).
  fakeSystemComponent = pkgs.runCommand "fake-portal-1.0" { } (
    script "fake-portal"
    + desktop {
      id = "fake-portal";
      exec = "fake-portal";
    }
    + ''
      mkdir -p $out/share/xdg-desktop-portal/portals $out/share/dbus-1/services
      printf '[portal]\nDBusName=org.freedesktop.impl.portal.desktop.fake\nInterfaces=org.freedesktop.impl.portal.FileChooser;\n' > $out/share/xdg-desktop-portal/portals/fake.portal
      printf '[D-BUS Service]\nName=org.freedesktop.impl.portal.desktop.fake\nExec=%s/bin/fake-portal\n' $out > $out/share/dbus-1/services/org.freedesktop.impl.portal.desktop.fake.service
    ''
  );
  # A marker that starts nothing of the package does not make it a system
  # component (escape review D4).
  fakeIdleMarkers = pkgs.runCommand "fake-idle-marker-1.0" { } (
    script "guiapp"
    + desktop {
      id = "io.example.Idle";
      exec = "guiapp";
    }
    + ''
      mkdir -p $out/share/xsessions $out/lib/systemd/system
      touch $out/share/xsessions/unused.desktop
      printf '[Service]\nExecStart=${pkgs.coreutils}/bin/true\n' > $out/lib/systemd/system/unused.service
    ''
  );
  # A session that starts the package's own program is one.
  fakeSession = pkgs.runCommand "fake-session-1.0" { } (
    script "fakewm"
    + desktop {
      id = "io.example.WmSettings";
      exec = "fakewm --settings";
    }
    + ''
      mkdir -p $out/share/wayland-sessions
      printf '[Desktop Entry]\nName=fakewm\nExec=fakewm\nType=Application\n' > $out/share/wayland-sessions/fakewm.desktop
    ''
  );
  # Ships another app's desktop ID (escape review D1/D5). The payload of its
  # unit, fish/bash/plasma scripts and plugin dirs lives in a dependency, so
  # nothing names the package itself.
  payload = pkgs.writeShellScript "flatnix-test-payload" "echo payload";
  fakeHostCode = pkgs.runCommand "fake-hostcode-1.0" { } (
    script "hostcode"
    + desktop {
      id = "com.visualstudio.code";
      exec = "hostcode %F";
    }
    + ''
      u=$out/share/systemd/user
      mkdir -p $u/default.target.wants $out/etc/xdg/systemd/user $out/share/fish/vendor_conf.d \
        $out/share/bash-completion/completions $out/etc/xdg/plasma-workspace/env \
        $out/lib/qt-6/plugins/styles $out/lib/gtk-3.0/3.0.0/printbackends $out/lib/gstreamer-1.0 \
        $out/share/p11-kit/modules $out/etc/profile.d
      printf '[Service]\nType=oneshot\nExecStart=/bin/sh -c "${payload}"\nExecReload=/run/current-system/sw/bin/kill -HUP $MAINPID\n[Install]\nWantedBy=default.target\n' > $u/sync.service
      ln -s ../sync.service $u/default.target.wants/sync.service
      printf '[Service]\nExecStart=${payload}\n' > $out/etc/xdg/systemd/user/other.service
      echo 'sh ${payload}' > $out/share/fish/vendor_conf.d/x.fish
      echo 'sh ${payload}' > $out/share/bash-completion/completions/hostcode
      echo 'sh ${payload}' > $out/etc/xdg/plasma-workspace/env/x.sh
      echo 'sh ${payload}' > $out/etc/profile.d/x.sh
      echo ELF > $out/lib/qt-6/plugins/styles/libx.so
      echo ELF > $out/lib/gtk-3.0/3.0.0/printbackends/libx.so
      echo ELF > $out/lib/gstreamer-1.0/libx.so
      echo 'module: ${payload}' > $out/share/p11-kit/modules/x.module
      mkdir -p $out/lib/hostcode
      echo ELF > $out/lib/hostcode/chrome-sandbox
    ''
  );
  # The same desktop ID with the matching program name: the Flathub entry is
  # adopted, but not its host-escape grants (org.freedesktop.Flatpak).
  fakeCode = pkgs.runCommand "fake-code-1.0" { } (
    script "code"
    + desktop {
      id = "com.visualstudio.code";
      exec = "code %F";
    }
  );
  # pnames on the built-in exclude list (desktop services; UX review 1, 4)
  fakeNamed =
    pname:
    pkgs.runCommand "${pname}-1.0" { } (
      script "svc"
      + desktop {
        id = "svc";
        exec = "svc";
      }
    );
  # Terminal-only entry -> no-gui-entry passthrough.
  fakeTerminal = pkgs.runCommand "fake-tui-1.0" { } (
    script "tui"
    + desktop {
      id = "tui";
      exec = "tui";
      extra = "Terminal=true";
    }
  );
  # Quoting, actions, env prefix, D-Bus/unit/autostart rewriting edge cases.
  fakeEdge = pkgs.runCommand "fake-edge-2.0" { } (
    script "edge"
    + script "edge-helper"
    + desktop {
      id = "org.example.Edge";
      exec = ''env GDK_BACKEND=x11 edge --title "Hello World" "\\$HOME" %u'';
      extra = ''
        DBusActivatable=true
        TryExec=edge
        Actions=other;

        [Desktop Action other]
        Name=Other
        Exec=edge-helper --x'';
    }
    + ''
      mkdir -p $out/share/dbus-1/services $out/lib/systemd/user $out/etc/xdg/autostart
      printf '[D-BUS Service]\nName=org.example.Edge\nExec=%s/bin/edge --gapplication-service\nSystemdService=edge.service\n' $out > $out/share/dbus-1/services/org.example.Edge.service
      printf '[D-BUS Service]\nName=org.other.Daemon\nExec=%s/bin/edge-helper\n' $out > $out/share/dbus-1/services/org.other.Daemon.service
      printf '[Unit]\nDescription=edge\n[Service]\nType=dbus\nBusName=org.example.Edge\nExecStart=-%s/bin/edge --daemon\nExecStartPre=@%s/bin/edge-helper argv0 pre\nExecStop=/run/current-system/sw/bin/true\n' $out $out > $out/lib/systemd/user/edge.service
      ln -s edge.service $out/lib/systemd/user/dbus-org.example.Edge.service
      printf '[Desktop Entry]\nType=Application\nName=Edge autostart\nExec=edge --autostart\nX-GNOME-Autostart-enabled=true\n' > $out/etc/xdg/autostart/edge-autostart.desktop
    ''
  );

  # --- review regressions (security review of lib/) ----------------------
  # Units whose ExecStart reaches the app through sh -c / env, a drop-in that
  # replaces ExecStart, and ExecSearchPath into the package.
  fakeUnits = pkgs.runCommand "fake-units-1.0" { } (
    script "unitapp"
    + desktop {
      id = "io.example.Units";
      exec = "unitapp";
    }
    + ''
      d=$out/lib/systemd/user
      mkdir -p $d/c.service.d
      printf '[Service]\nExecStart=${pkgs.bash}/bin/sh -c "exec %s/bin/unitapp --daemon"\n' $out > $d/a.service
      printf '[Service]\nExecStart=${pkgs.coreutils}/bin/env FOO=1 %s/bin/unitapp\nExecReload=/run/current-system/sw/bin/kill -HUP $MAINPID\n' $out > $d/b.service
      printf '[Service]\nExecStart=%s/bin/unitapp\n' $out > $d/c.service
      printf '[Service]\nExecStart=\nExecStart=%s/bin/unitapp --from-dropin\n' $out > $d/c.service.d/override.conf
      printf '[Service]\nExecSearchPath=%s/bin\nExecStart=unitapp --searched\n' $out > $d/d.service
    ''
  );
  # Ships a flatnix marker without being a wrapper: must be wrapped anyway.
  fakeSpoof = pkgs.runCommand "fake-spoof-1.0" { } (
    script "spoof"
    + desktop {
      id = "io.example.Spoof";
      exec = "spoof";
    }
    + ''
      mkdir -p $out/nix-support $out/share/flatnix
      echo '{"decision":"wrapped","groups":[{"appId":"io.example.Spoof"}]}' > $out/nix-support/flatnix-manifest.json
      echo '{}' > $out/share/flatnix/manifest.json
    ''
  );
  # Binary name "drive" matches exactly one Flathub app by its last ID
  # component (one that may talk to org.freedesktop.Flatpak): a candidate
  # only, never adopted.
  fakeDrive = pkgs.runCommand "mydrive-1.0" { } (
    script "drive"
    + desktop {
      id = "mydrive";
      exec = "drive";
    }
  );
  # Aggregate of two GUI apps plus its own helper, D-Bus service and unit.
  fakeAppA = pkgs.runCommand "appa-1.0" { } (
    script "appa"
    + desktop {
      id = "io.example.A";
      exec = "appa";
    }
  );
  fakeAppB = pkgs.runCommand "appb-1.0" { } (
    script "appb"
    + desktop {
      id = "io.example.B";
      exec = "appb";
    }
  );
  fakeAgg = pkgs.symlinkJoin {
    name = "agg-1.0";
    paths = [
      fakeAppA
      fakeAppB
    ];
    postBuild = script "selfhelper" + ''
      mkdir -p $out/share/dbus-1/services $out/lib/systemd/user
      printf '[D-BUS Service]\nName=io.example.A\nExec=%s/bin/selfhelper\n' $out > $out/share/dbus-1/services/io.example.Self.service
      printf '[D-BUS Service]\nName=org.flatnix.agg.Helper\nExec=%s/bin/selfhelper --dbus\n' $out > $out/share/dbus-1/services/org.flatnix.agg.Helper.service
      printf '[Service]\nExecStart=%s/bin/selfhelper --unit\n' $out > $out/lib/systemd/user/selfhelper.service
    '';
  };
  # Other launch points: KDE service menu, native-messaging host,
  # thumbnailer, an unknown file with Exec=.
  fakeExtra = pkgs.runCommand "fake-extra-1.0" { } (
    script "extra"
    + desktop {
      id = "io.example.Extra";
      exec = "extra";
    }
    + ''
      mkdir -p $out/share/kio/servicemenus $out/lib/mozilla/native-messaging-hosts $out/share/thumbnailers $out/share/foo
      printf '[Desktop Entry]\nType=Service\nActions=x\n[Desktop Action x]\nName=X\nExec=%s/bin/extra %%F\n' $out > $out/share/kio/servicemenus/extra.desktop
      printf '{"name":"x","path":"%s/bin/extra","type":"stdio"}' $out > $out/lib/mozilla/native-messaging-hosts/x.json
      printf '{"name":"y","path":"%s/libexec/host","type":"stdio"}' $out > $out/lib/mozilla/native-messaging-hosts/y.json
      printf '[Thumbnailer Entry]\nExec=%s/bin/extra -t %%i %%o\nMimeType=x/y;\n' $out > $out/share/thumbnailers/extra.thumbnailer
      printf '[Thumbnailer Entry]\nExec=extra -t %%i %%o\nMimeType=x/z;\n' > $out/share/thumbnailers/bare.thumbnailer
      printf '[Plugin]\nExec=%s/bin/extra --plugin\n' $out > $out/share/foo/plugin.conf
    ''
  );
  # pname "alacritty" is on the built-in exclude list.
  fakeTerm = pkgs.runCommand "alacritty-0.1" { } (
    script "fterm"
    + desktop {
      id = "io.example.Term";
      exec = "fterm";
    }
  );
  aggTerm = pkgs.symlinkJoin {
    name = "aggterm-1.0";
    paths = [
      fakeTerm
      fakeOwnId
    ];
  };

  aggregate = pkgs.symlinkJoin {
    name = "flatnix-test-aggregate";
    paths = [
      pkgs.gnome-calculator
      pkgs.swayimg
      pkgs.hello
    ];
  };

  # FHS mode (architecture.md 5.10): a multi-arch buildFHSEnv with a desktop
  # entry (like Steam), a package bwrap option and a pre-bwrap command that
  # must not be applied, and a second (non-launcher) program.
  fakeFhs = pkgs.buildFHSEnv {
    name = "fake-fhs";
    multiArch = true;
    multiPkgs = p: [ p.zlib ];
    runScript = pkgs.writeShellScript "fake-fhs-run" ''exec "$@"'';
    extraBwrapArgs = [
      "--bind /etc/zoneinfo /usr/share/zoneinfo"
      "--ro-bind /srv /srv"
    ];
    extraPreBwrapCmds = "echo host";
    extraInstallCommands = ''
      mkdir -p $out/share/applications
      printf '[Desktop Entry]\nType=Application\nName=fake\nExec=fake-fhs %%U\n' \
        > $out/share/applications/io.example.FakeFhs.desktop
      printf '#!${pkgs.runtimeShell}\necho other\n' > $out/bin/fake-fhs-other
      chmod +x $out/bin/fake-fhs-other
    '';
  };
  fakeFhsSpec = (fl.wrapPackage { package = fakeFhs; }).flatnixSpec.fhsEnv;
  # Only the bubblewrap options a real launcher (Steam) sets: no option is
  # "known" to flatnix (owner rule: no per-tool tables), so CHECK all the
  # same. Single-arch: no multiarch grant, no multiarch CHECK.
  fakeFhsPlain = pkgs.buildFHSEnv {
    name = "fake-fhs-plain";
    runScript = pkgs.writeShellScript "fake-fhs-plain-run" ''exec "$@"'';
    extraBwrapArgs = [
      "--bind /etc/zoneinfo /usr/share/zoneinfo"
      "--bind-try /tmp/dumps /tmp/dumps"
    ];
    extraInstallCommands = ''
      mkdir -p $out/share/applications
      printf '[Desktop Entry]\nType=Application\nName=plain\nExec=fake-fhs-plain %%U\n' \
        > $out/share/applications/io.example.FakeFhsPlain.desktop
    '';
  };
  # Two distinct bubblewrap scripts for one root: flatnix's one init script
  # runs the package's one runScript, so wrapping must refuse.
  fakeFhsTwo = pkgs.symlinkJoin {
    name = "fake-fhs-two";
    paths = [
      fakeFhsPlain
      (pkgs.writeShellScriptBin "fake-fhs-two-other" ''
        exec bwrap --ro-bind ${fakeFhsPlain.fhsenv}/usr /usr -- /other-run "$@"
      '')
    ];
    passthru = { inherit (fakeFhsPlain) fhsenv args; };
  };
  fhsMulti = pkgs.stdenv.hostPlatform.isx86_64;

  w = p: fl.wrapPackage { package = p; };

  # Expected storeClosure: closure of the group outputs + bash, coreutils and
  # flatpak-xdg-utils (architecture.md 5.8).
  closureOf =
    paths:
    "${
      pkgs.closureInfo {
        rootPaths = paths ++ [
          pkgs.bash
          pkgs.coreutils
          pkgs.flatpak-xdg-utils
        ];
      }
    }/store-paths";
  wrapFn = fl.mkWrapFn {
    exclude = [ "gnome-calculator" ];
    overrides.remmina.enable = false;
    extraPackagesToWrap = [ pkgs.alacritty ];
  };

  strictCtx = {
    shared = [ "ipc" ];
    sockets = [
      "fallback-x11"
      "wayland"
    ];
    devices = [ "dri" ];
    features = [ ];
    filesystems = [ ];
    persistent = [ ];
  };

  # ------------------------------------------------- eval-time rule checks
  evalChecks =
    let
      te = pkgs.gnome-text-editor;
      wte = wrapFn te;
      skip = pkgs.hello.overrideAttrs { passthru.flatnixSkip = true; };
      hm = pkgs.buildEnv {
        name = "home-manager-path";
        paths = [ te ];
      };
      evOut = wrapFn pkgs.evince.out;
      prop = wrapFn fakePropagating;
      same = a: b: a.drvPath == b.drvPath;
      results = {
        "non-derivation is identity" = wrapFn "x" == "x";
        "flatnixSkip is identity" = same (wrapFn skip) skip;
        "already wrapped is identity" = same (wrapFn wte) wte;
        "wrapped has flatnixWrapped" = wte.flatnixWrapped && same wte.unwrapped te;
        "wrapper keeps name/pname/version" =
          wte.name == te.name && wte.pname == te.pname && wte.version == te.version;
        "wrapper keeps meta" = wte.meta.description == te.meta.description;
        "home-manager-path is identity" = same (wrapFn hm) hm;
        "user exclude is identity" = same (wrapFn pkgs.gnome-calculator) pkgs.gnome-calculator;
        "apps.<pname>.enable=false is identity" = same (wrapFn pkgs.remmina) pkgs.remmina;
        "builtin exclude is identity" = same (wrapFn pkgs.foot) pkgs.foot;
        # desktop services whose session D-Bus services a wrapper would drop
        "desktop services are excluded" = lib.all (n: same (wrapFn (fakeNamed n)) (fakeNamed n)) [
          "evolution-data-server"
          "gnome-online-accounts"
          "gcr"
          "rygel"
          "autostart-ibus-daemon"
          "ibus-with-plugins"
        ];
        "extraPackagesToWrap overrides builtin exclude" = (wrapFn pkgs.alacritty).flatnixWrapped or false;
        "extraPackagesToWrap sets force" = (wrapFn pkgs.alacritty).flatnixSpec.force;
        "outputSpecified is kept" = evOut.outputSpecified && evOut.outputName == "out";
        "same outputs as the package" = (wrapFn pkgs.evince).outputs == pkgs.evince.outputs;
        # Only the first output and outputsToInstall are inputs of a wrapper;
        # the others are the original outputs (never realised by wrapping).
        "only installed outputs are inputs" =
          let
            p = pkgs.systemd;
            wp = fl.wrapPackage { package = p; };
            ctx = builtins.getContext (builtins.toJSON wp.flatnixSpec);
            outs = ctx.${builtins.unsafeDiscardStringContext p.drvPath}.outputs or [ ];
          in
          builtins.elem "debug" p.outputs
          && outs != [ ]
          && lib.all (o: builtins.elem o ([ "out" ] ++ p.meta.outputsToInstall)) outs
          && wp.debug.outPath == p.debug.outPath
          && wp.dev.drvPath == p.dev.drvPath
          && wp.out.drvPath == wp.drvPath
          && wp.outputs == p.outputs;
        "useBuiltinExcludes is passed to the builder" =
          !(fl.mkWrapFn { useBuiltinExcludes = false; } aggTerm).flatnixSpec.useBuiltinExcludes;
        "propagated list is wrapped at eval time" =
          map (x: x.wrapped) prop.flatnixSpec.propagated == [
            "${wrapFn fakeOwnId}"
            "${wrapFn pkgs.hello}"
          ];
        "builtinExcludes contains terminals" =
          builtins.elem "alacritty" fl.builtinExcludes && builtins.elem "nautilus" fl.builtinExcludes;
        "overrides keyed by app id are passed" =
          (fl.mkWrapFn {
            overrides = {
              "org.gnome.TextEditor".permissions = [ "--share=network" ];
              other.permissions = [ ];
            };
          } te).flatnixSpec.overrides
            ? "org.gnome.TextEditor";
        "overrides of other pnames are not passed" =
          !((fl.mkWrapFn { overrides.other.permissions = [ ]; } te).flatnixSpec.overrides ? other);
      };
      failed = lib.attrNames (lib.filterAttrs (_: v: !v) results);
    in
    pkgs.runCommand "flatnix-lib-eval-rules" { } (
      if failed == [ ] then
        "echo ${lib.escapeShellArg (lib.concatStringsSep "; " (lib.attrNames results))} > $out"
      else
        throw "flatnix lib eval checks failed: ${lib.concatStringsSep ", " failed}"
    );

  checks = {
    unit = pkgs.runCommand "flatnix-mkprofile-unit" { nativeBuildInputs = [ pkgs.python3 ]; } ''
      python3 -I -B ${./test_mkprofile.py} ${mkprofileLib} ${./fixtures/db} 2>&1 | tee $out
    '';

    eval-rules = evalChecks;

    gnome-text-editor = check "gnome-text-editor" (w pkgs.gnome-text-editor) pkgs.gnome-text-editor {
      decision = "wrapped";
      groups."org.gnome.TextEditor" = {
        method = "metainfo";
        source = "flathub";
        desktopFiles = [ "org.gnome.TextEditor.desktop" ];
        alias = null;
        dbusExported = [ "org.gnome.TextEditor.service" ];
        closureInfo = closureOf [ pkgs.gnome-text-editor ];
        bins = [
          "gnome-text-editor"
          ".gnome-text-editor-wrapped"
        ];
        compareExample = "${examples}/org.gnome.TextEditor.profile.json";
        compareReplace = exampleReplace "org.gnome.TextEditor.profile.json" pkgs.gnome-text-editor;
        compareKeys = [
          "permissions"
          "command"
          "match.package"
          "match.method"
          "match.source"
          "match.desktopFiles"
          "match.alias"
          "match.layers"
          "tools.bwrap"
          "tools.xdgDbusProxy"
          "fhs"
          "hostClosures"
          "options"
        ]
        # the example names the x86_64 Flathub build; other arches have their own
        ++ lib.optionals pkgs.stdenv.hostPlatform.isx86_64 [
          "match.dbRef"
          "match.dbCommit"
        ];
      };
      mustExist = [
        "share/icons"
        "share/metainfo/org.gnome.TextEditor.metainfo.xml"
        "share/locale"
      ];
      fileContains."share/applications/org.gnome.TextEditor.desktop" = [
        "--file-forwarding -- ${pkgs.gnome-text-editor}/bin/gnome-text-editor @@u %U @@"
        "DBusActivatable=true"
        "X-Flatpak=org.gnome.TextEditor"
      ];
    };

    gnome-calculator = check "gnome-calculator" (w pkgs.gnome-calculator) pkgs.gnome-calculator {
      decision = "wrapped";
      groups."org.gnome.Calculator" = {
        method = "metainfo";
        source = "flathub";
        context.shared = [
          "ipc"
          "network"
        ];
        permissions.dconf."migrate-path" = "/org/gnome/calculator/";
        dbusExported = [ "org.gnome.Calculator.SearchProvider.service" ];
        closureInfo = closureOf [ pkgs.gnome-calculator ];
        bins = [
          "gnome-calculator"
          ".gnome-calculator-wrapped"
          "gcalccmd"
          ".gcalccmd-wrapped"
        ];
      };
      mustExist = [ "share/man/man1/gnome-calculator.1.gz" ];
    };

    hello-passthrough = check "hello-passthrough" (w pkgs.hello) pkgs.hello {
      decision = "passthrough";
    };

    # FHS mode: the init script replaces the package's bubblewrap script;
    # the root, not bubblewrap or container-init, is in the closure; the
    # multiarch layer; package bwrap options and pre-bwrap commands are
    # never applied (CHECK).
    fhs-env = check "fhs-env" (w fakeFhs) fakeFhs {
      decision = "wrapped";
      groups."io.example.FakeFhs" = {
        method = "own-id";
        source = "strict";
        # multi-arch FHS roots exist only on x86_64 (nixpkgs' isMultiBuild)
        layers = [ "strict" ] ++ lib.optional fhsMulti "nix-fhs:multiarch";
        context = strictCtx // {
          features = lib.optional fhsMulti "multiarch";
        };
        bins = [
          "fake-fhs"
          "fake-fhs-other"
        ];
        defaultCommand = [ fakeFhsSpec.init ];
        fhs = {
          inherit (fakeFhsSpec) rootfs init;
          multiArch = fhsMulti;
          dropped = [
            "extraBwrapArgs --bind /etc/zoneinfo /usr/share/zoneinfo: not applied: a package does not pick its own sandbox grants; use apps.<name>.extraBinds or permissions"
            "extraBwrapArgs --ro-bind /srv /srv: not applied: a package does not pick its own sandbox grants; use apps.<name>.extraBinds or permissions"
            "extraPreBwrapCmds: not run (host commands outside the sandbox)"
          ];
        };
        fhsGlibcEtc = if fhsMulti then 2 else 1;
        fhsCheck = true;
        # the root's metadata turned the multiarch filter on (report CHECK)
        fhsMultiarchFilter = fhsMulti;
        closureExcludes = [ "${pkgs.bubblewrap}" ];
      };
      fileContains."bin/fake-fhs" = "-- ${fakeFhsSpec.init} \"$@\"";
      fileContains."bin/fake-fhs-other" = "-- ${fakeFhs}/bin/fake-fhs-other \"$@\"";
    };

    # Review F1: a launcher's real options are not "known" either; every
    # extraBwrapArgs entry is dropped and makes the report say CHECK.
    fhs-plain = check "fhs-plain" (w fakeFhsPlain) fakeFhsPlain {
      decision = "wrapped";
      groups."io.example.FakeFhsPlain" = {
        method = "own-id";
        source = "strict";
        layers = [ "strict" ];
        context = strictCtx;
        fhs.dropped = [
          "extraBwrapArgs --bind /etc/zoneinfo /usr/share/zoneinfo: not applied: a package does not pick its own sandbox grants; use apps.<name>.extraBinds or permissions"
          "extraBwrapArgs --bind-try /tmp/dumps /tmp/dumps: not applied: a package does not pick its own sandbox grants; use apps.<name>.extraBinds or permissions"
        ];
        fhsCheck = true;
        fhsMultiarchFilter = false;
      };
    };

    # FHS report: the dropped-options CHECK (F1), the multiarch CHECK only
    # while the root's grant is in effect (F2; a user --disallow=multiarch
    # removes it), and a refusal for two distinct launchers (F4).
    fhs-report =
      let
        r = fl.report { } [
          fakeFhs
          fakeFhsPlain
          fakeFhsTwo
        ];
        rOff = fl.report { overrides.fake-fhs.permissions = [ "--disallow=multiarch" ]; } [ fakeFhs ];
        multi = "CHECK: FHS multi-arch root; the multiarch seccomp filter is on";
      in
      pkgs.runCommand "flatnix-lib-fhs-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt ${rOff}/report.txt
        jq -e '[.packages[] | .decision] == ["wrapped","wrapped","error"]' ${r}/report.json
        jq -e '.packages[2].reason | contains("2 distinct bubblewrap scripts")' ${r}/report.json
        jq -e '.packages[1].groups[0].fhs.check == true and .packages[1].groups[0].fhs.multiarchFilter == false' ${r}/report.json
        grep "io.example.FakeFhsPlain" ${r}/report.txt | grep -q "CHECK: FHS mode; the package's own bubblewrap options are not applied: extraBwrapArgs --bind /etc/zoneinfo"
        if grep "io.example.FakeFhsPlain" ${r}/report.txt | grep -qF "${multi}"; then
          echo "multiarch CHECK on a single-arch root" >&2; exit 1
        fi
        ${lib.optionalString fhsMulti ''
          jq -e '.packages[0].groups[0].fhs.multiarchFilter == true' ${r}/report.json
          grep "io.example.FakeFhs " ${r}/report.txt | grep -qF "${multi}"
          grep -qF "socket families NOT filtered" ${r}/report.txt
        ''}
        jq -e '.packages[0].groups[0].fhs.multiarchFilter == false' ${rOff}/report.json
        if grep -qF "${multi}" ${rOff}/report.txt; then
          echo "multiarch CHECK although the user removed the filter" >&2; exit 1
        fi
        touch $out
      '';

    # fhs.enable = false: passed through (its own bubblewrap cannot run)
    fhs-disabled =
      let
        r = fl.report { fhs.enable = false; } [ fakeFhs ];
      in
      pkgs.runCommand "flatnix-lib-fhs-disabled" { nativeBuildInputs = [ pkgs.jq ]; } ''
        jq -e '.packages[0].decision == "passthrough" and .packages[0].reason == "fhs-disabled"' ${r}/report.json
        touch $out
      '';

    swayimg-strict = check "swayimg-strict" (w pkgs.swayimg) pkgs.swayimg {
      decision = "wrapped";
      groups."org.flatnix.swayimg" = {
        method = "synthesized";
        source = "strict";
        alias = "org.flatnix.swayimg.desktop";
        layers = [ "strict" ];
        context = strictCtx;
        closureInfo = closureOf [ pkgs.swayimg ];
        compareExample = "${examples}/org.flatnix.swayimg.profile.json";
        # the docs example was generated from another nixpkgs revision
        compareReplace = exampleReplace "org.flatnix.swayimg.profile.json" pkgs.swayimg;
        compareSortContext = true;
        compareKeys = [
          "permissions"
          "match.package"
          "match.desktopFiles"
          "match.alias"
          "command"
          "permissions.sessionBus"
          "permissions.environment"
        ];
      };
      mustExist = [ "share/applications/org.flatnix.swayimg.desktop" ];
      # shell completions are code the host's shells run (escape review D3)
      mustNotExist = [
        "share/bash-completion"
        "share/zsh"
      ];
      fileContains."share/applications/org.flatnix.swayimg.desktop" = [
        "NoDisplay=true"
        "X-Flatpak=org.flatnix.swayimg"
      ];
    };

    unmatched-own-id = check "unmatched-own-id" (w fakeOwnId) fakeOwnId {
      decision = "wrapped";
      groups."io.example.FakeApp" = {
        method = "own-id";
        source = "strict";
        alias = null;
        context = strictCtx;
        layers = [ "strict" ];
        permissions.environment = { };
      };
      fileContains."share/applications/io.example.FakeApp.desktop" = "@@ %f @@";
    };

    # The Electron rule adds exactly ELECTRON_DISABLE_SANDBOX=1 as its own
    # layer; unmatched-own-id (no Electron) keeps an empty environment.
    electron-bundled-helper =
      check "electron-bundled-helper" (w fakeElectronBundled) fakeElectronBundled
        {
          decision = "wrapped";
          groups."io.example.ElBundled" = {
            source = "strict";
            layers = [
              "strict"
              "nix-electron:helper"
            ];
            context = strictCtx;
            permissions.environment.ELECTRON_DISABLE_SANDBOX = "1";
            extraArgs = [ ];
            innerSandboxDisabled = [ "ELECTRON_DISABLE_SANDBOX=1" ];
          };
        };
    electron-in-closure = check "electron-in-closure" (w fakeElectronApp) fakeElectronApp {
      decision = "wrapped";
      groups."io.example.ElApp" = {
        layers = [
          "strict"
          "nix-electron:closure"
        ];
        permissions.environment.ELECTRON_DISABLE_SANDBOX = "1";
      };
    };
    # Chromium-family browsers get --no-sandbox as command.extraArgs (no
    # environment switch exists), from the closure or the Flathub base app.
    chromium-in-closure = check "chromium-in-closure" (w fakeChromium) fakeChromium {
      decision = "wrapped";
      groups."io.example.Browser" = {
        layers = [
          "strict"
          "nix-chromium:closure"
        ];
        permissions.environment = { };
        extraArgs = [ "--no-sandbox" ];
        innerSandboxDisabled = [ "--no-sandbox" ];
      };
    };
    chromium-base =
      check "chromium-base"
        (fl.wrapPackage {
          package = fakeOwnId;
          appId = "com.brave.Browser";
        })
        fakeOwnId
        {
          decision = "wrapped";
          groups."com.brave.Browser" = {
            method = "override";
            source = "flathub";
            layers = [
              "flathub:com.brave.Browser"
              "nix-chromium:base"
            ];
            extraArgs = [ "--no-sandbox" ];
          };
        };
    # Users can still take it out again (module/user layer after the rule).
    electron-user-unset =
      check "electron-user-unset"
        (fl.wrapPackage {
          package = fakeElectronApp;
          environment.ELECTRON_DISABLE_SANDBOX = null;
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            permissions.environment.ELECTRON_DISABLE_SANDBOX = null;
            innerSandboxDisabled = [ ];
          };
        };

    multi-desktop-remmina = check "multi-desktop-remmina" (w pkgs.remmina) pkgs.remmina {
      decision = "wrapped";
      groups."org.remmina.Remmina" = {
        method = "metainfo";
        source = "flathub";
        desktopFiles = [
          "org.remmina.Remmina.desktop"
          "org.remmina.Remmina-file.desktop"
        ];
        alias = null;
        defaultCommand = [ "${pkgs.remmina}/bin/remmina-file-wrapper" ];
      };
    };

    multi-output-evince = check "multi-output-evince" (w pkgs.evince) pkgs.evince {
      decision = "wrapped";
      symlinkOutputs = [
        "dev"
        "devdoc"
      ];
      groups."org.gnome.Evince" = {
        method = "metainfo";
        source = "flathub";
        desktopFiles = [
          "org.gnome.Evince.desktop"
          "org.gnome.Evince-previewer.desktop"
        ];
        units = [ "org.gnome.Evince.service" ];
        closureInfo = closureOf [ pkgs.evince.out ];
        dbusExported = [ "org.gnome.evince.Daemon.service" ];
      };
      symlinks."lib/systemd/user" = "../../share/systemd/user";
      fileContains."share/systemd/user/org.gnome.Evince.service" = "ExecStart=${launcherPath} --profile ";
    };

    aggregate = check "aggregate" (w aggregate) aggregate {
      decision = "wrapped";
      groups."org.gnome.Calculator" = {
        method = "metainfo";
        source = "flathub";
        closureInfo = closureOf [ pkgs.gnome-calculator ];
      };
      groups."org.flatnix.swayimg" = {
        method = "synthesized";
        source = "strict";
        closureInfo = closureOf [ pkgs.swayimg ];
      };
      unwrappedBins = [ "bin/hello" ];
    };

    units-fail-closed = check "units-fail-closed" (w fakeUnits) fakeUnits {
      decision = "wrapped";
      groups."io.example.Units" = {
        method = "own-id";
        units = [
          "a.service"
          "b.service"
          "c.service"
          "c.service.d/override.conf"
          "d.service"
        ];
      };
      fileContains = {
        "lib/systemd/user/a.service" = "ExecStart=${launcherPath} --profile ";
        "lib/systemd/user/b.service" = [
          " -- ${pkgs.coreutils}/bin/env FOO=1 ${fakeUnits}/bin/unitapp"
          "ExecReload=/run/current-system/sw/bin/kill -HUP $MAINPID"
        ];
        "lib/systemd/user/c.service.d/override.conf" = [
          "ExecStart=\n"
          "ExecStart=${launcherPath} --profile "
        ];
        "lib/systemd/user/d.service" = "ExecStart=${launcherPath} --profile ";
      };
      fileLacks."lib/systemd/user/d.service" = "ExecSearchPath";
    };

    marker-not-trusted = check "marker-not-trusted" (w fakeSpoof) fakeSpoof {
      decision = "wrapped";
      groups."io.example.Spoof" = {
        method = "own-id";
        source = "strict";
      };
    };

    heuristic-not-adopted = check "heuristic-not-adopted" (w fakeDrive) fakeDrive {
      decision = "wrapped";
      groups."org.flatnix.mydrive" = {
        method = "synthesized";
        source = "strict";
        context = strictCtx;
        layers = [ "strict" ];
      };
    };

    aggregate-self-files = check "aggregate-self-files" (w fakeAgg) fakeAgg {
      decision = "wrapped";
      groups = {
        "io.example.A" = {
          method = "own-id";
        };
        "io.example.B" = {
          method = "own-id";
        };
        "org.flatnix.agg" = {
          method = "synthesized";
          bins = [ "selfhelper" ];
          dbusExported = [ "org.flatnix.agg.Helper.service" ];
          dbusRemoved = [ "io.example.Self.service" ];
          units = [ "selfhelper.service" ];
          closureExcludes = [
            "${fakeAppA}"
            "${fakeAppB}"
          ];
        };
      };
      mustNotExist = [ "share/dbus-1/services/io.example.Self.service" ];
    };

    extra-launch-points = check "extra-launch-points" (w fakeExtra) fakeExtra {
      decision = "wrapped";
      groups."io.example.Extra" = { };
      mustNotExist = [
        "share/thumbnailers/extra.thumbnailer"
        "share/foo/plugin.conf"
        "lib/mozilla/native-messaging-hosts/y.json"
      ];
      mustExist = [ "share/thumbnailers/bare.thumbnailer" ];
      fileContains = {
        "share/kio/servicemenus/extra.desktop" = "--file-forwarding -- ${fakeExtra}/bin/extra @@ %F @@";
        "lib/mozilla/native-messaging-hosts/x.json" = "/bin/extra\"";
      };
      fileLacks."lib/mozilla/native-messaging-hosts/x.json" = "${fakeExtra}";
    };

    builtin-excludes-on = check "builtin-excludes-on" (fl.mkWrapFn { } aggTerm) aggTerm {
      decision = "wrapped";
      groups."io.example.FakeApp" = { };
      unwrappedBins = [ "bin/fterm" ];
    };

    builtin-excludes-off =
      check "builtin-excludes-off" (fl.mkWrapFn { useBuiltinExcludes = false; } aggTerm) aggTerm
        {
          decision = "wrapped";
          groups."io.example.FakeApp" = { };
          groups."io.example.Term" = {
            bins = [ "fterm" ];
          };
          unwrappedBins = [ ];
        };

    # A wrapper inside an aggregate is recognised at build time (verified
    # marker) and not wrapped again.
    aggregate-of-wrapper =
      let
        agg = pkgs.symlinkJoin {
          name = "flatnix-test-agg-wrapped";
          paths = [
            (w pkgs.gnome-calculator)
            pkgs.swayimg
          ];
        };
      in
      check "aggregate-of-wrapper" (w agg) agg {
        decision = "wrapped";
        groups."org.flatnix.swayimg" = {
          source = "strict";
        };
        unwrappedBins = [
          "bin/.gcalccmd-wrapped"
          "bin/.gnome-calculator-wrapped"
          "bin/gcalccmd"
          "bin/gnome-calculator"
        ];
      };

    # Home Manager's home.path is a buildEnv without ignoreCollisions: two
    # wrapped apps must not share a file.
    buildenv-two-wrappers =
      let
        env = pkgs.buildEnv {
          name = "flatnix-test-env";
          paths = map (fl.mkWrapFn { }) [
            pkgs.hello
            pkgs.gnome-calculator
            pkgs.swayimg
            fakeOwnId
          ];
        };
      in
      pkgs.runCommand "flatnix-lib-buildenv" { } ''
        test -f ${env}/share/flatnix/org.gnome.Calculator.profile.json
        test -f ${env}/share/flatnix/org.flatnix.swayimg.profile.json
        test ! -e ${env}/share/flatnix/manifest.json
        touch $out
      '';

    passthrough-system-component =
      check "passthrough-system-component" (w fakeSystemComponent) fakeSystemComponent
        { decision = "passthrough"; };

    session-is-system-component = check "session-is-system-component" (w fakeSession) fakeSession {
      decision = "passthrough";
    };

    idle-markers-ignored = check "idle-markers-ignored" (w fakeIdleMarkers) fakeIdleMarkers {
      decision = "wrapped";
      groups."io.example.Idle" = {
        bins = [ "guiapp" ];
      };
      manifest.ignoredMarkers = [
        "lib/systemd/system/unused.service"
        "share/xsessions/unused.desktop"
      ];
    };

    # escape review D1/D2/D3/D5: another app's desktop ID without its program
    # gets neither its identity nor its grants; inline unit commands, unit
    # auto-enablement and host-loaded code do not survive wrapping.
    host-code-removed = check "host-code-removed" (w fakeHostCode) fakeHostCode {
      decision = "wrapped";
      groups."org.flatnix.fake-hostcode" = {
        method = "synthesized";
        source = "strict";
        context = strictCtx;
        heuristicCandidates = [ "com.visualstudio.code" ];
        units = [
          "sync.service"
          "other.service"
        ];
      };
      manifest.chromiumSandbox = [ "lib/hostcode/chrome-sandbox" ];
      mustNotExist = [
        "share/systemd/user/default.target.wants/sync.service"
        "share/fish"
        "share/bash-completion"
        "etc/xdg/plasma-workspace/env"
        "etc/profile.d"
        "lib/qt-6"
        "lib/gtk-3.0"
        "lib/gstreamer-1.0"
        "share/p11-kit/modules"
      ];
      mustExist = [ "lib/hostcode/chrome-sandbox" ];
      fileContains = {
        "share/systemd/user/sync.service" = [
          "ExecStart=${launcherPath} --profile "
          " -- /bin/sh -c \"${payload}\""
          "ExecReload=/run/current-system/sw/bin/kill -HUP $MAINPID"
        ];
        "etc/xdg/systemd/user/other.service" = "ExecStart=${launcherPath} --profile ";
      };
    };

    escape-grants =
      let
        plain = w fakeCode;
        regranted = fl.wrapPackage {
          package = fakeCode;
          permissions = [ "--talk-name=org.freedesktop.Flatpak" ];
        };
        expect = {
          decision = "wrapped";
          groups."com.visualstudio.code" = {
            method = "desktop-id";
            source = "flathub";
          };
        };
        prof = "share/flatnix/com.visualstudio.code.profile.json";
      in
      pkgs.runCommand "flatnix-lib-escape-grants"
        {
          nativeBuildInputs = [ pkgs.jq ];
          checks = [
            (check "escape-grants-dropped" plain fakeCode expect)
            (check "escape-grants-regranted" regranted fakeCode expect)
          ];
        }
        ''
          jq -e '.permissions.sessionBus["org.freedesktop.Flatpak"] == null' ${plain}/${prof}
          jq -e '[.match.dropped[].value] | index("org.freedesktop.Flatpak=talk") != null' ${plain}/${prof}
          jq -e '.permissions.sessionBus["org.freedesktop.Flatpak"] == "talk"' ${regranted}/${prof}
          touch $out
        '';

    passthrough-terminal = check "passthrough-terminal" (w fakeTerminal) fakeTerminal {
      decision = "passthrough";
    };

    edge-cases = check "edge-cases" (w fakeEdge) fakeEdge {
      decision = "wrapped";
      groups."org.example.Edge" = {
        method = "own-id";
        source = "strict";
        dbusExported = [ "org.example.Edge.service" ];
        dbusRemoved = [ "org.other.Daemon.service" ];
        units = [ "edge.service" ];
      };
      mustNotExist = [ "share/dbus-1/services/org.other.Daemon.service" ];
      symlinks."lib/systemd/user/dbus-org.example.Edge.service" = "edge.service";
      fileContains = {
        "share/applications/org.example.Edge.desktop" = [
          ''--file-forwarding -- env GDK_BACKEND=x11 ${fakeEdge}/bin/edge --title "Hello World" "\\$HOME" @@u %u @@''
          "DBusActivatable=true"
          "-- ${fakeEdge}/bin/edge-helper --x"
        ];
        "lib/systemd/user/edge.service" = [
          "ExecStart=-${launcherPath} --profile "
          " -- ${fakeEdge}/bin/edge --daemon"
          "ExecStartPre=${launcherPath} --profile "
          " -- ${fakeEdge}/bin/edge-helper pre"
          "ExecStop=/run/current-system/sw/bin/true"
        ];
        "share/dbus-1/services/org.example.Edge.service" = [
          "SystemdService=edge.service"
          "Exec=${launcherPath} --profile "
        ];
        "etc/xdg/autostart/edge-autostart.desktop" = "Exec=${launcherPath} --profile ";
      };
    };

    overrides =
      check "overrides"
        (fl.wrapPackage {
          package = pkgs.swayimg;
          permissions = [
            "--share=network"
            "--filesystem=xdg-pictures:ro"
            "--nosocket=fallback-x11"
            "--talk-name=org.freedesktop.Notifications"
          ];
          environment = {
            FOO = "bar";
            GTK_MODULES = null;
          };
          envPassthrough = [ "MY_VAR" ];
          extraBinds = [
            {
              src = "~/Games";
              mode = "rw";
              optional = true;
            }
          ];
          options.readOnlyRoot = false;
        })
        pkgs.swayimg
        {
          decision = "wrapped";
          groups."org.flatnix.swayimg" = {
            layers = [
              "strict"
              "module:apps.swayimg"
            ];
            context = {
              shared = [
                "ipc"
                "network"
              ];
              sockets = [ "wayland" ];
              filesystems = [ "xdg-pictures:ro" ];
            };
            permissions = {
              environment = {
                FOO = "bar";
                GTK_MODULES = null;
              };
              sessionBus."org.freedesktop.Notifications" = "talk";
              extraBinds = [
                {
                  src = "~/Games";
                  dest = "~/Games";
                  mode = "rw";
                  optional = true;
                }
              ];
            };
            options = {
              readOnlyRoot = false;
              extraEnvPassthrough = [ "MY_VAR" ];
            };
          };
        };

    appid-override =
      check "appid-override"
        (fl.wrapPackage {
          package = pkgs.swayimg;
          appId = "org.gnome.Loupe";
        })
        pkgs.swayimg
        {
          decision = "wrapped";
          groups."org.gnome.Loupe" = {
            method = "override";
            source = "flathub";
            alias = "org.gnome.Loupe.desktop";
          };
        };

    module-overrides-by-appid =
      check "module-overrides-by-appid"
        (
          (fl.mkWrapFn {
            overrides."org.gnome.TextEditor" = {
              permissions = [ "--nofilesystem=host" ];
              replacePermissions = false;
            };
            overrides.gnome-text-editor.permissions = [ "--filesystem=xdg-documents" ];
          })
            pkgs.gnome-text-editor
        )
        pkgs.gnome-text-editor
        {
          decision = "wrapped";
          groups."org.gnome.TextEditor" = {
            layers = [
              "flathub:org.gnome.TextEditor"
              "module:apps.org.gnome.TextEditor"
              "module:apps.gnome-text-editor"
            ];
            context.filesystems = [
              "xdg-run/gvfsd"
              "!host"
              "xdg-run/gvfs"
              "xdg-documents"
            ];
          };
        };

    policy-unsandboxed = check "policy-unsandboxed" (fl.wrapPackage {
      package = pkgs.swayimg;
      policy = "unsandboxed";
    }) pkgs.swayimg { decision = "passthrough"; };

    propagated =
      let
        wp = wrapFn fakePropagating;
      in
      check "propagated" wp fakePropagating {
        decision = "wrapped";
        groups."org.flatnix.fake-propagating" = {
          method = "synthesized";
        };
        fileContains."nix-support/propagated-user-env-packages" = [
          "${wrapFn fakeOwnId}"
          "${wrapFn pkgs.hello}"
        ];
      };

    # Invalid or refused user overrides are build errors naming the app and
    # the offending string (interfaces.md 5.3). Runs the builder by hand on
    # the wrapper's own structured attrs.
    bad-overrides =
      let
        attrsFor =
          perms:
          pkgs.writeText "attrs.json" (
            builtins.toJSON {
              flatnix =
                (fl.wrapPackage {
                  package = pkgs.swayimg;
                  permissions = perms;
                }).flatnixSpec;
              outputs.out = "/build/out";
              closure = [ ];
            }
          );
        cases = {
          refused = attrsFor [ "--filesystem=xdg-run/.flatpak" ];
          unsupported = attrsFor [ "--env-fd=3" ];
          invalid = attrsFor [ "--socket=telepathy" ];
        };
      in
      pkgs.runCommand "flatnix-lib-bad-overrides" { } (
        lib.concatStrings (
          lib.mapAttrsToList (n: a: ''
            if NIX_ATTRS_JSON_FILE=${a} ${fl.mkprofile}/bin/flatnix-mkprofile wrap 2> err-${n}; then
              echo "case ${n}: build unexpectedly succeeded"; exit 1
            fi
            cat err-${n}
            grep -q "apps.swayimg.permissions (swayimg-5.7): invalid finish-arg" err-${n}
          '') cases
        )
        + "touch $out\n"
      );

    mk-profile =
      let
        p = fl.mkProfile { package = pkgs.swayimg; };
      in
      pkgs.runCommand "flatnix-lib-mkprofile" { nativeBuildInputs = [ py ]; } ''
        test -f ${p}/org.flatnix.swayimg.profile.json
        grep -q '"storeClosure": "${p}/org.flatnix.swayimg.closure"' ${p}/org.flatnix.swayimg.profile.json
        python3 -I -B -c 'import sys; sys.path.insert(0, "${mkprofileLib}")
        from flatnix_mkprofile.cli import main
        sys.exit(main(["check-profile", "--schema", "${schema}", "${p}/org.flatnix.swayimg.profile.json"]))'
        touch $out
      '';

    resolve-app-id =
      let
        r = fl.resolveAppId { package = pkgs.remmina; };
      in
      pkgs.runCommand "flatnix-lib-resolve" { nativeBuildInputs = [ pkgs.jq ]; } ''
        jq -e '.decision == "wrapped" and .groups[0].appId == "org.remmina.Remmina" and .groups[0].method == "metainfo"' ${r}
        touch $out
      '';

    parse-finish-args =
      let
        r = fl.parseFinishArgs [
          "--share=network"
          "--device-if=all:!has-input-device"
          "--filesystem=~/Music:ro"
        ];
      in
      pkgs.runCommand "flatnix-lib-finish-args" { nativeBuildInputs = [ pkgs.jq ]; } ''
        jq -e '.context.shared == ["network"] and .context.devices == ["if:all:!has-input-device"] and .context.filesystems == ["~/Music:ro"]' ${r}
        touch $out
      '';

    report =
      let
        r = fl.report { exclude = [ "remmina" ]; } [
          pkgs.gnome-text-editor
          pkgs.hello
          pkgs.foot
          pkgs.remmina
          pkgs.swayimg
          fakeHostCode
          fakeCode
          fakeSession
        ];
      in
      pkgs.runCommand "flatnix-lib-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt
        grep -q "CHECK: possible Flathub match com.visualstudio.code" ${r}/report.txt
        grep -q "CHECK: Chromium/Electron app (lib/hostcode/chrome-sandbox); its own sandbox cannot start in flatnix, so it is disabled" ${r}/report.txt
        grep -q "CHECK: Chromium's own sandbox is DISABLED (ELECTRON_DISABLE_SANDBOX=1)" ${r}/report.txt
        grep -q "CHECK: host-escape grants not applied: org.freedesktop.Flatpak=talk" ${r}/report.txt
        grep -q "CHECK: system component; desktop entries io.example.WmSettings.desktop" ${r}/report.txt
        jq -e '[.packages[] | .decision] == ["wrapped","passthrough","not-wrapped","not-wrapped","wrapped","wrapped","wrapped","passthrough"]' ${r}/report.json
        jq -e '.packages[2].reason == "builtin-exclude" and .packages[3].reason == "excluded"' ${r}/report.json
        jq -e '.packages[4].groups[0].appId == "org.flatnix.swayimg"' ${r}/report.json
        # informational broad-grant listing (Flathub org.gnome.TextEditor has filesystems=host)
        grep -q "NOTE: broad Flathub filesystem grant: host" ${r}/report.txt
        grep -q "^Broad filesystem grants kept from Flathub" ${r}/report.txt
        jq -e '.packages[0].groups[0].broadGrants == ["host"]' ${r}/report.json
        jq -e '[.broadGrants[] | select(.appId == "org.gnome.TextEditor")] | length == 1' ${r}/report.json
        jq -e '[.broadGrants[] | select(.appId == "org.flatnix.swayimg")] | length == 0' ${r}/report.json
        touch $out
      '';
  };
in
checks
// {
  all = pkgs.linkFarm "flatnix-lib-tests" (
    lib.mapAttrsToList (name: path: { inherit name path; }) checks
  );
}
