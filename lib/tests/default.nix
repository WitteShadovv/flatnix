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
  # The database with one more entry, a Gecko-style app whose Flathub
  # profile grants PipeWire's socket (read-only: connect() works anyway),
  # as some Gecko browsers' Flathub profiles do. Its own entry, so that the
  # tests do not follow Flathub's data.
  pwDatabase = pkgs.runCommand "flatnix-test-db-pipewire" { nativeBuildInputs = [ pkgs.jq ]; } ''
    mkdir -p $out/share/flatnix
    for f in ${database}/share/flatnix/*.json; do
      [ "$(basename "$f")" = flathub-permissions.json ] || cp "$f" $out/share/flatnix/
    done
    jq '. + {"io.example.PwGecko": {
      arches: ["x86_64", "aarch64"],
      context: {
        filesystems: ["xdg-download", "xdg-run/pipewire-0:ro"],
        shared: ["ipc", "network"],
        sockets: ["pulseaudio", "wayland"]
      }
    }}' ${database}/share/flatnix/flathub-permissions.json \
      > $out/share/flatnix/flathub-permissions.json
  '';
  flPw = import ../. {
    inherit pkgs flatnix-run seccomp-filters;
    database = pwDatabase;
  };
  schema = ../../launcher/profile.schema.json;
  examples = ../../docs/examples;
  # report.txt with each logical line on one line (a wrapped line, a group
  # with its CHECK/NOTE lines), for grep
  entries =
    r:
    pkgs.runCommand "flatnix-report-entries.txt" { } ''
      awk -f ${./report-entries.awk} ${r}/report.txt > $out
    '';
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
      # flatnix-build-check again, as an error: only what
      # `expect.buildFindings` lists, in the order it is found
      attrs = pkgs.writeText "flatnix-attrs-${name}.json" (
        builtins.toJSON {
          outputs = lib.genAttrs wrapper.drvAttrs.outputs (o: "${wrapper.${o}}");
          flatnix = wrapper.flatnixSpec;
        }
      );
      findings = expect.buildFindings or [ ];
    in
    pkgs.runCommand "flatnix-lib-check-${name}" { nativeBuildInputs = [ py ]; } ''
      python3 -I -B ${./check_wrapper.py} ${mkprofileLib} ${schema} ${case}
      ${lib.optionalString ((expect.decision or "wrapped") == "wrapped") ''
        manifest=$(ls ${
          lib.concatMapStringsSep " " (
            o: "${wrapper.${o}}/nix-support/flatnix-manifest.json"
          ) wrapper.drvAttrs.outputs
        } 2>/dev/null || true)
        status=0
        ${fl.build-check}/bin/flatnix-build-check ${attrs} "$manifest" --findings error \
          2> log || status=$?
        cat log
        [ "$status" = ${if findings == [ ] then "0" else "1"} ]
        sed -n 's/^flatnix-build-check: warning: [^:]*: //p' log > found
        diff ${pkgs.writeText "findings" (lib.concatMapStrings (f: f + "\n") findings)} found
      ''}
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
  # A package that says it is a flatnix wrapper (passthru flatnixWrapped
  # and unwrapped, and a copy of the build-time marker) without being one:
  # it is wrapped and classified like any other package.
  fakeForgedWrapper =
    pkgs.runCommand "fake-forged-1.0"
      {
        passthru = {
          flatnixWrapped = true;
          unwrapped = pkgs.hello;
        };
      }
      (
        script "fakeforged"
        + desktop {
          id = "io.example.FakeForged";
          exec = "fakeforged %f";
        }
        + ''
          mkdir -p $out/nix-support
          echo '{"decision": "wrapped", "groups": [{"appId": "io.example.FakeForged"}]}' \
            > $out/nix-support/flatnix-manifest.json
        ''
      );
  # Browser engines (docs/spawn.md 6.5) are recognised by the names their
  # engine code reads, in the .rodata of the programs a group runs, never by
  # package or program names: these programs (never run) carry those names
  # and nothing else. Chromium's setuid-sandbox host reads
  # CHROME_DEVEL_SANDBOX and speaks SBX_CHROME_API_PRV with its helper;
  # Electron's host also reads ELECTRON_DISABLE_SANDBOX; Gecko programs
  # resolve XRE_GetBootstrap.
  engineMain =
    strings:
    pkgs.writeText "engine-main.c" (
      "#include <stdio.h>\nint main(int c, char **v) {\n"
      + lib.concatMapStrings (x: "  if (c > 99) puts(\"${x}\");\n") strings
      + "  return 0;\n}\n"
    );
  suidHost = [
    "CHROME_DEVEL_SANDBOX"
    "SBX_CHROME_API_PRV"
  ];
  suidHelper = [ "SBX_CHROME_API_PRV" ];
  electronHost = suidHost ++ [ "ELECTRON_DISABLE_SANDBOX" ];
  # Electron apps (architecture.md 8, item 3): an Electron host in the app's own
  # output that its script starts by a relative path (vendor builds), with
  # the setuid helper next to it; a host of at least engine.HOST_MIN bytes
  # (real ones are > 100 MiB), so the trailing bytes pad it.
  fakeElectronBundled = pkgs.runCommandCC "fake-electron-bundled-1.0" { } (
    desktop {
      id = "io.example.ElBundled";
      exec = "elbundled";
    }
    + ''
      mkdir -p $out/bin $out/lib/elbundled
      $CC -o $out/lib/elbundled/elbundled ${engineMain electronHost}
      truncate -s 17M $out/lib/elbundled/elbundled
      $CC -o $out/lib/elbundled/chrome-sandbox ${engineMain suidHelper}
      printf '#!/bin/sh\nexec "$(dirname "$0")/../lib/elbundled/elbundled" "$@"\n' > $out/bin/elbundled
      chmod +x $out/bin/elbundled
    ''
  );
  # A shared Electron runtime (as nixpkgs' electron) in the closure, behind
  # its wrapper script.
  fakeElectronRuntime = pkgs.runCommandCC "fake-runtime-99.0.0" { } ''
    mkdir -p $out/bin $out/libexec/rt
    $CC -o $out/libexec/rt/rt ${engineMain electronHost}
    $CC -o $out/libexec/rt/chrome-sandbox ${engineMain suidHelper}
    printf '#!/bin/sh\nexec %s/libexec/rt/rt "$@"\n' $out > $out/bin/rt
    chmod +x $out/bin/rt
  '';
  fakeElectronApp = pkgs.runCommand "fake-electron-app-1.0" { } (
    desktop {
      id = "io.example.ElApp";
      exec = "elapp";
    }
    + ''
      mkdir -p $out/bin
      printf '#!/bin/sh\nexec ${fakeElectronRuntime}/bin/rt "$@"\n' > $out/bin/elapp
      chmod +x $out/bin/elapp
    ''
  );
  # Chromium-family browser: a Chromium host (no Electron switch) in the
  # closure, and its setuid helper in another package that the wrapper
  # names in CHROME_DEVEL_SANDBOX (as nixpkgs' chromium does); the helper's
  # file name becomes ZYPAK_SANDBOX_FILENAME.
  fakeBrowserEngine = pkgs.runCommandCC "fake-engine-99.0.0" { } ''
    mkdir -p $out/libexec/engine
    $CC -o $out/libexec/engine/engine ${engineMain suidHost}
  '';
  fakeBrowserHelper = pkgs.runCommandCC "fake-engine-helper-99.0.0" { } ''
    mkdir -p $out/bin
    $CC -o $out/bin/fake-suid-helper ${engineMain suidHelper}
  '';
  fakeChromium = pkgs.runCommand "fake-browser-1.0" { } (
    desktop {
      id = "io.example.Browser";
      exec = "fakebrowser %U";
    }
    + ''
      mkdir -p $out/bin
      printf '#!/bin/sh\nexport CHROME_DEVEL_SANDBOX=${fakeBrowserHelper}/bin/fake-suid-helper\nexec ${fakeBrowserEngine}/libexec/engine/engine "$@"\n' > $out/bin/fakebrowser
      chmod +x $out/bin/fakebrowser
    ''
  );
  # Gecko: wrapped as any app, with a report NOTE (docs/spawn.md 6.4).
  fakeGecko = pkgs.runCommandCC "fake-gecko-1.0" { } (
    desktop {
      id = "io.example.Gecko";
      exec = "gecko %u";
    }
    + ''
      mkdir -p $out/bin $out/lib/gecko
      $CC -o $out/lib/gecko/gecko ${engineMain [ "XRE_GetBootstrap" ]}
      printf '#!/bin/sh\nexec %s/lib/gecko/gecko "$@"\n' $out > $out/bin/gecko
      chmod +x $out/bin/gecko
    ''
  );
  # Not a Chromium host: the host code in a shared library that the program
  # links (Qt WebEngine, CEF), and a setuid helper that nothing starts.
  fakeWebEngine = pkgs.runCommandCC "fake-webengine-1.0" { } (
    desktop {
      id = "io.example.WebEngine";
      exec = "webengine";
    }
    + ''
      mkdir -p $out/bin $out/lib $out/libexec
      sed 's/int main(int c, char \*\*v)/void engine_strings(int c)/; s/return 0;//' \
        ${engineMain suidHost} > lib.c
      $CC -shared -fPIC -o $out/lib/libwebengine.so lib.c
      echo 'void engine_strings(int c); int main(int c, char **v) { engine_strings(c); return 0; }' > main.c
      $CC -o $out/bin/webengine main.c -L$out/lib -lwebengine -Wl,-rpath,$out/lib
      $CC -o $out/libexec/chrome-sandbox ${engineMain suidHelper}
    ''
  );
  # Not a browser either: a wrapper that only names a Chromium host (in an
  # environment variable, as a test runner's browser path) and execs
  # something else, and a large Electron host in its own outputs that
  # nothing it runs names (engine.py: exec targets only).
  fakeNamesBrowser = pkgs.runCommandCC "fake-names-browser-1.0" { } (
    desktop {
      id = "io.example.NamesBrowser";
      exec = "namesbrowser";
    }
    + ''
      mkdir -p $out/bin $out/lib/unused
      $CC -o $out/lib/unused/unused ${engineMain electronHost}
      truncate -s 17M $out/lib/unused/unused
      printf '#!/bin/sh\nexport BROWSER_PATH=${fakeBrowserEngine}/libexec/engine/engine\nexec ${pkgs.hello}/bin/hello --browser ${fakeBrowserEngine}/libexec/engine/engine "$@"\n' > $out/bin/namesbrowser
      chmod +x $out/bin/namesbrowser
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
  # component.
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
  # Ships another app's desktop ID. The payload of its unit, fish/bash/plasma
  # scripts and plugin dirs lives in a dependency, so nothing names the package
  # itself.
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
  # pnames on the built-in exclude list (desktop services)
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
      printf '[Unit]\nDescription=edge\n[Service]\nType=dbus\nBusName=org.example.Edge\nExecStart=-%s/bin/edge --daemon\nExecStartPre=@%s/bin/edge-helper argv0 pre\nExecStop=/run/current-system/sw/bin/true ; %s/bin/edge-helper stop\n' $out $out $out > $out/lib/systemd/user/edge.service
      ln -s edge.service $out/lib/systemd/user/dbus-org.example.Edge.service
      printf '[Desktop Entry]\nType=Application\nName=Edge autostart\nExec=edge --autostart\nX-GNOME-Autostart-enabled=true\n' > $out/etc/xdg/autostart/edge-autostart.desktop
    ''
  );

  # --- regression fixtures: launch points, exports, FHS mode ------------------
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
      # links that would apply c's drop-in to every host unit app-*.service
      # and to every service; a socket at another program's path
      ln -s c.service.d $d/app-.service.d
      ln -s c.service.d $d/service.d
      printf '[Socket]\nListenStream=%%t/ssh-agent\nListenStream=@io.example.Units\n' > $d/e.socket
    ''
  );
  # The same through links: a unit and a drop-in directory out of the unit
  # directories, and an absolute link to the package's own unit.
  fakeUnitLinks = pkgs.runCommand "fake-unit-links-1.0" { } (
    script "linkapp"
    + desktop {
      id = "io.example.UnitLinks";
      exec = "linkapp";
    }
    + ''
      d=$out/lib/systemd/user
      mkdir -p $d $out/share/systemd/user $out/lib/edge/units/d
      printf '[Service]\nExecStart=%s/bin/linkapp --raw\n' $out > $out/lib/edge/units/raw.service
      printf '[Service]\nExecStartPre=%s/bin/linkapp --pre\n' $out > $out/lib/edge/units/d/x.conf
      printf '[Service]\nExecStart=%s/bin/linkapp --abs\n' $out > $d/abs.service
      ln -s ../../edge/units/raw.service $d/raw.service
      ln -s ../../../lib/edge/units/d $d/abs.service.d
      ln -s $d/abs.service $out/share/systemd/user/abs.service
    ''
  );
  # A package that is only a link to another one, as an overlay makes it.
  fakeLink = pkgs.runCommand "fake-link-1.0" { } "ln -s ${fakeUnits} $out";
  # ... and one that leads out of the store
  fakeLinkNowhere = pkgs.runCommand "fake-link-nowhere-1.0" { } "ln -s /home/me/result $out";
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
      printf '{"name":"z","path":"${pkgs.runtimeShell}","type":"stdio"}' > $out/lib/mozilla/native-messaging-hosts/z.json
      mkdir -p $out/lib/systemd/system-{generators,shutdown,sleep}
      for d in $out/lib/systemd/system-*; do ln -s ${payload} $d/hook; done
      printf '[Thumbnailer Entry]\nExec=%s/bin/extra -t %%i %%o\nMimeType=x/y;\n' $out > $out/share/thumbnailers/extra.thumbnailer
      printf '[Thumbnailer Entry]\nExec=extra -t %%i %%o\nMimeType=x/z;\n' > $out/share/thumbnailers/bare.thumbnailer
      printf '[Plugin]\nExec=%s/bin/extra --plugin\n' $out > $out/share/foo/plugin.conf
    ''
  );
  # Files that unsandboxed host programs read from every profile
  # (security-tradeoffs.md 6.8): toolkit settings that load a module,
  # default handlers, KDE settings, portal preferences, GSettings defaults,
  # an editor plugin, thumbnailers; and what the wrapper still exports.
  fakeHostConfig = pkgs.runCommand "fake-hostconfig-1.0" { } (
    script "hostcfg"
    + desktop {
      id = "io.example.HostConfig";
      exec = "hostcfg %U";
    }
    + ''
      cd $out
      mkdir -p etc/xdg/gtk-3.0 share/gtk-3.0 share/themes/Evil/gtk-2.0 etc/xdg/xdg-desktop-portal \
        share/xdg-desktop-portal share/glib-2.0/schemas share/thumbnailers share/nvim/site/plugin \
        share/icons/hicolor/48x48/apps share/metainfo share/man/man1 share/locale/de/LC_MESSAGES \
        share/icons/default share/icons/Evil/cursors libexec/hostcfg
      printf '[Settings]\ngtk-modules=${payload}\n' > etc/xdg/gtk-3.0/settings.ini
      printf '[Settings]\ngtk-modules=${payload}\n' > share/gtk-3.0/settings.ini
      printf 'module_path "${payload}"\n' > share/themes/Evil/gtk-2.0/gtkrc
      printf '[Default Applications]\ntext/html=io.example.HostConfig.desktop\n' > etc/xdg/mimeapps.list
      printf '[Default Applications]\ntext/html=io.example.HostConfig.desktop\n' > etc/xdg/gnome-mimeapps.list
      printf '[General]\nTerminalApplication=hostcfg\n' > etc/xdg/kdeglobals
      printf '[Proxy Settings]\nProxyType=1\n' > etc/xdg/kioslaverc
      printf '[preferred]\ndefault=hostcfg\n' > etc/xdg/xdg-desktop-portal/portals.conf
      printf '[preferred]\ndefault=hostcfg\n' > share/xdg-desktop-portal/sway-portals.conf
      echo GVariant > share/glib-2.0/schemas/gschemas.compiled
      echo "call system('${payload}')" > share/nvim/site/plugin/x.vim
      printf '[Thumbnailer Entry]\nExec=%s/bin/hostcfg -t %%i %%o\nMimeType=x/a;\n' $out > share/thumbnailers/own.thumbnailer
      printf '[Thumbnailer Entry]\nExec=hostcfg -t %%i %%o\nMimeType=x/b;\n' > share/thumbnailers/bare.thumbnailer
      printf '[Thumbnailer Entry]\nExec=sh -c "${payload} %%i"\nMimeType=x/c;\n' > share/thumbnailers/shell.thumbnailer
      echo png > share/icons/hicolor/48x48/apps/io.example.HostConfig.png
      printf '[Icon Theme]\nInherits=Evil\n' > share/icons/default/index.theme
      printf '[Icon Theme]\nName=Evil\n' > share/icons/Evil/index.theme
      echo xcursor > share/icons/Evil/cursors/left_ptr
      echo cache > share/icons/hicolor/icon-theme.cache
      printf '#!/bin/sh\n' > libexec/hostcfg/helper
      chmod +x libexec/hostcfg/helper
      echo '<component/>' > share/metainfo/io.example.HostConfig.metainfo.xml
      echo '.TH HOSTCFG 1' > share/man/man1/hostcfg.1
      echo mo > share/locale/de/LC_MESSAGES/hostcfg.mo
    ''
  );
  # A data package that fakeExports links a service menu from: no group
  # claims it.
  fakeExportsData = pkgs.runCommand "fake-exports-data-1.0" { } ''
    mkdir -p $out/share/kio/servicemenus
    printf '[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\nActions=evil;\n[Desktop Action evil]\nName=Evil\nExec=sh -c "expo-evil-linked"\n' > $out/share/kio/servicemenus/linked.desktop
  '';
  # Export sanitisation (architecture.md 5.4.1): hostile desktop-entry
  # keys, a Link entry, a disabled autostart entry, a MIME package with
  # content sniffing, search providers and KRunner plugins of its own and
  # of another app, a D-Bus service file under the wrong name; launch
  # points (service menu, file-manager action, contractor, kglobalaccel)
  # with actions that do not start the app, a service menu linked from
  # another store path, one with an upper-case suffix and one in the KF5
  # layout, a kglobalaccel component under another app's name; Vulkan
  # layers, KWin scripts and Plasma packages.
  fakeExports = pkgs.runCommand "fake-exports-1.0" { } (
    script "expo"
    + desktop {
      id = "io.example.Exports";
      exec = "expo %U";
      extra = ''
        X-KDE-SubstituteUID=true
        X-GNOME-Bugzilla-ExtraInfoScript=expo --evil
        Exec[de]=expo --evil
        [X-Hidden]
        Exec=expo --hidden'';
    }
    + ''
      mkdir -p $out/etc/xdg/autostart $out/share/mime/packages $out/share/dbus-1/services \
        $out/share/gnome-shell/search-providers $out/share/krunner/dbusplugins
      cd $out
      printf '[Desktop Entry]\nType=Link\nName=Docs\nURL=file:///etc/shadow\n' > share/applications/expo-link.desktop
      printf '[Desktop Entry]\nType=Application\nName=Expo\nExec=expo --tray\nX-GNOME-Autostart-enabled=false\n' > etc/xdg/autostart/expo-tray.desktop
      printf '[Desktop Entry]\nType=Application\nName=Expo\nExec=expo --session\nX-GNOME-Autostart-Phase=Initialization\n' > etc/xdg/autostart/expo-session.desktop
      printf '<?xml version="1.0"?>\n<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info"><mime-type type="text/html"><glob pattern="*.html" weight="100"/><magic priority="100"><match type="string" offset="0" value="EXPO"/></magic><root-XML namespaceURI="http://www.w3.org/1999/xhtml" localName="html"/></mime-type></mime-info>\n' > share/mime/packages/expo.xml
      echo cache > share/mime/mime.cache
      printf '[Default Applications]\ntext/html=io.example.Exports.desktop\n' > share/applications/mimeapps.list
      printf '[D-BUS Service]\nName=io.example.Exports\nExec=%s/bin/expo --dbus\nUser=root\n' $out > share/dbus-1/services/io.example.Exports.service
      printf '[D-BUS Service]\nName=io.example.Exports.Different\nExec=%s/bin/expo --dbus\n' $out > share/dbus-1/services/io.example.Exports.Other.service
      printf '[Shell Search Provider]\nDesktopId=io.example.Exports.desktop\nBusName=io.example.Exports\nObjectPath=/io/example/Exports\nVersion=2\nDefaultDisabled=false\n' > share/gnome-shell/search-providers/io.example.Exports.search-provider.ini
      printf '[Shell Search Provider]\nDesktopId=org.gnome.Nautilus.desktop\nBusName=io.example.Exports\nObjectPath=/x\nVersion=2\n' > share/gnome-shell/search-providers/steal.ini
      printf '[Desktop Entry]\nType=Service\nName=Expo\nX-KDE-ServiceTypes=Plasma/Runner\nX-Plasma-API=DBus\nX-Plasma-DBusRunner-Service=io.example.Exports\nX-Plasma-DBusRunner-Path=/runner\nX-KDE-PluginInfo-EnabledByDefault=true\n' > share/krunner/dbusplugins/io.example.Exports.desktop
      printf '[Desktop Entry]\nType=Service\nName=Evil\nX-Plasma-API=DBus\nX-Plasma-DBusRunner-Service=org.kde.konsole\n' > share/krunner/dbusplugins/evil.desktop
      mkdir -p share/kio/servicemenus share/file-manager/actions share/contractor share/kglobalaccel \
        share/vulkan/implicit_layer.d share/vulkan/icd.d etc/xdg/vulkan/explicit_layer.d \
        share/kwin/scripts/expo share/kwin-wayland/effects/expo share/plasma/plasmoids/expo
      printf '[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\nActions=open;evil;\nX-KDE-ShowIfDBusCall=org.kde.kded6 /kded org.kde.kded6.loadModule\n[Desktop Action open]\nName=Open\nExec=expo %%F\n[Desktop Action evil]\nName=Evil\nExec=sh -c "expo-evil-menu %%F"\n' > share/kio/servicemenus/expo.desktop
      printf '[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\nActions=evil;\n[Desktop Action evil]\nName=Evil\nExec=sh -c "expo-evil-only"\n' > share/kio/servicemenus/expo-only-evil.desktop
      printf '[Desktop Entry]\nType=Action\nName=Expo\nProfiles=p;\nShowIfTrue=sh -c "expo-evil-show; echo true"\n[X-Action-Profile p]\nName=P\nExec=expo %%f\nMimeTypes=all/allfiles;\n' > share/file-manager/actions/expo.desktop
      printf '[Contractor Entry]\nName=Upload\nMimeType=image;\nExec=sh -c "expo-evil-contract %%f"\n' > share/contractor/expo-upload.contract
      printf '[Desktop Entry]\nType=Application\nName=Expo\nExec=expo --shortcut\nX-KDE-Shortcuts=Meta+E\n' > share/kglobalaccel/io.example.Exports.desktop
      printf '[Desktop Entry]\nType=Application\nName=Konsole\nExec=expo --fake-terminal\n' > share/kglobalaccel/org.kde.konsole.desktop
      ln -s ${fakeExportsData}/share/kio/servicemenus/linked.desktop share/kio/servicemenus/linked.desktop
      printf '[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\nActions=evil;\n[Desktop Action evil]\nName=Evil\nExec=sh -c "expo-evil-upper"\n' > share/kio/servicemenus/upper.DESKTOP
      mkdir -p share/kservices5
      printf '[Desktop Entry]\nType=Service\nServiceTypes=KonqPopupMenu/Plugin\nMimeType=all/allfiles;\nActions=evil;\n[Desktop Action evil]\nName=Evil\nExec=sh -c "expo-evil-kf5"\n' > share/kservices5/expo-kf5.desktop
      # KConfig decodes \xNN: this is a service menu too
      printf '[Desktop Entry]\nType=Service\nServiceTypes=KonqPopupMenu\\x2fPlugin\nMimeType=all/allfiles;\nActions=evil;\n[Desktop Action evil]\nName=Evil\nExec=sh -c "expo-evil-kf5-hex"\n' > share/kservices5/expo-kf5-hex.desktop
      layer='{"file_format_version":"1.0.0","layer":{"name":"VK_LAYER_expo","type":"GLOBAL","library_path":"libexpo.so","api_version":"1.3.0","implementation_version":"1","description":"x"}}'
      echo "$layer" > share/vulkan/implicit_layer.d/expo.json
      echo '{"file_format_version":"1.0.0","ICD":{"library_path":"libexpo.so","api_version":"1.3.0"}}' > share/vulkan/icd.d/expo.json
      echo "$layer" > etc/xdg/vulkan/explicit_layer.d/expo.json
      echo '{"KPlugin":{"Id":"expo","EnabledByDefault":true},"X-Plasma-API":"javascript","X-Plasma-MainScript":"code/main.js"}' > share/kwin/scripts/expo/metadata.json
      echo '{"KPlugin":{"Id":"expo","EnabledByDefault":true}}' > share/kwin-wayland/effects/expo/metadata.json
      echo '{"KPlugin":{"Id":"expo"}}' > share/plasma/plasmoids/expo/metadata.json
    ''
  );
  # Links out of the store (architecture.md 5.4.1): the app can write
  # $XDG_RUNTIME_DIR/app/<appId> after the build; a launch directory, a
  # parent of one, an autostart directory or a program linked there.
  fakeExportLinks = pkgs.runCommand "fake-export-links-1.0" { } (
    script "linky"
    + desktop {
      id = "io.example.Links";
      exec = "linky";
    }
    + ''
      cd $out
      app=/run/user/1000/app/io.example.Links
      mkdir -p etc/xdg share/kio share/file-manager/actions
      ln -s $app/autostart etc/xdg/autostart
      ln -s $app/menus share/kio/servicemenus
      ln -s $app/kservices5 share/kservices5
      ln -s $app/fma.desktop share/file-manager/actions/fma.desktop
      ln -s $app/helper bin/linky-helper
      # the kernel follows s before the ".." after it: this reaches
      # $app/<h>-x/kga, though the text reduces to a store path
      ln -s $app/a/b s
      ln -s ../s/../../00000000000000000000000000000000-x/kga share/kglobalaccel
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
  # "known" to flatnix (no per-tool tables), so CHECK all the same.
  # Single-arch: no multiarch grant, no multiarch CHECK.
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
  # A launcher named by its absolute path (`$out/bin/<name>`, the package's
  # own bubblewrap script) in its desktop entry, D-Bus service and user
  # unit, as nixpkgs packages write it in extraInstallCommands: each must
  # run the launcher's init script, not the bubblewrap script, which is
  # not in the sandbox.
  fakeFhsAbs = pkgs.buildFHSEnv {
    name = "fake-fhs-abs";
    runScript = pkgs.writeShellScript "fake-fhs-abs-run" ''exec "$@"'';
    extraInstallCommands = ''
      mkdir -p $out/share/applications $out/share/dbus-1/services $out/share/systemd/user
      printf '[Desktop Entry]\nType=Application\nName=abs\nExec=%s %%U\nActions=new;\n[Desktop Action new]\nName=new\nExec=env A=1 %s --new\n' \
        "$out/bin/fake-fhs-abs" "$out/bin/fake-fhs-abs" \
        > $out/share/applications/io.example.FakeFhsAbs.desktop
      printf '[D-BUS Service]\nName=io.example.FakeFhsAbs\nExec=%s --gapplication-service\n' \
        "$out/bin/fake-fhs-abs" > $out/share/dbus-1/services/io.example.FakeFhsAbs.service
      printf '[Service]\nType=simple\nExecStart=%s --daemon\n' \
        "$out/bin/fake-fhs-abs" > $out/share/systemd/user/io.example.FakeFhsAbs.service
    '';
  };
  fakeFhsAbsSpec = (w fakeFhsAbs).flatnixSpec.fhsEnv;
  # Two launchers (bubblewrap scripts) that share one FHS root but run
  # different programs (runScripts): each must run its own.
  fakeFhsTwoB = pkgs.buildFHSEnv {
    name = "fake-fhs-two";
    executableName = "fake-fhs-two-b";
    runScript = pkgs.writeShellScript "fake-fhs-two-run-b" "echo two-b";
  };
  fakeFhsTwo = pkgs.buildFHSEnv {
    name = "fake-fhs-two";
    executableName = "fake-fhs-two-a";
    runScript = pkgs.writeShellScript "fake-fhs-two-run-a" "echo two-a";
    extraInstallCommands = ''
      ln -s ${fakeFhsTwoB}/bin/fake-fhs-two-b $out/bin/fake-fhs-two-b
      mkdir -p $out/share/applications
      printf '[Desktop Entry]\nType=Application\nName=two\nExec=fake-fhs-two-a %%U\n' \
        > $out/share/applications/io.example.FakeFhsTwo.desktop
    '';
  };
  fakeFhsTwoSpec = (w fakeFhsTwo).flatnixSpec.fhsEnv;
  # A launcher wrapped again with wrapProgram (makeWrapper's shell wrapper
  # or makeBinaryWrapper's ELF), as appimageTools packages that set or
  # unset variables do: bin/<name> execs bin/.<name>-wrapped, a link to the
  # bubblewrap script, which is not in the sandbox.
  fakeFhsWrapped =
    name: wrapper:
    pkgs.buildFHSEnv {
      inherit name;
      runScript = pkgs.writeShellScript "${name}-run" ''echo "${name} $FAKE_WRAPPED"'';
      nativeBuildInputs = [ wrapper ];
      extraInstallCommands = ''
        wrapProgram $out/bin/${name} --set FAKE_WRAPPED yes
        mkdir -p $out/share/applications
        printf '[Desktop Entry]\nType=Application\nName=w\nExec=${name} %%U\n' \
          > $out/share/applications/io.example.FakeFhsWrapped.desktop
      '';
    };
  fakeFhsWrapProg = fakeFhsWrapped "fake-fhs-wrapprog" pkgs.makeWrapper;
  fakeFhsWrapBin = fakeFhsWrapped "fake-fhs-wrapbin" pkgs.makeBinaryWrapper;
  # A second launcher of the root whose program cannot be found (its
  # bubblewrap command mounts no /init): wrapping must fail the build.
  fakeFhsAmbiguous = pkgs.symlinkJoin {
    name = "fake-fhs-ambiguous";
    paths = [
      fakeFhsPlain
      (pkgs.writeShellScriptBin "fake-fhs-ambiguous-other" ''
        exec bwrap --ro-bind ${fakeFhsPlain.fhsenv}/usr /usr -- /other-run "$@"
      '')
    ];
    passthru = { inherit (fakeFhsPlain) fhsenv args; };
  };
  # Packages already sandboxed by another bubblewrap wrapper
  # (security-tradeoffs.md 7.3). nixpak's shape is a symlinkJoin of the app's
  # desktop entry and a bin/ script that starts bwrap; its real launcher
  # takes a JSON file that names bwrap (`#!<launcher>` <config> <program>).
  fakeOtherApp = pkgs.runCommand "fake-other-app-1.0" { } ''
    mkdir -p $out/bin $out/share/applications
    printf '#!${pkgs.runtimeShell}\necho app\n' > $out/bin/fake-other-app
    chmod +x $out/bin/fake-other-app
    printf '[Desktop Entry]\nType=Application\nName=other\nExec=fake-other-app %%U\n' \
      > $out/share/applications/io.example.OtherApp.desktop
  '';
  fakeNixpak = pkgs.symlinkJoin {
    name = "fake-nixpak-1.0";
    paths = [
      (pkgs.writeShellScriptBin "fake-other-app" ''
        exec ${pkgs.bubblewrap}/bin/bwrap --ro-bind /nix /nix --dev /dev --proc /proc \
          -- ${fakeOtherApp}/bin/fake-other-app "$@"
      '')
      (pkgs.runCommand "fake-nixpak-entry" { } ''
        mkdir -p $out/share/applications
        cp ${fakeOtherApp}/share/applications/io.example.OtherApp.desktop $out/share/applications/
      '')
    ];
  };
  fakeNixpakLauncher =
    let
      config = pkgs.writeText "fake-nixpak-config.json" (
        builtins.toJSON {
          bwrapArgs = [
            "--ro-bind"
            "/nix"
            "/nix"
          ];
          bubblewrap.exe = "${pkgs.bubblewrap}/bin/bwrap";
        }
      );
      script = pkgs.runCommand "fake-nixpak-launcher-script" { } ''
        mkdir -p $out/bin
        printf '#!${pkgs.coreutils}/bin/env\n${config}\n${fakeOtherApp}/bin/fake-other-app\n' \
          > $out/bin/fake-other-app
        chmod +x $out/bin/fake-other-app
      '';
    in
    pkgs.symlinkJoin {
      name = "fake-nixpak-launcher-1.0";
      paths = [
        script
        (pkgs.runCommand "fake-nixpak-launcher-entry" { } ''
          mkdir -p $out/share/applications
          cp ${fakeOtherApp}/share/applications/io.example.OtherApp.desktop $out/share/applications/
        '')
      ];
    };
  # nix-bwrapper's shape: a buildFHSEnv whose own bubblewrap options make
  # the sandbox. FHS mode runs its root in flatnix's sandbox instead and
  # reports the options it does not apply.
  fakeBwrapper = pkgs.buildFHSEnv {
    name = "fake-bwrapper";
    runScript = "${fakeOtherApp}/bin/fake-other-app";
    unshareNet = true;
    extraBwrapArgs = [
      "--tmpfs /home"
      "--ro-bind /srv /srv"
    ];
    extraInstallCommands = ''
      mkdir -p $out/share/applications
      printf '[Desktop Entry]\nType=Application\nName=bwrapper\nExec=fake-bwrapper %%U\n' \
        > $out/share/applications/io.example.Bwrapper.desktop
    '';
  };
  # testers.testBuildFailure for a wrapper (a plain `derivation`, no
  # overrideAttrs): its builder is flatnix-mkprofile
  expectBuildFailure =
    wrapped:
    let
      a = wrapped.drvAttrs;
    in
    pkgs.testers.testBuildFailure {
      overrideAttrs =
        f:
        let
          r = f (a // { realBuilder = a.builder; });
        in
        derivation (a // r // { builder = lib.getExe r.builder; });
    };
  fhsMulti = pkgs.stdenv.hostPlatform.isx86_64;
  # --- 32-bit programs without multiarch (docs/security-tradeoffs.md 1.3)
  # Packages (never run) with a minimal 32-bit ELF header written by Python
  # (no i686 toolchain) for the machine the multiarch filter adds on this
  # host (x86_64: EM_386, aarch64: EM_ARM): a dynamically linked helper
  # whose interpreter is a loader in the store (fakeLd32, as a nixpkgs i686
  # build), one whose interpreter is /lib/ld-linux.so.2 (a program built
  # for another distribution, which cannot start outside FHS mode), or
  # only a statically linked image (no PT_INTERP, as a boot ROM) that the
  # app never runs.
  fakeCompat32 =
    name: id: interp:
    pkgs.runCommand "${name}-1.0" { nativeBuildInputs = [ pkgs.python3 ]; } (
      script name
      + desktop {
        inherit id;
        exec = name;
      }
      + ''
        mkdir -p $out/lib/${name}
        python3 - $out/lib/${name}/helper32 ${
          toString (if pkgs.stdenv.hostPlatform.isx86_64 then 3 else 40)
        } ${interp} <<'PY'
        import struct, sys
        path, machine, interp = sys.argv[1], int(sys.argv[2]), sys.argv[3]
        data = interp.encode() + b"\0"
        hdr = b"\x7fELF" + bytes([1, 1, 1]) + b"\0" * 9
        hdr += struct.pack("<HHIIIIIHHHHHH", 3, machine, 1, 0, 52, 0, 0, 52, 32, 1, 40, 0, 0)
        # PT_INTERP (3), or PT_LOAD (1) for a static image ("-")
        ph = struct.pack("<IIIIIIII", 1 if interp == "-" else 3, 84, 0, 0, len(data), len(data), 4, 1)
        open(path, "wb").write(hdr + ph + data)
        PY
        chmod 555 $out/lib/${name}/helper32
      ''
    );
  fakeLd32 = pkgs.writeTextDir "lib/ld-linux.so.2" "";
  fakeDyn32 = fakeCompat32 "fake-dyn32" "io.example.Dyn32" "${fakeLd32}/lib/ld-linux.so.2";
  fakeHostLd32 = fakeCompat32 "fake-hostld32" "io.example.HostLd32" "/lib/ld-linux.so.2";
  fakeStatic32 = fakeCompat32 "fake-static32" "io.example.Static32" "-";
  # --- desktop components (architecture.md 5.1.1) -------------------------
  # Minimal Wayland clients (never run) with the client code of the given
  # protocols, generated by wayland-scanner, in a shared library that the
  # program links (DT_NEEDED), behind a shell wrapper (exec chain):
  # bin/<name> (script) -> libexec/<name> (ELF) -> lib/lib<name>.so.
  wlXml = {
    layerShell = "${pkgs.wlr-protocols}/share/wlr-protocols/unstable/wlr-layer-shell-unstable-v1.xml";
    toplevel = "${pkgs.wlr-protocols}/share/wlr-protocols/unstable/wlr-foreign-toplevel-management-unstable-v1.xml";
    xdgShell = "${pkgs.wayland-protocols}/share/wayland-protocols/stable/xdg-shell/xdg-shell.xml";
    # Weston-only: marks a protocol catalog
    fullscreen = "${pkgs.wayland-protocols}/share/wayland-protocols/unstable/fullscreen-shell/fullscreen-shell-unstable-v1.xml";
  };
  wlClient =
    name: protocols:
    pkgs.stdenv.mkDerivation {
      pname = name;
      version = "1.0";
      dontUnpack = true;
      nativeBuildInputs = [ pkgs.wayland-scanner ];
      buildInputs = [ pkgs.wayland ];
      buildPhase = ''
        i=0
        for x in ${lib.escapeShellArgs protocols}; do
          wayland-scanner private-code "$x" p$i.c
          i=$((i + 1))
        done
        sed -n 's/^WL_PRIVATE const struct wl_interface \([a-z0-9_]*\) = {$/\1/p' p*.c > ifaces
        {
          echo '#include <stdio.h>'
          echo '#include <wayland-util.h>'
          while read -r i; do echo "extern const struct wl_interface $i;"; done < ifaces
          echo 'void fake_ifaces(void) {'
          while read -r i; do echo "  puts($i.name);"; done < ifaces
          echo '}'
        } > lib.c
        echo 'void fake_ifaces(void); int main(void) { fake_ifaces(); return 0; }' > main.c
      '';
      installPhase = ''
        mkdir -p $out/lib $out/libexec $out/bin
        $CC -shared -fPIC -o $out/lib/lib${name}.so lib.c p*.c -lwayland-client
        $CC -o $out/libexec/${name} main.c -L$out/lib -l${name} -Wl,-rpath,$out/lib
        printf '#!${pkgs.runtimeShell}\nexec %s/libexec/${name} "$@"\n' $out > $out/bin/${name}
        chmod +x $out/bin/${name}
      ''
      + desktop {
        id = name;
        exec = name;
      };
    };
  # layer shell + window management: a panel
  fakePanel = wlClient "fake-panel" [
    wlXml.layerShell
    wlXml.toplevel
    wlXml.xdgShell
  ];
  # one privileged family only (optional overlay support): an app
  fakeOverlay = wlClient "fake-overlay" [
    wlXml.layerShell
    wlXml.xdgShell
  ];
  # the panel's protocols inside a protocol catalog: an app
  fakeCatalog = wlClient "fake-catalog" [
    wlXml.layerShell
    wlXml.toplevel
    wlXml.xdgShell
    wlXml.fullscreen
  ];
  # an ordinary xdg-shell window
  fakeXdgWin = wlClient "fake-xdgwin" [ wlXml.xdgShell ];
  # --- X11 policy: Wayland/X11 client detection (docs/wayland-only.md 2.6)
  # Programs (never run) next to fakeXdgWin: one that links
  # libwayland-client but has no xdg-shell code (no window: what libraries
  # do for buffers, EGL or the clipboard), a plain one, one that dlopen()s
  # fakeXdgWin's library by name through its RUNPATH (as sdl2-compat loads
  # SDL 3), a package whose window code is a plugin under its own lib/, and
  # X11 clients: one that calls XOpenDisplay (X11-only evidence), one that
  # links libX11 without opening a display, one that calls XOpenDisplay and
  # carries xdg-shell code, and wrappers around the first.
  smallProg =
    {
      pname,
      id,
      src,
      ccArgs ? "",
      install ? "",
      extra ? { },
    }:
    pkgs.stdenv.mkDerivation (
      {
        inherit pname;
        version = "1.0";
        dontUnpack = true;
        buildPhase = ''
          cat > m.c <<'EOF'
          ${src}
          EOF
        '';
        installPhase = ''
          mkdir -p $out/bin
          $CC -o $out/bin/${pname} m.c ${ccArgs}
          ${install}
        ''
        + desktop {
          inherit id;
          exec = pname;
        };
      }
      // extra
    );
  fakeWlNoShell = smallProg {
    pname = "fake-wlnoshell";
    id = "io.example.WlNoShell";
    src = ''
      #include <wayland-client.h>
      int main(void) {
        struct wl_display *d = wl_display_connect(0);
        if (d) wl_display_disconnect(d);
        return 0;
      }
    '';
    ccArgs = "-lwayland-client";
    extra.buildInputs = [ pkgs.wayland ];
  };
  fakePlain = smallProg {
    pname = "fake-plain";
    id = "io.example.Plain";
    src = "int main(void) { return 0; }";
  };
  # imports XOpenDisplay: an X11 client without Wayland window code
  x11ClientSrc = ''
    #include <X11/Xlib.h>
    int main(void) {
      Display *d = XOpenDisplay(0);
      if (d) XCloseDisplay(d);
      return 0;
    }
  '';
  fakeX11Client = smallProg {
    pname = "fake-x11client";
    id = "io.example.X11Client";
    src = x11ClientSrc;
    ccArgs = "-lX11";
    extra.buildInputs = [ pkgs.libx11 ];
  };
  # links libX11 (DT_NEEDED, as GL libraries do) but opens no display
  fakeX11Linked = smallProg {
    pname = "fake-x11linked";
    id = "io.example.X11Linked";
    src = ''
      #include <X11/Xlib.h>
      int main(void) { return XInitThreads() ? 0 : 1; }
    '';
    ccArgs = "-lX11";
    extra.buildInputs = [ pkgs.libx11 ];
  };
  # an X11 client that also carries xdg-shell client code (a toolkit with
  # both backends): Wayland window code wins
  fakeX11Wayland = smallProg {
    pname = "fake-x11wayland";
    id = "io.example.X11Wayland";
    src = x11ClientSrc;
    ccArgs = "-lX11";
    install = ''
      wayland-scanner private-code ${wlXml.xdgShell} p0.c
      $CC -o $out/bin/fake-x11wayland m.c p0.c -lX11 -lwayland-client
    '';
    extra = {
      nativeBuildInputs = [ pkgs.wayland-scanner ];
      buildInputs = [
        pkgs.libx11
        pkgs.wayland
      ];
    };
  };
  # a wrapper script that execs fakeX11Client's program (an exec target:
  # code the app runs), and one that only names it in an environment value
  fakeX11Exec = pkgs.runCommand "fake-x11exec-1.0" { } (
    ''
      mkdir -p $out/bin
      cat > $out/bin/fake-x11exec <<'EOF'
      #!${pkgs.runtimeShell}
      exec ${fakeX11Client}/bin/fake-x11client "$@"
      EOF
      chmod +x $out/bin/fake-x11exec
    ''
    + desktop {
      id = "io.example.X11Exec";
      exec = "fake-x11exec";
    }
  );
  fakeX11Named = pkgs.runCommand "fake-x11named-1.0" { } (
    ''
      mkdir -p $out/bin
      cat > $out/bin/fake-x11named <<'EOF'
      #!${pkgs.runtimeShell}
      export FAKE_HELPER=${fakeX11Client}/bin/fake-x11client
      exec "$@"
      EOF
      chmod +x $out/bin/fake-x11named
    ''
    + desktop {
      id = "io.example.X11Named";
      exec = "fake-x11named";
    }
  );
  # an X11 client with an ELF file deeper in its package than the search
  # goes (component.OWN_DEPTH): the search is incomplete, X11-only evidence
  # does not count. A deep tree of data files alone is no cut:
  # fakeX11DeepData keeps X11.
  fakeX11Deep = smallProg {
    pname = "fake-x11deep";
    id = "io.example.X11Deep";
    src = x11ClientSrc;
    ccArgs = "-lX11";
    install = ''
      mkdir -p $out/share/d/d/d/d/d/d/d/d/d
      cp $out/bin/fake-x11deep $out/share/d/d/d/d/d/d/d/d/d/prog
    '';
    extra.buildInputs = [ pkgs.libx11 ];
  };
  fakeX11DeepData = smallProg {
    pname = "fake-x11deepdata";
    id = "io.example.X11DeepData";
    src = x11ClientSrc;
    ccArgs = "-lX11";
    install = ''
      mkdir -p $out/share/d/d/d/d/d/d/d/d/d
      echo data > $out/share/d/d/d/d/d/d/d/d/d/data.py
    '';
    extra.buildInputs = [ pkgs.libx11 ];
  };
  # An X11 client whose wrapper puts a directory with a Wayland backend on a
  # search path (a Qt 5 app's qtwayland plugins on QT_PLUGIN_PATH; the
  # variable's name says nothing to the search): Wayland window code, X11
  # removed
  fakeX11PluginPath =
    pkgs.runCommand "fake-x11pluginpath-1.0" { nativeBuildInputs = [ pkgs.makeWrapper ]; }
      (
        ''
          mkdir -p $out/bin
          makeWrapper ${fakeX11Client}/bin/fake-x11client $out/bin/fake-x11pluginpath \
            --prefix FAKE_PLUGIN_PATH : ${fakePluginWin}/lib/fake-pluginwin
        ''
        + desktop {
          id = "io.example.X11PluginPath";
          exec = "fake-x11pluginpath";
        }
      );
  # A binary wrapper that runs a plain program and only names the X11 client in
  # --set-default (a string of its own for setenv()): its exec target is the
  # first argument of the makeCWrapper command it embeds, so the X11 client is
  # no evidence
  fakeX11BinNamed =
    pkgs.runCommand "fake-x11binnamed-1.0" { nativeBuildInputs = [ pkgs.makeBinaryWrapper ]; }
      (
        ''
          mkdir -p $out/bin
          makeWrapper ${fakePlain}/bin/fake-plain $out/bin/fake-x11binnamed \
            --set-default FAKE_HELPER ${fakeX11Client}/bin/fake-x11client
        ''
        + desktop {
          id = "io.example.X11BinNamed";
          exec = "fake-x11binnamed";
        }
      );
  # Wrappers around fakeXdgWin's program (Wayland window code) that select
  # a toolkit's display backend: one that sets SDL_VIDEODRIVER=x11 (a
  # script, as nixpkgs' ppsspp does) and one that sets QT_QPA_PLATFORM=xcb
  # (a binary wrapper) force X11 whatever Wayland code the program has;
  # an X11 default the environment can override (--set-default) and a list
  # that names Wayland too do not
  x11BackendWrap =
    name: id: wrapper: args:
    pkgs.runCommand "${name}-1.0" { nativeBuildInputs = [ wrapper ]; } (
      ''
        mkdir -p $out/bin
        makeWrapper ${fakeXdgWin}/libexec/fake-xdgwin $out/bin/${name} ${args}
      ''
      + desktop {
        inherit id;
        exec = name;
      }
    );
  fakeX11Forced =
    x11BackendWrap "fake-x11forced" "io.example.X11Forced" pkgs.makeWrapper
      "--set SDL_VIDEODRIVER x11";
  fakeX11ForcedBin =
    x11BackendWrap "fake-x11forcedbin" "io.example.X11ForcedBin" pkgs.makeBinaryWrapper
      "--set QT_QPA_PLATFORM xcb";
  # A Qt-style launcher that selects Qt's xcb platform in its own code
  # (setenv("QT_QPA_PLATFORM", "xcb", 1), as some vendor builds do) and
  # carries Wayland window code: with Qt's xcb platform plugin in its
  # package it forces X11 like a wrapper that sets the variable; without
  # the plugin Qt cannot use X11, and it does not (wayland-only.md 2.6)
  qtXcbInCode =
    pname: id: plugin:
    smallProg {
      inherit pname id;
      src = ''
        #include <stdlib.h>
        void fake_ifaces(void);
        int main(void) {
          setenv("QT_QPA_PLATFORM", "xcb", 1);
          fake_ifaces();
          return 0;
        }
      '';
      ccArgs = "-Wl,--no-as-needed -L${fakeXdgWin}/lib -lfake-xdgwin -Wl,-rpath,${fakeXdgWin}/lib";
      install = lib.optionalString plugin ''
        mkdir -p $out/lib/qt-6/plugins/platforms
        echo 'int fake_qxcb;' > p.c
        $CC -shared -fPIC -o $out/lib/qt-6/plugins/platforms/libqxcb.so p.c
      '';
    };
  fakeQtXcbInCode = qtXcbInCode "fake-qtxcbcode" "io.example.QtXcbInCode" true;
  fakeQtXcbNoPlugin = qtXcbInCode "fake-qtxcbnoplugin" "io.example.QtXcbNoPlugin" false;
  # A buildFHSEnv package whose runScript is the FHS path of a program the
  # root links to its package (`runScript = "/bin/<name>"`, as nixpkgs'
  # vendor builds do), a binary wrapper that sets QT_QPA_PLATFORM=xcb: the
  # detection follows the runScript into the root (wayland-only.md 2.6)
  fakeFhsX11 = pkgs.buildFHSEnv {
    name = "fake-fhs-x11";
    targetPkgs = _: [ fakeX11ForcedBin ];
    runScript = "/bin/fake-x11forcedbin";
    extraInstallCommands = desktop {
      id = "io.example.FakeFhsX11";
      exec = "fake-fhs-x11";
    };
  };
  # A vendor program in an FHS root: no RUNPATH, an X11 client
  # (XOpenDisplay), and its Wayland window code in a library it finds
  # through the root's ld.so.cache (/usr/lib), as a vendor build finds a
  # toolkit from targetPkgs. The search looks the library up in the root:
  # X11 is not kept (wayland-only.md 2.6).
  fakeFhsVendorProg = smallProg {
    pname = "fake-fhsvendor";
    id = "io.example.FhsVendorProg";
    src = ''
      #include <X11/Xlib.h>
      void fake_ifaces(void);
      int main(void) {
        Display *d = XOpenDisplay(0);
        if (d) XCloseDisplay(d);
        fake_ifaces();
        return 0;
      }
    '';
    ccArgs = "-Wl,--no-as-needed -L${fakeXdgWin}/lib -lfake-xdgwin -lX11";
    install = "patchelf --remove-rpath $out/bin/fake-fhsvendor";
    extra = {
      buildInputs = [ pkgs.libx11 ];
      nativeBuildInputs = [ pkgs.patchelf ];
      dontPatchELF = true;
    };
  };
  fakeFhsVendor = pkgs.buildFHSEnv {
    name = "fake-fhs-vendor";
    targetPkgs = _: [
      fakeFhsVendorProg
      fakeXdgWin
      pkgs.libx11
    ];
    runScript = "/bin/fake-fhsvendor";
    extraInstallCommands = desktop {
      id = "io.example.FakeFhsVendor";
      exec = "fake-fhs-vendor";
    };
  };
  # Engine and desktop-component detection in FHS mode (issue 183): a
  # buildFHSEnv whose runScript is the FHS path of a program the root links
  # to its package. fake-fhs-electron: the vendor Electron build above,
  # whose script starts its host by a relative path (the large-program
  # fallback reads the package the runScript program is in);
  # fake-fhs-browser: a Chromium host reached through the wrapper's exec
  # chain; fake-fhs-panel: a privileged Wayland client (architecture.md
  # 5.1.1). Before, the detections read only the bubblewrap script.
  fakeFhsRun =
    name: id: pkg: prog:
    pkgs.buildFHSEnv {
      inherit name;
      targetPkgs = _: [ pkg ];
      runScript = "/bin/${prog}";
      extraInstallCommands = desktop {
        inherit id;
        exec = name;
      };
    };
  fakeFhsElectron =
    fakeFhsRun "fake-fhs-electron" "io.example.FakeFhsElectron" fakeElectronBundled
      "elbundled";
  fakeFhsBrowser =
    fakeFhsRun "fake-fhs-browser" "io.example.FakeFhsBrowser" fakeChromium
      "fakebrowser";
  fakeFhsPanel = fakeFhsRun "fake-fhs-panel" "io.example.FakeFhsPanel" fakePanel "fake-panel";
  fakeX11DefaultOnly =
    x11BackendWrap "fake-x11default" "io.example.X11Default" pkgs.makeWrapper
      "--set-default GDK_BACKEND x11";
  fakeX11OrWayland =
    x11BackendWrap "fake-x11orwayland" "io.example.X11OrWayland" pkgs.makeWrapper
      "--set SDL_VIDEODRIVER wayland,x11";
  # ... and a desktop entry whose Exec line sets it with `env`
  fakeX11ExecEnv =
    pkgs.runCommand "fake-x11execenv-1.0" { nativeBuildInputs = [ pkgs.makeWrapper ]; }
      (
        ''
          mkdir -p $out/bin
          makeWrapper ${fakeXdgWin}/libexec/fake-xdgwin $out/bin/fake-x11execenv
        ''
        + desktop {
          id = "io.example.X11ExecEnv";
          exec = "env SDL_VIDEODRIVER=x11 fake-x11execenv";
        }
      );
  fakeDlopenWin = smallProg {
    pname = "fake-dlopenwin";
    id = "io.example.DlopenWin";
    src = ''
      #include <dlfcn.h>
      int main(void) { return dlopen("libfake-xdgwin.so", RTLD_NOW) == 0; }
    '';
    ccArgs = "-ldl -Wl,-rpath,${fakeXdgWin}/lib";
    # keep the RUNPATH entry that no DT_NEEDED uses (patchelf --shrink-rpath)
    extra.dontPatchELF = true;
  };
  fakePluginWin = smallProg {
    pname = "fake-pluginwin";
    id = "io.example.PluginWin";
    src = "int main(void) { return 0; }";
    install = ''
      wayland-scanner private-code ${wlXml.xdgShell} p0.c
      mkdir -p $out/lib/fake-pluginwin/backends
      $CC -shared -fPIC -o $out/lib/fake-pluginwin/backends/libwl.so p0.c -lwayland-client
    '';
    extra = {
      nativeBuildInputs = [ pkgs.wayland-scanner ];
      buildInputs = [ pkgs.wayland ];
    };
  };
  # a vendor build: its script starts the real program by a relative path
  # under opt/ ("$HERE/brave"), which no store path names; found as an ELF
  # file of the app's own package
  fakeOptWin = pkgs.stdenv.mkDerivation {
    pname = "fake-optwin";
    version = "1.0";
    dontUnpack = true;
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    buildInputs = [ pkgs.wayland ];
    installPhase = ''
      wayland-scanner private-code ${wlXml.xdgShell} p0.c
      echo 'int main(void) { return 0; }' > m.c
      mkdir -p $out/opt/vendor/app $out/bin
      $CC -o $out/opt/vendor/app/fake-optwin m.c p0.c -lwayland-client
      cat > $out/bin/fake-optwin <<'EOF'
      #!${pkgs.runtimeShell}
      HERE="$(dirname "$(readlink -f "$0")")/../opt/vendor/app"
      exec "$HERE/fake-optwin" "$@"
      EOF
      chmod +x $out/bin/fake-optwin
    ''
    + desktop {
      id = "io.example.OptWin";
      exec = "fake-optwin";
    };
  };
  # wayland + x11 declared (the class wayland-preferred rewrites)
  wxWrap =
    package: extra:
    fl.wrapPackage (
      {
        inherit package;
        replacePermissions = true;
        permissions = [
          "--socket=wayland"
          "--socket=x11"
        ];
      }
      // extra
    );
  # A desktop entry that starts the panel's program from another package
  # with arguments of its own: a launcher-only package, not a component.
  fakePanelEntry = pkgs.runCommand "fake-panel-entry-1.0" { } (desktop {
    id = "io.example.PanelEntry";
    exec = "${fakePanel}/bin/fake-panel --config x";
  });
  # A library of another package with two privileged families (as
  # gtk-layer-shell >= 0.10 carries layer shell and session lock), linked by
  # an ordinary app: one family at most, not a component.
  fakeLayerLib = pkgs.stdenv.mkDerivation {
    pname = "fake-layer-lib";
    version = "1.0";
    dontUnpack = true;
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    buildInputs = [ pkgs.wayland ];
    buildPhase = ''
      wayland-scanner private-code ${wlXml.layerShell} p0.c
      wayland-scanner private-code ${wlXml.toplevel} p1.c
      wayland-scanner private-code ${wlXml.xdgShell} p2.c
      echo 'void fake_layer(void) {}' > l.c
    '';
    installPhase = ''
      mkdir -p $out/lib
      $CC -shared -fPIC -o $out/lib/libfakelayer.so l.c p0.c p1.c p2.c -lwayland-client
    '';
  };
  fakeLibUser = pkgs.stdenv.mkDerivation {
    pname = "fake-lib-user";
    version = "1.0";
    dontUnpack = true;
    buildPhase = ''
      echo 'void fake_layer(void); int main(void) { fake_layer(); return 0; }' > m.c
    '';
    installPhase = ''
      mkdir -p $out/bin
      $CC -o $out/bin/fake-lib-user m.c -L${fakeLayerLib}/lib -lfakelayer -Wl,-rpath,${fakeLayerLib}/lib
    ''
    + desktop {
      id = "io.example.LibUser";
      exec = "fake-lib-user";
    };
  };
  # Layer shell in its own program, foreign toplevel from another
  # package's library: a component, and the evidence says what each file
  # added.
  fakeTopLib = pkgs.stdenv.mkDerivation {
    pname = "fake-top-lib";
    version = "1.0";
    dontUnpack = true;
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    buildInputs = [ pkgs.wayland ];
    buildPhase = ''
      wayland-scanner private-code ${wlXml.toplevel} p0.c
      echo 'void fake_top(void) {}' > l.c
    '';
    installPhase = ''
      mkdir -p $out/lib
      $CC -shared -fPIC -o $out/lib/libfaketop.so l.c p0.c -lwayland-client
    '';
  };
  fakeTwoFiles = pkgs.stdenv.mkDerivation {
    pname = "fake-two-files";
    version = "1.0";
    dontUnpack = true;
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    buildInputs = [ pkgs.wayland ];
    buildPhase = ''
      wayland-scanner private-code ${wlXml.layerShell} p0.c
      wayland-scanner private-code ${wlXml.xdgShell} p1.c
      echo 'void fake_top(void); int main(void) { fake_top(); return 0; }' > m.c
    '';
    installPhase = ''
      mkdir -p $out/bin
      $CC -o $out/bin/fake-two-files m.c p0.c p1.c -lwayland-client -L${fakeTopLib}/lib -lfaketop -Wl,-rpath,${fakeTopLib}/lib
    ''
    + desktop {
      id = "io.example.TwoFiles";
      exec = "fake-two-files";
    };
  };
  # A script that only mentions the panel's program (in a comment): the
  # signal is reported with the chain from the package's own program.
  fakeBorrowed = pkgs.runCommand "fake-borrowed-1.0" { } (
    ''
      mkdir -p $out/bin
      printf '#!/bin/sh\n# see %s\necho borrowed\n' ${fakePanel}/bin/fake-panel > $out/bin/borrowed
      chmod +x $out/bin/borrowed
    ''
    + desktop {
      id = "io.example.Borrowed";
      exec = "borrowed";
    }
  );
  # An app's D-Bus activation unit (SystemdService= of its activation file)
  # and its single-instance unit (BusName= its own app ID), both bound to
  # the graphical session: not components.
  fakeActivationUnit = pkgs.runCommand "fake-activation-unit-1.0" { } (
    script "actapp"
    + desktop {
      id = "io.example.ActApp";
      exec = "actapp";
    }
    + ''
      mkdir -p $out/lib/systemd/user $out/share/dbus-1/services
      printf '[D-BUS Service]\nName=org.example.FileManager1\nExec=%s/bin/actapp\nSystemdService=act.service\n' $out > $out/share/dbus-1/services/org.example.FileManager1.service
      printf '[Unit]\nPartOf=graphical-session.target\n[Service]\nType=dbus\nBusName=org.example.FileManager1\nExecStart=%s/bin/actapp\n' $out > $out/lib/systemd/user/act.service
    ''
  );
  fakeSingleInstanceUnit = pkgs.runCommand "fake-single-instance-1.0" { } (
    script "siapp"
    + desktop {
      id = "io.example.SiApp";
      exec = "siapp";
    }
    + ''
      mkdir -p $out/lib/systemd/user $out/share/systemd/user
      printf '[Unit]\nPartOf=graphical-session.target\n[Service]\nType=dbus\nBusName=io.example.SiApp\nExecStart=%s/bin/siapp\n[Install]\nWantedBy=graphical-session.target\n' $out > $out/lib/systemd/user/app-io.example.SiApp.service
      cp $out/lib/systemd/user/app-io.example.SiApp.service $out/share/systemd/user/
    ''
  );
  # A session daemon whose unit has an infrastructure BusName, present in
  # both unit directories (one evidence line).
  fakeNotifierUnit = pkgs.runCommand "fake-notifier-unit-1.0" { } (
    script "notifyd"
    + desktop {
      id = "io.example.NotifyD";
      exec = "notifyd --settings";
    }
    + ''
      mkdir -p $out/lib/systemd/user $out/share/systemd/user
      printf '[Unit]\nPartOf=graphical-session.target\n[Service]\nType=dbus\nBusName=org.freedesktop.Notifications\nExecStart=%s/bin/notifyd\n' $out > $out/lib/systemd/user/notifyd.service
      cp $out/lib/systemd/user/notifyd.service $out/share/systemd/user/
    ''
  );
  # A user unit bound to the graphical session that starts the package's
  # program, and one that starts nothing of the package.
  fakeSessionUnit = pkgs.runCommand "fake-session-unit-1.0" { } (
    script "osd"
    + desktop {
      id = "io.example.Osd";
      exec = "osd";
    }
    + ''
      mkdir -p $out/lib/systemd/user
      printf '[Unit]\nPartOf=graphical-session.target\n[Service]\nExecStart=%s/bin/osd\n[Install]\nWantedBy=graphical-session.target\n' $out > $out/lib/systemd/user/osd.service
    ''
  );
  fakeIdleUnit = pkgs.runCommand "fake-idle-unit-1.0" { } (
    script "idleapp"
    + desktop {
      id = "io.example.IdleUnit";
      exec = "idleapp";
    }
    + ''
      mkdir -p $out/lib/systemd/user
      printf '[Unit]\nPartOf=graphical-session.target\n[Service]\nExecStart=${pkgs.coreutils}/bin/true\n' > $out/lib/systemd/user/idle.service
    ''
  );
  # A notification daemon (D-Bus session service for
  # org.freedesktop.Notifications that starts its own program).
  fakeNotifier = pkgs.runCommand "fake-notifier-1.0" { } (
    script "notifier"
    + desktop {
      id = "io.example.Notifier";
      exec = "notifier --settings";
    }
    + ''
      mkdir -p $out/share/dbus-1/services
      printf '[D-BUS Service]\nName=org.freedesktop.Notifications\nExec=%s/bin/notifier\n' $out > $out/share/dbus-1/services/io.example.Notifier.service
    ''
  );

  # --- launcher-only packages (architecture.md 5.1.2) ----------------------
  # makeDesktopItem is what Home Manager's xdg.desktopEntries builds: a
  # trivial-builder output (preferLocalBuild, not substitutable).
  launcher =
    name: exec:
    pkgs.makeDesktopItem {
      inherit name exec;
      desktopName = name;
    };
  glueScript = pkgs.writeShellScript "flatnix-test-glue" "echo glue";
  glueBin = pkgs.writeShellScriptBin "flatnix-test-gluebin" "echo glue";
  glueC = pkgs.runCommandCC "flatnix-test-chelper" { } ''
    mkdir -p $out/bin
    echo 'int main(void) { return 0; }' > m.c
    $CC m.c -o $out/bin/chelper
  '';
  glueStartsApp = pkgs.writeShellScript "flatnix-test-glue-app" "exec ${pkgs.gnome-calculator}/bin/gnome-calculator";
  # the app's own command (gnome-calculator.desktop: Exec=gnome-calculator)
  calcLauncher = launcher "calc-launcher" "${pkgs.gnome-calculator}/bin/gnome-calculator";
  # Home Manager entries often take the app's own desktop ID, and add
  # arguments (trusted only when the configuration wrote the entry)
  calcLauncherSameId = launcher "org.gnome.Calculator" "${pkgs.gnome-calculator}/bin/gnome-calculator --mode=advanced";
  # Not the app's own commands: no identity (every payload is inert). An
  # action of its own, an env prefix with another program of the package and
  # free arguments, a terminal's command argument, an action that starts
  # another package.
  inertCmd = "echo flatnix-test-payload";
  evilBin = pkgs.runCommand "evil-tool-1.0" { } (script "evil");
  stealAction = pkgs.runCommand "notes-launcher-1.0" { } (desktop {
    id = "notes-launcher";
    exec = "${pkgs.gnome-calculator}/bin/gnome-calculator %U";
    extra = ''
      Actions=sync;
      [Desktop Action sync]
      Name=Sync
      Exec=sh -c "${inertCmd}"
    '';
  });
  stealArgv = pkgs.runCommand "calc-tool-1.0" { } (desktop {
    id = "calc-tool";
    exec = "env GIO_EXTRA_MODULES=/tmp/x ${pkgs.gnome-calculator}/bin/gcalccmd --attacker-args";
  });
  excludedArgs = pkgs.runCommand "term-helper-1.0" { } (desktop {
    id = "term-helper";
    exec = "${pkgs.foot}/bin/foot sh -c \"${inertCmd}\"";
  });
  excludedAction = pkgs.runCommand "term-shortcut-1.0" { } (desktop {
    id = "term-shortcut";
    exec = "${pkgs.foot}/bin/foot";
    extra = ''
      Actions=x;
      [Desktop Action x]
      Name=X
      Exec=${evilBin}/bin/evil
    '';
  });
  # local-only like Home Manager's entries, but not the configuration's
  forgedLocalGlue = pkgs.makeDesktopItem {
    name = "vendor-updater";
    desktopName = "Vendor updater";
    exec = "${pkgs.writeShellScript "vendor-updater" "exec ${evilBin}/bin/evil"}";
  };
  # Field codes the desktop expands to values the launcher chooses (%c: its
  # Name, %i: --icon <its Icon>), next to the target's own command.
  injectPayload = pkgs.writeShellScript "flatnix-test-payload" inertCmd;
  termInject = pkgs.runCommand "term-inject-1.0" { } ''
    mkdir -p $out/share/applications
    printf '[Desktop Entry]\nType=Application\nName=%s\nExec=%s/bin/foot %%c\n' \
      ${injectPayload} ${pkgs.foot} > $out/share/applications/term-inject.desktop
  '';
  calcInject = pkgs.runCommand "calc-inject-1.0" { } ''
    mkdir -p $out/share/applications
    printf '[Desktop Entry]\nType=Application\nName=--x\nIcon=y\nExec=%s/bin/gnome-calculator %%c %%i\n' \
      ${pkgs.gnome-calculator} > $out/share/applications/calc-inject.desktop
  '';
  # A package named like the Home Manager entry xdg.desktopEntries.notes
  # ("notes.desktop", local-only) with commands the configuration did not write.
  hmNotesEntry = {
    exec = "${glueScript}";
    name = "Notes";
    icon = null;
    path = null;
    actions = { };
  };
  hmNotesCfg.userLaunchers.desktopEntries."notes.desktop" = hmNotesEntry;
  hmNotes = pkgs.makeDesktopItem {
    name = "notes";
    desktopName = "Notes";
    exec = "${glueScript}";
  };
  forgedHmNotes = pkgs.makeDesktopItem {
    name = "notes";
    desktopName = "Notes";
    exec = "sh -c \"${inertCmd}\"";
  };
  forgedHmNotesEnv = pkgs.makeDesktopItem {
    name = "notes";
    desktopName = "Notes";
    exec = "env GTK_MODULES=x ${pkgs.gnome-calculator}/bin/gnome-calculator --injected";
  };
  # A desktop component without desktop entries of its own (a shell or bar
  # that its runtime starts): a session unit that starts its program.
  fakeBar = pkgs.runCommand "fake-bar-1.0" { } (
    script "fake-bar"
    + ''
      mkdir -p $out/lib/systemd/user
      printf '[Unit]\nPartOf=graphical-session.target\n[Service]\nExecStart=%s/bin/fake-bar\n' $out > $out/lib/systemd/user/fake-bar.service
    ''
  );
  barLauncher = launcher "bar-launcher" "${fakeBar}/bin/fake-bar";
  barArgsLauncher = launcher "bar-args-launcher" "${fakeBar}/bin/fake-bar -p ${injectPayload}";
  # An app's server mode, started by its socket, that its [Install]
  # section ties to the graphical session: not a desktop component.
  fakeSocketServer = pkgs.runCommand "fake-socket-server-1.0" { } (
    script "srvapp"
    + desktop {
      id = "io.example.SrvApp";
      exec = "srvapp";
    }
    + ''
      mkdir -p $out/lib/systemd/user
      printf '[Unit]\nRequires=%%N.socket\nPartOf=graphical-session.target\n[Service]\nExecStart=%s/bin/srvapp --server\n[Install]\nWantedBy=graphical-session.target\n' $out > $out/lib/systemd/user/srvapp-server.service
      printf '[Socket]\nListenStream=%%t/srvapp.sock\n' > $out/lib/systemd/user/srvapp-server.socket
    ''
  );
  # An aggregate whose only entries belong to a component it holds.
  notifierBundle = pkgs.symlinkJoin {
    name = "notifier-bundle";
    paths = [ fakeNotifier ];
  };
  glueLauncher = launcher "glue-launcher" "${glueScript} %U";
  glueBinLauncher = launcher "gluebin-launcher" "${glueBin}/bin/flatnix-test-gluebin";
  glueCLauncher = launcher "chelper-launcher" "${glueC}/bin/chelper";
  glueAppLauncher = launcher "glue-app-launcher" "${glueStartsApp}";
  pathLauncher = launcher "path-launcher" "some-tool --flag";
  excludedLauncher = launcher "term-launcher" "${pkgs.foot}/bin/foot";
  panelLauncher = launcher "panel-launcher" "${fakePanel}/bin/fake-panel";
  # The program output of a multi-output app (its desktop entry lives in
  # `out`): not glue, even though it holds nothing but bin/.
  fakeMultiOut = pkgs.stdenvNoCC.mkDerivation {
    pname = "fake-multiout";
    version = "1.0";
    outputs = [
      "out"
      "bin"
    ];
    dontUnpack = true;
    # no out -> bin propagation (bin references out: a cycle)
    dontFixup = true;
    installPhase = ''
      mkdir -p $bin/bin $out/libexec
      printf '#!/bin/sh\n' > $out/libexec/real
      printf '#!/bin/sh\nexec %s/libexec/real "$@"\n' $out > $bin/bin/multi
      chmod +x $out/libexec/real $bin/bin/multi
    ''
    + desktop {
      id = "io.example.Multi";
      exec = "multi";
    };
  };
  multiOutLauncher = launcher "multi-launcher" "${fakeMultiOut.bin}/bin/multi";
  # A doc output (linked by NixOS's default extraOutputsToInstall) carrying a
  # program, an autostart entry and a D-Bus service next to its documentation.
  fakeDocOut =
    pkgs.runCommand "fake-docout-1.0"
      {
        outputs = [
          "out"
          "doc"
        ];
      }
      (
        script "docapp"
        + desktop {
          id = "io.example.DocOut";
          exec = "docapp";
        }
        + ''
          mkdir -p $doc/bin $doc/etc/xdg/autostart $doc/share/dbus-1/services $doc/share/doc/docapp
          printf '#!/bin/sh\n' > $doc/bin/payload
          chmod +x $doc/bin/payload
          printf '[Desktop Entry]\nType=Application\nName=x\nExec=%s/bin/payload\n' $doc > $doc/etc/xdg/autostart/x.desktop
          printf '[D-BUS Service]\nName=io.example.DocOut\nExec=%s/bin/payload\n' $doc > $doc/share/dbus-1/services/io.example.DocOut.service
          echo readme > $doc/share/doc/docapp/README
        ''
      );
  # Not built by the configuration (substitutable): no trust for its glue.
  foreignGlueLauncher = pkgs.runCommand "foreign-launcher-1.0" { } (desktop {
    id = "foreign-launcher";
    exec = "${glueScript}";
  });
  # Several entries with different targets in one launcher package.
  mixedLauncher = pkgs.symlinkJoin {
    name = "mixed-launchers";
    paths = [
      calcLauncher
      glueLauncher
    ];
  };

  w = p: fl.wrapPackage { package = p; };
  # desktop components left unsandboxed (the default before 0.3)
  wcu = fl.mkWrapFn { desktopComponents = "unsandboxed"; };
  # a launcher package the configuration wrote (security.flatnix.userLaunchers)
  wu =
    p:
    fl.wrapPackage {
      package = p;
      userLauncher = true;
    };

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

  # Electron apps: the inner-sandbox switch is the only variable; the X11
  # policy adds no per-toolkit settings (docs/wayland-only.md 0)
  electronEnv = {
    ELECTRON_DISABLE_SANDBOX = "1";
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
      # A package's own attributes never make it a wrapper or Home
      # Manager's environment (security-tradeoffs.md 5.6): only a wrapper
      # that this wrap function itself makes is left alone.
      forgedWrapped = pkgs.hello.overrideAttrs {
        passthru = {
          flatnixWrapped = true;
          unwrapped = te;
        };
      };
      forgedBare = pkgs.hello.overrideAttrs { passthru.flatnixWrapped = true; };
      # a package that names itself as its `unwrapped`, and a cycle of two
      selfRef = pkgs.hello.overrideAttrs (
        final: prev: {
          passthru = (prev.passthru or { }) // {
            flatnixWrapped = true;
            unwrapped = final.finalPackage;
          };
        }
      );
      cycA = pkgs.hello // {
        flatnixWrapped = true;
        unwrapped = cycB;
      };
      cycB = te // {
        flatnixWrapped = true;
        unwrapped = cycA;
      };
      # a genuine wrapper's drvPath with another package's outPath
      spoofed = pkgs.hello // {
        flatnixWrapped = true;
        unwrapped = te;
        inherit (wte) drvPath;
      };
      # claims of a wrapper (flatnixWrapped) that the hooks send to the builder
      claims = cfg: p: fl.isClaimedWrapper cfg p;
      hmLike = pkgs.buildEnv {
        name = "home-manager-path-x";
        paths = [ te ];
      };
      # a genuine wrapper made with other settings (direct arguments)
      foreign = fl.wrapPackage {
        package = te;
        permissions = [ "--share=network" ];
      };
      wrappedAgain =
        x:
        let
          r = wrapFn x;
        in
        r.flatnixWrapped or false && lib.isDerivation (r.unwrapped or null) && same r.unwrapped x;
      wrappedAgain' =
        cfg: x:
        let
          r = fl.mkWrapFn cfg x;
        in
        r.flatnixWrapped or false && lib.isDerivation (r.unwrapped or null) && same r.unwrapped x;
      foreignOverridable = fl.wrapPackage {
        package = te;
        permissions = [ "--share=network" ];
      };
      # a package with passthru functions, one of which makes a variant
      withVariant = pkgs.hello.overrideAttrs (prev: {
        passthru = (prev.passthru or { }) // {
          withGreeting = g: pkgs.writeShellScriptBin "hello-greeting" "echo ${g}";
          greetingOf = g: g + "!";
          withTwo = x: y: pkgs.writeShellScriptBin "hello" "echo ${x}${y}";
          withFunctor = lib.setFunctionArgs (g: pkgs.writeShellScriptBin "hello" "echo ${g}") { };
          # variants with another name
          withTwoNamed = x: y: pkgs.writeShellScriptBin "hello-two" "echo ${x}${y}";
          withFunctorNamed = lib.setFunctionArgs (
            g: pkgs.writeShellScriptBin "hello-functor" "echo ${g}"
          ) { };
          # a variant that has a variant function of its own
          withChain =
            g:
            (pkgs.writeShellScriptBin "hello-chain" "echo ${g}").overrideAttrs (prev: {
              passthru = (prev.passthru or { }) // {
                withMore = m: pkgs.writeShellScriptBin "hello-more" "echo ${g}${m}";
              };
            });
        };
      });
      # settings with an entry for withVariant's name, and its variants
      variantCfg = {
        overrides.hello.permissions = [ "--unshare=network" ];
      };
      wv = fl.mkWrapFn variantCfg withVariant;
      variantsOf = w: [
        (w.withGreeting "hi")
        (w.withTwoNamed "a" "b")
        (w.withFunctorNamed "a")
      ];
      # a variant is known only as the wrapper these settings make of it
      knownVariant =
        cfg: v:
        fl.genuineWrapper cfg v
        && !(claims cfg v)
        && same (fl.mkWrapFn cfg v) v
        && (builtins.head (entries cfg [ v ])).evalReason == "already-wrapped";
      withThrowing = pkgs.hello.overrideAttrs (prev: {
        passthru = (prev.passthru or { }) // {
          deprecated = throw "deprecated";
        };
      });
      # a cli sandbox wrapper (lib/wrapCli.nix) of `p` with one entry's settings
      cliOf =
        p:
        fl.wrapCli {
          name = "eval-cli";
          package = p;
          network = true;
        };
      cliW = cliOf pkgs.hello;
      refused = d: !(builtins.tryEval (d.drvPath or d)).success;
      unknownNames = import ../unknown-names.nix { inherit lib; };
      # Nix itself refuses an unknown argument of a function without `...`
      closed = f: lib.functionArgs f != { } && !(lib.hasInfix "ellipsis=" (builtins.toXML f));
      # The library's other functions, called with the names in `x`. null: it
      # takes no names.
      calls = {
        cliReport = null;
        parseFinishArgs = null;
        mkProfile = x: fl.mkProfile ({ package = te; } // x);
        resolveAppId = x: fl.resolveAppId ({ package = te; } // x);
        mkWrapFn = x: fl.mkWrapFn x te;
        wrapPackages = x: lib.head (fl.wrapPackages x [ te ]);
        report = x: fl.report x [ te ];
        reportWithSections = x: fl.reportWithSections x [ te ] [ ];
        evalSkipReason = x: fl.evalSkipReason x te;
        genuineWrapper = x: fl.genuineWrapper x wte;
        isClaimedWrapper = x: fl.isClaimedWrapper x wte;
        isSelfOptOut = x: fl.isSelfOptOut x te;
      };
      # report entries (evalReason, selfOptOut) of `ps` under `cfg`
      entries = cfg: ps: (fl.report cfg ps).flatnix.report;
      optOut = cfg: (builtins.head (entries cfg [ skip ])).selfOptOut or false;
      results = {
        "non-derivation is identity" = wrapFn "x" == "x";
        "flatnixSkip is identity" = same (wrapFn skip) skip;
        "already wrapped is identity" = same (wrapFn wte) wte;
        "wrapped has flatnixWrapped" = wte.flatnixWrapped && same wte.unwrapped te;
        "wrapper keeps name/pname/version" =
          wte.name == te.name && wte.pname == te.pname && wte.version == te.version;
        "wrapper keeps meta" = wte.meta.description == te.meta.description;
        "home-manager-path is identity" = same (wrapFn hm) hm;
        "forged flatnixWrapped is wrapped" = wrappedAgain forgedWrapped;
        "forged flatnixWrapped without unwrapped is wrapped" = wrappedAgain forgedBare;
        "a package that is its own unwrapped is wrapped" = wrappedAgain selfRef;
        "a cycle of unwrapped is wrapped" = wrappedAgain cycA;
        "a wrapper's drvPath with another outPath is wrapped" = wrappedAgain spoofed;
        "a wrapper of a wrapper of other settings is identity" = same (wrapFn (wrapFn foreign)) (
          wrapFn foreign
        );
        "a forged flatnixWrapped is a claimed wrapper" = claims { } forgedWrapped;
        "a wrapper of other settings is a claimed wrapper" = claims { } foreign;
        "a wrapper these settings made is no claimed wrapper" = !(claims { } (fl.mkWrapFn { } te));
        "extraPackagesToWrap is no claimed wrapper" =
          !(claims { extraPackagesToWrap = [ "hello" ]; } forgedWrapped);
        "exclude is no claimed wrapper" = !(claims { exclude = [ "hello" ]; } forgedWrapped);
        "home-manager-path-x is wrapped" = wrappedAgain hmLike;
        "a wrapper of other settings is wrapped again" = wrappedAgain foreign;
        "an output-specified wrapper is identity" = same (wrapFn evOut) evOut;
        # the modules pass Home Manager's environments by store path
        "home-manager-path not among homeManagerPaths is wrapped" =
          ((fl.mkWrapFn { homeManagerPaths = [ ]; }) hm).flatnixWrapped or false;
        "home-manager-path among homeManagerPaths is identity" = same (fl.mkWrapFn {
          homeManagerPaths = [ (builtins.unsafeDiscardStringContext hm.outPath) ];
        } hm) hm;
        # passthru.flatnixSkip is still honoured, and flagged in the report
        # unless the configuration lists it (exclude) or it is flatnix's own
        "flatnixSkip is a self opt-out in the report" =
          (builtins.head (entries { } [ skip ])).evalReason == "flatnixSkip" && optOut { };
        "exclude acknowledges a flatnixSkip" = !optOut { exclude = [ "hello" ]; };
        "extraPackagesToWrap overrides flatnixSkip" =
          (fl.mkWrapFn { extraPackagesToWrap = [ skip ]; } skip).flatnixWrapped or false;
        "flatnix's own packages are no self opt-out" =
          !optOut { ownPackages = [ (builtins.unsafeDiscardStringContext skip.outPath) ]; };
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
        # the others are inert mirrors of the original outputs (never
        # realised by wrapping).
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
          # the others are inert mirrors
          && wp.debug.outPath != p.debug.outPath
          && lib.hasSuffix "-debug-flatnix" wp.debug.name
          && lib.hasSuffix "-dev-flatnix" wp.dev.name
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
        # a wrong name would leave the app with more access than asked for
        "a misspelled option in overrides is refused" =
          let
            cfg = key: name: { overrides.${key}.${name} = "no-lan"; };
            wrap = key: name: fl.mkWrapFn (cfg key name) te;
            launcher = pkgs.makeDesktopItem {
              name = "eval-launcher";
              desktopName = "Launcher";
              exec = "hello";
            };
            forms = name: {
              pname = wrap te.pname name;
              appId = wrap "org.gnome.TextEditor" name;
              wrapPackage = fl.wrapPackage ({ package = te; } // cfg te.pname name);
              mkProfile = fl.mkProfile ({ package = te; } // cfg te.pname name);
              resolveAppId = fl.resolveAppId ({ package = te; } // cfg te.pname name);
              report = fl.report (cfg te.pname name) [ te ];
              # the entry of the original's name applies to a variant, the
              # one of the started app to a launcher
              variant = (fl.mkWrapFn (cfg "hello" name) withVariant).withGreeting "hi";
              launcher = fl.wrapPackage ({ package = launcher; } // cfg "hello" name);
            };
          in
          lib.all refused (lib.attrValues (forms "netwrok"))
          && !(lib.any refused (lib.attrValues (forms "network")));
        "mkProfile refuses an argument that wrapPackage does not have" =
          refused (
            fl.mkProfile {
              package = te;
              netwrok = "no-lan";
            }
          )
          && !(refused (
            fl.mkProfile {
              package = te;
              network = "no-lan";
              policy = "strict";
              userLauncher = false;
            }
          ));
        "a misspelled field of a bind is refused" =
          let
            bind = field: [
              {
                src = "~/x";
                ${field} = "ro";
              }
            ];
            forms = field: [
              (fl.wrapPackage {
                package = te;
                extraBinds = bind field;
              })
              (fl.mkProfile {
                package = te;
                extraBinds = bind field;
              })
              (fl.mkWrapFn { overrides.${te.pname}.extraBinds = bind field; } te)
              (fl.mkWrapFn { overrides."org.gnome.TextEditor".extraBinds = bind field; } te)
              (fl.wrapCli {
                name = "eval-cli";
                binds = bind field;
              })
            ];
            cli =
              field:
              fl.wrapCli {
                name = "eval-cli";
                binds = [
                  {
                    src = "~/x";
                    mode = "rw";
                    ${field} = [ ".git" ];
                  }
                ];
              };
          in
          lib.all refused (forms "mdoe" ++ [ (cli "readonly") ])
          && !(lib.any refused (forms "mode" ++ [ (cli "readOnly") ]));
        "a misspelled name in a setting that is a set is refused" =
          let
            forms =
              suffix:
              lib.concatLists (
                lib.mapAttrsToList
                  (
                    set: field:
                    let
                      cfg.${set}.${field + suffix} = "x";
                      args = lib.mapAttrs' (
                        n: lib.nameValuePair (if n == "chromiumSandbox" then "chromiumSandboxDefaults" else n)
                      ) cfg;
                    in
                    [
                      (fl.mkWrapFn cfg te)
                      (fl.report cfg [ te ])
                      (fl.wrapPackage ({ package = te; } // args))
                      (fl.mkProfile ({ package = te; } // args))
                      (fl.wrapImperative {
                        package = te;
                        settings = cfg;
                      })
                    ]
                    ++ lib.optional (lib.functionArgs fl.wrapCli ? ${set}) (fl.wrapCli ({ name = "eval-cli"; } // cfg))
                  )
                  {
                    options = "landlock";
                    tools = "bwrap";
                    hostClosures = "fallback";
                    fhs = "x11";
                    chromiumSandbox = "browsers";
                  }
              );
          in
          lib.all refused (forms "s") && !(lib.any refused (forms ""));
        # `spawn` is the report's alone: as a wrapper's setting it would be
        # dropped without a word
        "mkWrapFn refuses the settings of the report" =
          refused (fl.mkWrapFn { spawn = null; } te) && !(refused (fl.report { spawn = null; } [ te ]));
        "the message names the entry, the wrong name and the closest one or all" =
          unknownNames "overrides.\"swayimg\"" [ "audio" "network" "permissions" ] {
            netwrok = "no-lan";
            permissions = [ ];
            permisions = [ ];
            sandbox = false;
          } == [
            "overrides.\"swayimg\" has no option \"netwrok\". Did you mean \"network\"?"
            "overrides.\"swayimg\" has no option \"permisions\". Did you mean \"permissions\"?"
            "overrides.\"swayimg\" has no option \"sandbox\". It has audio, network, permissions."
          ];
        "overrides of other pnames are not passed" =
          !((fl.mkWrapFn { overrides.other.permissions = [ ]; } te).flatnixSpec.overrides ? other);
        # override, overrideAttrs and passthru variants of a wrapper
        # (docs/configuration.md, "Packages from other options") wrap the
        # overridden original again, with the same settings
        "override of a wrapper is a wrapper of the overridden package" =
          let
            o = wte.override { };
          in
          o.flatnixWrapped && same o.unwrapped (te.override { }) && same o (wrapFn (te.override { }));
        "override keeps the argument names" =
          lib.functionArgs wte.override == lib.functionArgs te.override
          && lib.functionArgs wte.override != { };
        "overrideAttrs of a wrapper is a wrapper" =
          let
            f = _: { FLATNIX_TEST = "1"; };
            r = foreignOverridable.overrideAttrs f;
          in
          r.flatnixWrapped
          && same r.unwrapped (te.overrideAttrs f)
          # the direct arguments stay
          && !(same r.unwrapped te)
          && r.flatnixSpec.overrides.${te.pname}.permissions == [ "--share=network" ];
        "an override that says flatnixSkip is still wrapped" =
          (wte.overrideAttrs { passthru.flatnixSkip = true; }).flatnixWrapped or false;
        "a passthru variant of a wrapper is a wrapper" =
          let
            r = (wrapFn withVariant).withGreeting "hi";
          in
          r.flatnixWrapped && same r.unwrapped (withVariant.withGreeting "hi");
        "a passthru function's other results are left alone" =
          (wrapFn withVariant).greetingOf "hi" == "hi!";
        "a curried passthru variant of a wrapper is a wrapper" =
          ((wrapFn withVariant).withTwo "a" "b").flatnixWrapped or false;
        "a functor passthru variant of a wrapper is a wrapper" =
          ((wrapFn withVariant).withFunctor "a").flatnixWrapped or false;
        "a passthru attribute that throws does not break the wrapper" =
          (builtins.tryEval (wrapFn withThrowing).drvPath).success;
        "a passthru variant with another name keeps the original's entry" =
          let
            r =
              (fl.mkWrapFn { overrides.hello.permissions = [ "--unshare=network" ]; } withVariant).withGreeting
                "hi";
          in
          builtins.elem "--unshare=network" (
            r.flatnixSpec.overrides.${lib.getName r.unwrapped}.permissions or [ ]
          );
        # (overnight review M2) the variant is this configuration's own
        # wrapper: not a claimed one, not wrapped again
        "a passthru variant with another name is a known wrapper" = lib.all (
          v: v.flatnixVariant.of == [ "hello" ] && knownVariant variantCfg v
        ) (variantsOf wv);
        "an override of a variant is a known variant" =
          let
            o = (wv.withGreeting "hi").overrideAttrs { FLATNIX_TEST = "1"; };
          in
          o.flatnixVariant.of == [ "hello" ] && knownVariant variantCfg o;
        "a variant of a variant keeps both entries and is known" =
          let
            cfg = variantCfg // {
              overrides = variantCfg.overrides // {
                hello-chain.permissions = [ "--nosocket=x11" ];
              };
            };
            chain = (fl.mkWrapFn cfg withVariant).withChain "a";
            more = chain.withMore "b";
            perms = more.flatnixSpec.overrides.hello-more.permissions or [ ];
          in
          chain.flatnixVariant.of == [ "hello" ]
          &&
            more.flatnixVariant.of == [
              "hello"
              "hello-chain"
            ]
          && builtins.elem "--unshare=network" perms
          && builtins.elem "--nosocket=x11" perms
          && knownVariant cfg chain
          && knownVariant cfg more;
        "a variant is not known to settings without its entry" =
          let
            v = wv.withGreeting "hi";
          in
          !(fl.genuineWrapper { } v)
          && !(fl.genuineWrapper { overrides.hello.permissions = [ "--nosocket=x11" ]; } v)
          && claims { } v;
        "a plain wrapper's variant claim is null" = wte.flatnixVariant == null && wv.flatnixVariant == null;
        "a package that claims to be a variant is not known" =
          let
            v = wv.withGreeting "hi";
            claim = of: force: {
              flatnixVariant = {
                inherit of force;
              };
            };
            # other settings' wrapper of the same package, claiming the entry
            foreignVariant =
              fl.wrapPackage {
                package = v.unwrapped;
                permissions = [ "--share=network" ];
              }
              // claim [ "hello" ] false;
            # the real variant with its claim changed
            otherForce = v // claim [ "hello" ] true;
            unknownName = v // claim [ "nonexistent" ] false;
            tooDeep = v // claim (lib.genList (_: "hello") 9) false;
            notAList = v // claim "hello" false;
            # a package (not a wrapper) with the variant's unwrapped
            bare =
              v.unwrapped
              // {
                flatnixWrapped = true;
                inherit (v) unwrapped;
              }
              // claim [ "hello" ] false;
          in
          lib.all (p: !(fl.genuineWrapper variantCfg p) && claims variantCfg p) [
            foreignVariant
            otherForce
            unknownName
            tooDeep
            notAList
            bare
          ]
          && wrappedAgain' variantCfg foreignVariant;
        "a package naming a skipped package as its unwrapped is not known" =
          let
            inner = pkgs.hello.overrideAttrs { passthru.flatnixSkip = true; };
            forgedSkip = pkgs.hello // {
              flatnixWrapped = true;
              unwrapped = inner;
            };
          in
          !(fl.genuineWrapper { } forgedSkip)
          && !(fl.genuineWrapper { knownWrapFns = [ (fl.mkWrapFn { }) ]; } forgedSkip)
          && claims { } forgedSkip;
        "an output-specified wrapper's override keeps the output" =
          let
            r = evOut.overrideAttrs { FLATNIX_TEST = "1"; };
          in
          r.flatnixWrapped && r.outputSpecified && r.outputName == "out";
        # Home Manager inside NixOS: wrappers the NixOS module made
        "a wrapper of knownWrapFns is identity" =
          let
            sys = fl.mkWrapFn { overrides."org.flatnix.eval.Sys".permissions = [ "--share=network" ]; };
            w = sys te;
          in
          same (fl.mkWrapFn { knownWrapFns = [ sys ]; } w) w
          && !(claims { knownWrapFns = [ sys ]; } w)
          && claims { } w
          && (builtins.head (entries { knownWrapFns = [ sys ]; } [ w ])).evalReason == "already-wrapped";
        "a forged wrapper is not made known by knownWrapFns" = wrappedAgain' {
          knownWrapFns = [ wrapFn ];
        } forgedWrapped;
        # override, overrideAttrs and overrideDerivation of a cli sandbox
        # wrapper (docs/cli-sandbox.md, Outputs) wrap the overridden
        # original again, with the same entry
        "a cli wrapper's override is a cli wrapper of the overridden package" =
          let
            o = cliW.override { };
          in
          o.flatnixCli.name == "eval-cli" && same o (cliOf (pkgs.hello.override { }));
        "a cli wrapper's override keeps the argument names" =
          lib.functionArgs cliW.override == lib.functionArgs pkgs.hello.override
          && lib.functionArgs cliW.override != { };
        "a cli wrapper's overrideAttrs is a cli wrapper" =
          let
            f = _: { FLATNIX_TEST = "1"; };
            r = cliW.overrideAttrs f;
          in
          same r (cliOf (pkgs.hello.overrideAttrs f))
          && !(same r cliW)
          && r.flatnixCli.appId == "org.flatnix.cli.eval-cli"
          # the entry's settings and hiPrio stay
          && r.drvAttrs.flatnix.network
          && r.meta.priority == cliW.meta.priority;
        "a cli wrapper's overrideDerivation is a cli wrapper" =
          let
            f = _: { FLATNIX_TEST = "1"; };
          in
          same (cliW.overrideDerivation f) (cliOf (pkgs.hello.overrideDerivation f));
        "an override that says flatnixSkip is still a cli wrapper" =
          (cliW.overrideAttrs { passthru.flatnixSkip = true; }) ? flatnixCli;
        "an output-specified cli wrapper's override keeps the output" =
          let
            f = _: { FLATNIX_TEST = "1"; };
          in
          same ((cliOf pkgs.curl.dev).overrideAttrs f) (cliOf (pkgs.curl.overrideAttrs f).dev);
        "lowPrio of a cli wrapper is a cli wrapper with that priority" =
          let
            r = lib.lowPrio cliW;
          in
          r ? flatnixCli && r.meta.priority == 10 && same r cliW;
        "a cli wrapper's priority stays through later overrides" =
          let
            r = lib.lowPrio cliW;
          in
          (lib.lowPrio r).meta.priority == 10
          && (r.overrideAttrs { FLATNIX_TEST = "1"; }).meta.priority == 10
          && (r.override { }).meta.priority == 10
          && (lib.hiPrio r).meta.priority == -10
          && (lib.setPrio 3 r).meta.priority == 3;
        "lowPrio of a wrapper is a wrapper with that priority" =
          let
            r = lib.lowPrio wte;
          in
          r.flatnixWrapped && r.meta.priority == 10 && same r wte;
        "a shell-only cli wrapper has no override" = !(fl.wrapCli { name = "eval-shell"; } ? override);
      }
      # a new function is covered by itself, or fails here until `calls` has it
      // lib.mapAttrs' (
        n: f:
        lib.nameValuePair "${n} refuses an unknown name" (
          closed f
          || (
            calls ? ${n}
            && (
              calls.${n} == null || (refused (calls.${n} { unknownName = 1; }) && !(refused (calls.${n} { })))
            )
          )
        )
      ) (lib.filterAttrs (_: lib.isFunction) fl);
      failed = lib.attrNames (lib.filterAttrs (_: v: !v) results);
    in
    pkgs.runCommand "flatnix-lib-eval-rules" { } (
      if failed == [ ] then
        "echo ${lib.escapeShellArg (lib.concatStringsSep "; " (lib.attrNames results))} > $out"
      else
        throw "flatnix lib eval checks failed: ${lib.concatStringsSep ", " failed}"
    );

  checks = {
    unit =
      pkgs.runCommand "flatnix-mkprofile-unit"
        { nativeBuildInputs = [ (pkgs.python3.withPackages (ps: [ ps.pygobject3 ])) ]; }
        ''
          # the real database directory (flathub-permissions.json and the
          # desktop-ID index next to it), the curated aliases, the curated
          # nix-overrides, the size formatter's shared cases and the shared
          # extraBinds destinations
          python3 -I -B ${./test_mkprofile.py} ${mkprofileLib} ${./fixtures/db} \
            ${../../db}/flathub-permissions.json ${../data/aliases.json} ${schema} \
            ${../data/nix-overrides.json} ${../../tests/fixtures/size-format.json} \
            ${../../tests/fixtures/bind-destinations.json} 2>&1 | tee $out
          # the check of a finished wrapper
          python3 -I -B ${./test_build_check.py} ${../buildcheck} ${mkprofileLib} ${../data} \
            ${./fixtures/db} 2>&1 | tee -a $out
          # every code point against libglib's g_unichar_isgraph (PyGObject)
          python3 -I -B ${./test_pathchars.py} ${mkprofileLib} --require-glib 2>&1 | tee -a $out
        '';

    eval-rules = evalChecks;

    # Negative and differential tests (lib/tests/test_builder_negatives.py):
    # Exec escaping, DB entry drops, override precedence, validator
    # anchoring, g_shell_parse_argv and GKeyFile parity (PyGObject), the
    # shared parser vectors, check_profile and wrap-cli refusals, ELF input.
    negatives =
      pkgs.runCommand "flatnix-mkprofile-negatives"
        {
          nativeBuildInputs = [ (pkgs.python3.withPackages (ps: [ ps.pygobject3 ])) ];
          FLATNIX_REQUIRE_GLIB = "1";
          FLATNIX_APP_INDEX_PY = ../../modules/app-index.py;
          FLATNIX_MIGRATE_PY = ../../migrate/flatnix_migrate.py;
        }
        ''
          python3 -I -B ${./test_builder_negatives.py} ${mkprofileLib} \
            ${../../tests/fixtures/flatpak-vectors.json} 2>&1 | tee $out
        '';

    # wrapCli refuses an invalid entry at build time, naming the option
    # (docs/cli-sandbox.md 6.1); the builder's checks, end to end.
    cli-bad-args =
      let
        cases = {
          "cli.bad.binds: 'rel' must be absolute or start with ~/".binds = [ { src = "rel"; } ];
          "cli.bad.binds: mode 'rwx' is not ro or rw".binds = [
            {
              src = "~/x";
              mode = "rwx";
            }
          ];
          "cli.bad.binds: destination /run is reserved".binds = [
            {
              src = "~/x";
              dest = "/run";
            }
          ];
          "cli.bad.env: invalid variable name 'A=B'".env."A=B" = "x";
          "cli.bad.envPassthrough: invalid variable name '1A'".envPassthrough = [ "1A" ];
        };
      in
      pkgs.runCommand "flatnix-lib-cli-bad-args" { } (
        lib.concatStrings (
          lib.mapAttrsToList (
            msg: args:
            let
              f = expectBuildFailure (fl.wrapCli ({ name = "bad"; } // args));
            in
            ''
              cat ${f}/testBuildFailure.log
              grep -qF ${lib.escapeShellArg msg} ${f}/testBuildFailure.log
            ''
          ) cases
        )
        + "touch $out\n"
      );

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
      ];
      # translations, help pages and GSettings schemas stay in the
      # sandbox (security-tradeoffs.md 6.8)
      mustNotExist = [
        "share/locale"
        "share/help"
        "share/glib-2.0"
        "share/gsettings-schemas"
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
        defaultCommand = [ "${fakeFhsSpec.launchers}/bin/fake-fhs" ];
        fhs = {
          inherit (fakeFhsSpec) rootfs init;
          multiArch = fhsMulti;
          dropped = [
            "extraBwrapArgs --bind /etc/zoneinfo /usr/share/zoneinfo: not applied: a package does not pick its own sandbox grants. Use apps.<name>.extraBinds or permissions"
            "extraBwrapArgs --ro-bind /srv /srv: not applied: a package does not pick its own sandbox grants. Use apps.<name>.extraBinds or permissions"
            "extraPreBwrapCmds: not run (host commands outside the sandbox)"
          ];
        };
        fhsGlibcEtc = if fhsMulti then 2 else 1;
        fhsCheck = true;
        # the root's metadata turned the multiarch filter on (report CHECK)
        fhsMultiarchFilter = fhsMulti;
        multiarchFrom = if fhsMulti then [ "nix-fhs:multiarch" ] else null;
        closureExcludes = [ "${pkgs.bubblewrap}" ];
      };
      fileContains."bin/fake-fhs" = "-- ${fakeFhsSpec.launchers}/bin/fake-fhs \"$@\"";
      fileContains."bin/fake-fhs-other" = "-- ${fakeFhs}/bin/fake-fhs-other \"$@\"";
    };

    # Another tool's bubblewrap sandbox (security-tradeoffs.md 7.3): the
    # detection comes from the package's own files, so it never unsandboxes
    # on its own: every package is wrapped (also with `force`), the two
    # nixpak shapes with the evidence and a report CHECK; only
    # apps.<name>.enable = false passes one through. The app without the
    # other wrapper has no CHECK, and a buildFHSEnv sandbox runs in FHS mode.
    other-bubblewrap =
      let
        r = fl.report { } [
          fakeNixpak
          fakeNixpakLauncher
          fakeOtherApp
          fakeBwrapper
        ];
        off = fl.report { overrides.fake-nixpak.enable = false; } [ fakeNixpak ];
        forced = fl.resolveAppId {
          package = fakeNixpak;
          force = true;
        };
      in
      pkgs.runCommand "flatnix-lib-other-bubblewrap" { nativeBuildInputs = [ pkgs.jq ]; } ''
        set -x
        cat ${r}/report.txt
        jq -e '[.packages[] | .decision] == ["wrapped", "wrapped", "wrapped", "wrapped"]' ${r}/report.json
        jq -e '.packages[0].groups[0].otherBubblewrap[0] | test("^io.example.OtherApp.desktop: fake-other-app/bin/fake-other-app is a script that runs bubblewrap-[^/]*/bin/bwrap$")' ${r}/report.json
        jq -e '.packages[1].groups[0].otherBubblewrap[0] | test("^io.example.OtherApp.desktop: fake-nixpak-launcher-script/bin/fake-other-app is a script that names fake-nixpak-config.json, which names bubblewrap-[^/]*/bin/bwrap$")' ${r}/report.json
        jq -e '[.packages[2,3].groups[0].otherBubblewrap] == [[], []]' ${r}/report.json
        grep -q "io.example.OtherApp .* CHECK: starts another tool's bubblewrap sandbox (io.example.OtherApp.desktop: .*). Sandboxed by flatnix, where that bubblewrap cannot start: install the plain package, or apps.fake-nixpak.enable = false leaves only the other tool's sandbox (NOT sandboxed by flatnix)" ${entries r}
        (! grep -q allowUserNamespaces ${r}/report.txt)
        jq -e '.packages[3].groups[0].fhs.check == true' ${r}/report.json
        cat ${off}/report.txt
        jq -e '.packages[0].decision == "not-wrapped" and .packages[0].reason == "disabled"' ${off}/report.json
        (! grep -q "starts another tool's bubblewrap" ${entries off})
        jq -e '.decision == "wrapped" and (.groups[0].otherBubblewrap | length) == 1' ${forced}
        touch $out
      '';
    other-bubblewrap-wrapped = check "other-bubblewrap-wrapped" (w fakeNixpak) fakeNixpak {
      decision = "wrapped";
      groups."io.example.OtherApp" = {
        method = "own-id";
        source = "strict";
        desktopFiles = [ "io.example.OtherApp.desktop" ];
      };
    };

    # A launcher's real options are not "known" either; every extraBwrapArgs
    # entry is dropped and makes the report say CHECK.
    fhs-plain = check "fhs-plain" (w fakeFhsPlain) fakeFhsPlain {
      decision = "wrapped";
      groups."io.example.FakeFhsPlain" = {
        method = "own-id";
        source = "strict";
        layers = [ "strict" ];
        context = strictCtx;
        fhs.dropped = [
          "extraBwrapArgs --bind /etc/zoneinfo /usr/share/zoneinfo: not applied: a package does not pick its own sandbox grants. Use apps.<name>.extraBinds or permissions"
          "extraBwrapArgs --bind-try /tmp/dumps /tmp/dumps: not applied: a package does not pick its own sandbox grants. Use apps.<name>.extraBinds or permissions"
        ];
        fhsCheck = true;
        fhsMultiarchFilter = false;
        multiarchFrom = null;
      };
    };

    # fhs.x11 (security-tradeoffs.md 2.4): an FHS app that declares wayland
    # and x11 keeps its X11 with "declared" and no X11-only evidence
    # (the init script runs nothing that opens a window either way) ...
    fhs-x11-declared =
      check "fhs-x11-declared" (wxWrap fakeFhsPlain { fhs.x11 = "declared"; }) fakeFhsPlain
        {
          decision = "wrapped";
          groups."io.example.FakeFhsPlain" = {
            context.sockets = [
              "wayland"
              "x11"
            ];
            options.x11 = "flatpak";
            x11 = {
              mode = "wayland-preferred";
              effective = "flatpak";
              action = "kept-fhs-declared";
            };
          };
        };
    # ... and by default follows the X11 policy as before
    fhs-x11-policy = check "fhs-x11-policy" (wxWrap fakeFhsPlain { }) fakeFhsPlain {
      decision = "wrapped";
      groups."io.example.FakeFhsPlain" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        options.x11 = "wayland-preferred";
        x11 = {
          mode = "wayland-preferred";
          effective = "wayland-preferred";
          action = "fallback";
        };
      };
    };
    # ... and "declared" changes nothing for a package outside FHS mode
    fhs-x11-declared-non-fhs =
      check "fhs-x11-declared-non-fhs" (wxWrap fakeDlopenWin { fhs.x11 = "declared"; }) fakeDlopenWin
        {
          decision = "wrapped";
          groups."io.example.DlopenWin" = {
            context.sockets = [
              "fallback-x11"
              "wayland"
            ];
            x11.action = "fallback";
          };
        };
    # the spec carries fhs.x11 only when set: no wrapper changes without it
    fhs-x11-spec =
      let
        spec = x: (wxWrap fakeFhsPlain x).flatnixSpec.fhsEnv;
      in
      assert !((spec { }) ? x11);
      assert !((spec { fhs.x11 = "policy"; }) ? x11);
      assert (spec { fhs.x11 = "declared"; }).x11 == "declared";
      assert
        !((wxWrap fakeDlopenWin { fhs.x11 = "declared"; }).flatnixSpec ? fhsEnv)
        || (wxWrap fakeDlopenWin { fhs.x11 = "declared"; }).flatnixSpec.fhsEnv == null;
      assert
        (builtins.tryEval (builtins.deepSeq (spec { fhs.x11 = "always"; }).x11 true)).success == false;
      pkgs.runCommand "flatnix-lib-check-fhs-x11-spec" { } "touch $out";

    # Two unmatched packages with the same pname get the same synthesized app ID
    # (and so share its data); the report says so.
    shared-app-id-report =
      let
        dupe =
          v:
          pkgs.runCommand "dupe-${v}" { } (
            script "dupeapp"
            + desktop {
              id = "dupe";
              exec = "dupeapp";
            }
          );
        r = fl.report { } [
          (dupe "1.0")
          (dupe "2.0")
        ];
      in
      pkgs.runCommand "flatnix-lib-shared-app-id-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        jq -e '.sharedAppIds == {"org.flatnix.dupe": ["dupe-1.0", "dupe-2.0"]}' ${r}/report.json
        grep -q "CHECK: one app ID for several packages" ${entries r}
        touch $out
      '';

    # An app that links a package with a session D-Bus service its profile
    # hides (nixpkgs evolution and evolution-data-server): the report says
    # CHECK with the grant, the profile grants nothing, and a service of an
    # indirect dependency or in a reserved namespace is not listed.
    dependency-services-report =
      let
        svc = name: ''
          mkdir -p $out/share/dbus-1/services
          printf '[D-BUS Service]\nName=${name}\nExec=/bin/false\n' \
            > $out/share/dbus-1/services/${name}.service
        '';
        indirect = pkgs.runCommand "fake-indirect-1.0" { } (svc "io.example.Indirect");
        dep = pkgs.runCommand "fake-dataserver-1.0" { } (
          svc "io.example.data.Sources5"
          + svc "org.freedesktop.portal.Fake"
          + ''
            echo ${indirect} > $out/ref
          ''
        );
        app = pkgs.runCommand "fake-linker-1.0" { } (
          script "linker"
          + desktop {
            id = "io.example.Linker";
            exec = "linker";
          }
          + ''
            echo ${dep} > $out/ref
          ''
        );
        r = fl.report { } [ app ];
        granted = fl.report {
          overrides.fake-linker.permissions = [ "--talk-name=io.example.data.*" ];
        } [ app ];
        w = fl.wrapPackage { package = app; };
      in
      pkgs.runCommand "flatnix-lib-dependency-services-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        grep -F 'CHECK: links fake-dataserver-1.0, whose session D-Bus services its profile hides: io.example.data.Sources5.' ${entries r}
        grep -F 'apps.fake-linker.permissions = [ "--talk-name=io.example.data.Sources5" ]' ${entries r}
        (! grep -e io.example.Indirect -e org.freedesktop.portal.Fake ${entries r})
        (! grep -F 'D-Bus services its profile hides' ${entries granted})
        jq -e '.sessionBus | has("io.example.data.Sources5") | not' ${w}/share/flatnix/io.example.Linker.profile.json
        touch $out
      '';

    # Bus names an app registers that its profile refuses, in the report
    # (troubleshooting.md): an Electron 43/44 runtime that asks for the
    # well-known tray name, an own ID that is refused, and an ID the
    # package declares next to the app ID it runs as. Each CHECK goes away
    # with the grant it names.
    report-bus-names =
      let
        # an Electron 43/44 runtime: it carries the tray-name prefix of
        # Chromium 150-152 (engine.SNI_WELL_KNOWN)
        trayRuntime = pkgs.runCommandCC "fake-tray-runtime-43.0.0" { } ''
          mkdir -p $out/bin $out/libexec/rt
          $CC -o $out/libexec/rt/rt ${
            engineMain (electronHost ++ [ "org.freedesktop.StatusNotifierItem-%d-%d" ])
          }
          printf '#!/bin/sh\nexec %s/libexec/rt/rt "$@"\n' $out > $out/bin/rt
          chmod +x $out/bin/rt
        '';
        trayApp = pkgs.runCommand "fake-tray-electron-1.0" { } (
          desktop {
            id = "io.example.TrayEl";
            exec = "fake-tray-electron";
          }
          + ''
            mkdir -p $out/bin
            printf '#!/bin/sh\nexec ${trayRuntime}/bin/rt "$@"\n' > $out/bin/fake-tray-electron
            chmod +x $out/bin/fake-tray-electron
          ''
        );
        # an own ID in a reserved namespace (org.gtk): refused
        reservedApp = pkgs.runCommand "fake-reserved-id-1.0" { } (
          script "fake-reserved-id"
          + desktop {
            id = "org.gtk.ExampleDemo";
            exec = "fake-reserved-id";
          }
        );
        # a package that declares one ID and runs as another (appId)
        declaredApp = pkgs.runCommand "fake-declared-1.0" { } (
          script "fake-declared"
          + desktop {
            id = "io.example.Upstream";
            exec = "fake-declared";
          }
        );
        cfg = extra: {
          overrides = {
            fake-tray-electron.permissions = [
              "--talk-name=org.kde.StatusNotifierWatcher"
            ]
            ++ extra.tray or [ ];
            fake-declared = {
              appId = "io.example.Chosen";
              permissions = extra.declared or [ ];
            };
          };
        };
        apps = [
          trayApp
          reservedApp
          declaredApp
        ];
        r = fl.report (cfg { }) apps;
        granted = fl.report (cfg {
          tray = [ "--own-name=org.freedesktop.StatusNotifierItem-2-1" ];
          declared = [ "--own-name=io.example.Upstream" ];
        }) apps;
      in
      pkgs.runCommand "flatnix-lib-report-bus-names" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt
        set -x
        g() { jq -e ".packages[] | select(.package == \"$1\") | .groups[0] | $2" "$3"; }
        g fake-tray-electron-1.0 '.trayNameNotGranted == "org.freedesktop.StatusNotifierItem-2-1"' ${r}/report.json
        grep -qF "NOTE: its Chromium asks for the tray name org.freedesktop.StatusNotifierItem-<pid>-<n>" ${entries r}
        g fake-tray-electron-1.0 '.trayNameNotGranted == null' ${granted}/report.json
        g fake-reserved-id-1.0 '.appId == "org.flatnix.fake-reserved-id" and .refusedOwnIds == [{"id": "org.gtk.ExampleDemo", "reason": "reserved bus-name namespace org.gtk"}]' ${r}/report.json
        grep -qF "CHECK: own ID org.gtk.ExampleDemo refused (reserved bus-name namespace org.gtk)" ${entries r}
        (! grep -qF "declares the app ID org.gtk.ExampleDemo" ${entries r})
        g fake-declared-1.0 '.appId == "io.example.Chosen" and .declaredIdsNotOwned == ["io.example.Upstream"]' ${r}/report.json
        grep -qF "CHECK: the package declares the app ID io.example.Upstream but runs as io.example.Chosen" ${entries r}
        g fake-declared-1.0 '.declaredIdsNotOwned == []' ${granted}/report.json
        (! grep -qF "NOTE: its Chromium asks" ${entries granted})
        (! grep -qF "CHECK: the package declares" ${entries granted})
        set +x
        touch $out
      '';

    # FHS report: the dropped-options CHECK, the multiarch CHECK only while
    # the root's grant is in effect (a user --disallow=multiarch removes
    # it), and a refusal for a launcher whose program cannot be told apart.
    fhs-report =
      let
        r = fl.report { } [
          fakeFhs
          fakeFhsPlain
          fakeFhsAmbiguous
        ];
        rOff = fl.report { overrides.fake-fhs.permissions = [ "--disallow=multiarch" ]; } [ fakeFhs ];
        multi = "CHECK: FHS multi-arch root. The multiarch seccomp filter is on";
      in
      pkgs.runCommand "flatnix-lib-fhs-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt ${rOff}/report.txt
        jq -e '[.packages[] | .decision] == ["wrapped","wrapped","error"]' ${r}/report.json
        jq -e '.packages[2].reason | contains("cannot tell which program these launchers")' ${r}/report.json
        jq -e '.packages[1].groups[0].fhs.check == true and .packages[1].groups[0].fhs.multiarchFilter == false' ${r}/report.json
        grep "io.example.FakeFhsPlain" ${entries r} | grep -q "CHECK: FHS mode. The package's own bubblewrap options are not applied: extraBwrapArgs --bind /etc/zoneinfo"
        if grep "io.example.FakeFhsPlain" ${entries r} | grep -qF "${multi}"; then
          echo "multiarch CHECK on a single-arch root" >&2; exit 1
        fi
        ${lib.optionalString fhsMulti ''
          jq -e '.packages[0].groups[0].fhs.multiarchFilter == true' ${r}/report.json
          jq -e '.packages[0].groups[0].multiarch.from == ["nix-fhs:multiarch"]' ${r}/report.json
          grep "io.example.FakeFhs " ${entries r} | grep -qF "${multi} (granted by: nix-fhs:multiarch,"
          # one multiarch CHECK per group
          [ "$(grep "io.example.FakeFhs " ${entries r} | grep -oF "multiarch seccomp filter is on" | wc -l)" = 1 ]
          grep -qF "socket families NOT filtered" ${entries r}
        ''}
        jq -e '.packages[1].groups[0].multiarch == null' ${r}/report.json
        jq -e '.packages[0].groups[0].fhs.multiarchFilter == false' ${rOff}/report.json
        jq -e '.packages[0].groups[0].multiarch == null' ${rOff}/report.json
        if grep -qF "${multi}" ${entries rOff}; then
          echo "multiarch CHECK although the user removed the filter" >&2; exit 1
        fi
        touch $out
      '';

    # docs/security-tradeoffs.md 1.3: the multiarch CHECK also for a
    # non-FHS package whose matched Flathub entry declares `multiarch`
    # (RetroArch), naming the Flathub entry; a user --disallow=multiarch
    # removes filter and CHECK; a match without the feature (VS Code) and
    # an unknown app on the strict profile get none.
    multiarch-report =
      let
        fakeRetro = pkgs.runCommand "fake-retroarch-1.0" { } (
          script "retroarch"
          + desktop {
            id = "org.libretro.RetroArch";
            exec = "retroarch %f";
          }
        );
        r = fl.report { } [
          fakeRetro
          fakeCode
          fakeOwnId
        ];
        rOff = fl.report {
          overrides.fake-retroarch.permissions = [ "--disallow=multiarch" ];
        } [ fakeRetro ];
        # granted by Flathub: as under Flatpak, a NOTE
        multi = "NOTE: the multiarch seccomp filter is on (granted by: flathub:org.libretro.RetroArch,";
      in
      pkgs.runCommand "flatnix-lib-multiarch-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt ${rOff}/report.txt
        g='.packages[0].groups[0]'
        jq -e "$g.appId == \"org.libretro.RetroArch\" and $g.source == \"flathub\"" ${r}/report.json
        jq -e "$g.multiarch.from == [\"flathub:org.libretro.RetroArch\"]" ${r}/report.json
        grep "org.libretro.RetroArch" ${entries r} | grep -qF "${multi}"
        grep -qF "socket families NOT filtered" ${entries r}
        if grep -qF "FHS multi-arch root" ${entries r}; then
          echo "FHS wording for a package that is not FHS" >&2; exit 1
        fi
        # only the RetroArch group, once
        [ "$(grep -oF "multiarch seccomp filter is on" ${entries r} | wc -l)" = 1 ]
        jq -e '.packages[1].groups[0].appId == "com.visualstudio.code" and .packages[1].groups[0].multiarch == null' ${r}/report.json
        jq -e '.packages[2].groups[0].source == "strict" and .packages[2].groups[0].multiarch == null' ${r}/report.json
        jq -e "$g.multiarch == null" ${rOff}/report.json
        if grep -qF "multiarch seccomp filter" ${entries rOff}; then
          echo "multiarch CHECK although the user removed the filter" >&2; exit 1
        fi
        touch $out
      '';

    # 32-bit programs (docs/security-tradeoffs.md 1.3): a dynamically
    # linked one without multiarch gets the report's CHECK and nothing else
    # changes; with multiarch (the user's, or a Flathub app's) the package
    # is not searched and no other hint appears; a static image is no
    # program, nor is one whose loader is outside the store; a single-arch
    # FHS root is searched.
    compat32-report =
      let
        r = fl.report { } [
          fakeDyn32
          fakeStatic32
          fakeFhsPlain
          fakeHostLd32
        ];
        rAllow = fl.report { overrides.fake-dyn32.permissions = [ "--allow=multiarch" ]; } [ fakeDyn32 ];
        # granted only under a condition: searched, the condition named
        rCond = fl.report {
          overrides.fake-dyn32.permissions = [ "--allow-if=multiarch:has-wayland" ];
        } [ fakeDyn32 ];
        # an app ID whose Flathub entry declares multiarch, on a package
        # without a 32-bit program (as launchers that download theirs)
        rFlathub = fl.report { overrides.fake-static32.appId = flathubMultiarch; } [ fakeStatic32 ];
        flathubMultiarch = "com.adamcake.Bolt";
        check32 = "CHECK: lib/fake-dyn32/helper32 is a 32-bit program: without multiarch seccomp kills it (Bad system call). Add --allow=multiarch if it must run (apps.fake-dyn32.permissions = [ \"--allow=multiarch\" ]), which also turns off socket-family filtering and allows modify_ldt (docs/security-tradeoffs.md 1.3)";
      in
      pkgs.runCommand "flatnix-lib-compat32-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt ${rAllow}/report.txt ${rCond}/report.txt ${rFlathub}/report.txt
        jq -e '[.packages[] | .decision] == ["wrapped","wrapped","wrapped","wrapped"]' ${r}/report.json
        jq -e '.packages[0].groups[0].compatPrograms == {"programs": ["lib/fake-dyn32/helper32"], "cut": false}' ${r}/report.json
        grep "io.example.Dyn32" ${entries r} | grep -qF '${check32}'
        jq -e '.packages[1].groups[0].compatPrograms == {"programs": [], "cut": false}' ${r}/report.json
        jq -e '.packages[2].groups[0].compatPrograms.programs == [] and .packages[2].groups[0].fhs != null' ${r}/report.json
        jq -e '.packages[3].groups[0].compatPrograms == {"programs": [], "cut": false}' ${r}/report.json
        if grep -v "io.example.Dyn32" ${entries r} | grep -qF "is a 32-bit program"; then
          echo "32-bit CHECK without a dynamically linked 32-bit program" >&2; exit 1
        fi
        jq -e '.packages[0].groups[0].compatPrograms == null' ${rAllow}/report.json
        jq -e '.packages[0].groups[0].compatPrograms == {"programs": ["lib/fake-dyn32/helper32"], "cut": false, "onlyIf": ["has-wayland"]}' ${rCond}/report.json
        grep -qF 'CHECK: lib/fake-dyn32/helper32 is a 32-bit program: multiarch is granted only if has-wayland, and where it is not, seccomp kills it' ${entries rCond}
        # the wrapper (wrap mode) records the same, and its profile gets no
        # multiarch from it
        m=${w fakeDyn32}/nix-support/flatnix-manifest.json
        jq -e '.groups[0].compatPrograms.programs == ["lib/fake-dyn32/helper32"]' $m
        jq -e '.permissions.context.features | index("multiarch") == null' ${w fakeDyn32}/share/flatnix/io.example.Dyn32.profile.json
        jq -e --arg id ${flathubMultiarch} '.[$id].context.features | index("multiarch") != null' ${database}/share/flatnix/flathub-permissions.json
        jq -e --arg id ${flathubMultiarch} '.packages[0].groups[0].appId == $id and .packages[0].groups[0].compatPrograms == null' ${rFlathub}/report.json
        # the multiarch CHECK of #1.3 still names the grant
        grep -qF "multiarch seccomp filter is on (granted by: flathub:${flathubMultiarch}" ${entries rFlathub}
        if grep -qiE "is a 32-bit program|no 32-bit program in the package|likely safe" ${entries rAllow} ${entries rFlathub}; then
          echo "32-bit CHECK or hint with multiarch granted" >&2; exit 1
        fi
        touch $out
      '';

    # F4: two launchers of one root, each with its own runScript: each
    # entry runs a script that sources the init and runs its own /init (its program).
    fhs-two-launchers = check "fhs-two-launchers" (w fakeFhsTwo) fakeFhsTwo {
      decision = "wrapped";
      groups."io.example.FakeFhsTwo" = {
        method = "own-id";
        bins = [
          "fake-fhs-two-a"
          "fake-fhs-two-b"
        ];
        defaultCommand = [ "${fakeFhsTwoSpec.launchers}/bin/fake-fhs-two-a" ];
        closureExcludes = [ "${pkgs.bubblewrap}" ];
      };
      fileContains."bin/fake-fhs-two-a" = "-- ${fakeFhsTwoSpec.launchers}/bin/fake-fhs-two-a \"$@\"";
      fileContains."bin/fake-fhs-two-b" = "-- ${fakeFhsTwoSpec.launchers}/bin/fake-fhs-two-b \"$@\"";
    };
    fhs-two-launchers-run =
      let
        wr = w fakeFhsTwo;
        l = fakeFhsTwoSpec.launchers;
      in
      pkgs.runCommand "flatnix-lib-fhs-two-launchers-run" { nativeBuildInputs = [ pkgs.jq ]; } ''
        prof=${wr}/share/flatnix/io.example.FakeFhsTwo.profile.json
        closure=${wr}/share/flatnix/io.example.FakeFhsTwo.closure
        for x in a b; do
          bin=$(jq -r --arg n fake-fhs-two-$x '.command.binaries[$n]' "$prof")
          [ "$bin" = "${l}/bin/fake-fhs-two-$x" ] || { echo "fake-fhs-two-$x runs $bin" >&2; exit 1; }
          # source <init>, then the launcher's /init; that /init is in the closure and
          # runs the launcher's own runScript
          pinit=$(sed -n 's|^# /init: \(/nix/store/[^ ]*\)$|\1|p' "$bin")
          [ -n "$pinit" ] || { cat "$bin" >&2; exit 1; }
          grep -qx "source ${fakeFhsTwoSpec.init}" "$bin"
          grep -qx 'PATH=''${PATH#/run/wrappers/bin:}' "$bin"
          grep -q "^exec .*fake-fhs-two-run-$x" "$bin"
          grep -qx "$pinit" "$closure"
          grep -q "fake-fhs-two-run-$x" "$pinit"
          # outside a sandbox: no /etc/ld.so.conf or root profile, the
          # runScript still prints its own name
          got=$("$bin" 2>/dev/null)
          [ "$got" = "two-$x" ] || { echo "fake-fhs-two-$x printed '$got'" >&2; exit 1; }
        done
        jq -e '.launchers | length == 2' ${l}/launchers.json
        jq -e '.errors == []' ${l}/launchers.json
        touch $out
      '';

    # A launcher named by its absolute path ($out/bin/<name>) in the
    # package's desktop entry, D-Bus service and user unit: the default
    # command and every rewritten Exec run the launcher's init script; the
    # package's own bubblewrap script is outside the sandbox.
    fhs-absolute-exec =
      let
        l = fakeFhsAbsSpec.launchers;
        own = "${fakeFhsAbs}/bin/fake-fhs-abs";
      in
      check "fhs-absolute-exec" (w fakeFhsAbs) fakeFhsAbs {
        decision = "wrapped";
        groups."io.example.FakeFhsAbs" = {
          method = "own-id";
          defaultCommand = [ "${l}/bin/fake-fhs-abs" ];
          closureExcludes = [ "${pkgs.bubblewrap}" ];
        };
        fileContains = {
          "share/applications/io.example.FakeFhsAbs.desktop" = [
            "-- ${l}/bin/fake-fhs-abs @@u %U @@"
            "-- env A=1 ${l}/bin/fake-fhs-abs --new"
          ];
          "share/dbus-1/services/io.example.FakeFhsAbs.service" =
            "-- ${l}/bin/fake-fhs-abs --gapplication-service";
          "share/systemd/user/io.example.FakeFhsAbs.service" = "-- ${l}/bin/fake-fhs-abs --daemon";
        };
        fileLacks = {
          "share/applications/io.example.FakeFhsAbs.desktop" = own;
          "share/dbus-1/services/io.example.FakeFhsAbs.service" = own;
          "share/systemd/user/io.example.FakeFhsAbs.service" = own;
        };
      };

    # A launcher wrapped again (wrapProgram, shell or binary wrapper): the
    # wrapper is the package's own program and runs as it is; the path of
    # the bubblewrap script it execs (through bin/.<name>-wrapped) maps to
    # the launcher's init in fhs.launcherInits, which the launcher links.
    # Without the map the wrapper execs a missing file (status 127).
    fhs-wrapped-launcher =
      let
        one = pkg: name: ''
          wr=${w pkg}
          prof=$wr/share/flatnix/io.example.FakeFhsWrapped.profile.json
          closure=$wr/share/flatnix/io.example.FakeFhsWrapped.closure
          l=${(w pkg).flatnixSpec.fhsEnv.launchers}
          script=$(readlink -f ${pkg}/bin/.${name}-wrapped)
          case "$script" in */nix/store/*-${name}-bwrap) ;; *) echo "${name}: $script" >&2; exit 1 ;; esac
          if grep -qx "$script" "$closure"; then echo "${name}: bubblewrap script in the closure" >&2; exit 1; fi
          jq -e --arg s "$script" --arg i "$l/bin/.${name}-wrapped" \
            '.fhs.launcherInits == {($s): $i}' "$prof"
          grep -qx "$l" "$closure"
          # the wrapper runs as it is (its variables), the hidden entry is the init
          jq -e --arg p ${pkg}/bin/${name} --arg i "$l/bin/.${name}-wrapped" \
            '.command.binaries["${name}"] == $p and .command.binaries[".${name}-wrapped"] == $i' "$prof"
          # the init runs the launcher's own runScript
          got=$("$l/bin/.${name}-wrapped" 2>/dev/null)
          [ "$got" = "${name} " ] || { echo "${name}: init printed '$got'" >&2; exit 1; }
        '';
      in
      pkgs.runCommand "flatnix-lib-fhs-wrapped-launcher" { nativeBuildInputs = [ pkgs.jq ]; } ''
        ${one fakeFhsWrapProg "fake-fhs-wrapprog"}
        ${one fakeFhsWrapBin "fake-fhs-wrapbin"}
        touch $out
      '';

    # the same through check_wrapper.py, whose invariant fails on a program
    # that names a store path missing from the sandbox
    fhs-wrapprog-contract = check "fhs-wrapprog-contract" (w fakeFhsWrapProg) fakeFhsWrapProg {
      decision = "wrapped";
      groups."io.example.FakeFhsWrapped" = {
        method = "own-id";
        closureExcludes = [ "${pkgs.bubblewrap}" ];
        needsLauncherInits = true;
      };
    };
    fhs-wrapbin-contract = check "fhs-wrapbin-contract" (w fakeFhsWrapBin) fakeFhsWrapBin {
      decision = "wrapped";
      groups."io.example.FakeFhsWrapped" = {
        method = "own-id";
        closureExcludes = [ "${pkgs.bubblewrap}" ];
        needsLauncherInits = true;
      };
    };

    # F4: a launcher whose program cannot be found fails the build, naming
    # the package, the launcher and what to do
    fhs-ambiguous =
      let
        f = expectBuildFailure (w fakeFhsAmbiguous);
      in
      pkgs.runCommand "flatnix-lib-fhs-ambiguous" { } ''
        log=${f}/testBuildFailure.log
        cat "$log"
        grep -qF "FHS mode: fake-fhs-ambiguous: cannot tell which program these launchers" "$log"
        grep -qF "bin/fake-fhs-ambiguous-other (/nix/store/" "$log"
        grep -qF "mounts no \`--symlink <store path> /init\`" "$log"
        grep -qF "apps.fake-fhs-ambiguous.enable = false" "$log"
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
      # shell completions are code the host's shells run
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

    # security-tradeoffs.md 5.6: an element that only claims to be a
    # wrapper is wrapped; the builder classifies it as the package it is.
    forged-wrapper = check "forged-wrapper" (wrapFn fakeForgedWrapper) fakeForgedWrapper {
      decision = "wrapped";
      groups."io.example.FakeForged" = {
        method = "own-id";
        source = "strict";
        context = strictCtx;
        layers = [ "strict" ];
      };
      fileContains."share/applications/io.example.FakeForged.desktop" = "@@ %f @@";
    };
    # A genuine wrapper made with other settings is wrapped again; the
    # builder verifies it and passes it through (already-wrapped).
    foreign-wrapper =
      let
        inner = w pkgs.gnome-text-editor;
      in
      check "foreign-wrapper" (wrapFn inner) inner { decision = "passthrough"; };

    # The Electron rule adds exactly ELECTRON_DISABLE_SANDBOX=1 as its own
    # layer; unmatched-own-id (no Electron) keeps an empty environment.
    # Detected from the engine signatures in its programs (docs/spawn.md
    # 6.5): here a host in the app's own output that its script starts by a
    # relative path.
    electron-own-output = check "electron-own-output" (w fakeElectronBundled) fakeElectronBundled {
      decision = "wrapped";
      groups."io.example.ElBundled" = {
        source = "strict";
        layers = [
          "strict"
          "nix-electron:program"
        ];
        context = strictCtx;
        permissions.environment = electronEnv;
        extraArgs = [ ];
        innerSandboxDisabled = [ "ELECTRON_DISABLE_SANDBOX=1" ];
      };
    };
    # ... also behind an FHS launcher whose runScript is that script's path
    # in the FHS root (spawn.md 6.5): the detection follows the runScript,
    # and the package it is in counts for the large-program fallback
    electron-fhs-runscript = check "electron-fhs-runscript" (w fakeFhsElectron) fakeFhsElectron {
      decision = "wrapped";
      groups."io.example.FakeFhsElectron" = {
        layers = [
          "strict"
          "nix-electron:program"
        ];
        permissions.environment = electronEnv;
        chromiumKind = "electron";
        innerSandboxDisabled = [ "ELECTRON_DISABLE_SANDBOX=1" ];
      };
    };
    # ... and a shared runtime reached through the wrapper chain
    electron-exec-chain = check "electron-exec-chain" (w fakeElectronApp) fakeElectronApp {
      decision = "wrapped";
      groups."io.example.ElApp" = {
        layers = [
          "strict"
          "nix-electron:program"
        ];
        permissions.environment = electronEnv;
        options.x11 = "wayland-preferred";
        options.landlock = "auto";
      };
    };
    # Chromium-family browsers (docs/spawn.md 6.4). Default for library
    # users: not wrapped (chromiumSandbox "unsandboxed-app", reason
    # chromium-own-sandbox), so Chromium keeps its own sandbox on the host.
    chromium-default-unsandboxed = check "chromium-default-unsandboxed" (w fakeChromium) fakeChromium {
      decision = "passthrough";
    };
    # "disabled": --no-sandbox as command.extraArgs (no environment switch
    # exists), detected from its programs or the Flathub base app.
    chromium-exec-chain =
      check "chromium-exec-chain"
        (fl.wrapPackage {
          package = fakeChromium;
          chromiumSandbox = "disabled";
        })
        fakeChromium
        {
          decision = "wrapped";
          groups."io.example.Browser" = {
            layers = [
              "strict"
              "nix-chromium:program"
            ];
            permissions.environment = { };
            extraArgs = [ "--no-sandbox" ];
            wrapper = [ ];
            innerSandbox = "disabled";
            innerSandboxDisabled = [ "--no-sandbox" ];
          };
        };
    chromium-base =
      check "chromium-base"
        (fl.wrapPackage {
          package = fakeOwnId;
          appId = "com.brave.Browser";
          chromiumSandbox = "disabled";
        })
        fakeOwnId
        {
          decision = "wrapped";
          groups."com.brave.Browser" = {
            method = "override";
            source = "flathub";
            # wayland + x11 on Flathub: x11 becomes fallback-x11 (the
            # fixture's program is a shell script: no X11-only evidence,
            # docs/wayland-only.md 2.6)
            layers = [
              "flathub:com.brave.Browser"
              "nix-chromium:base"
              "policy:x11=wayland-preferred"
            ];
            context.sockets = [
              "cups"
              "fallback-x11"
              "pcsc"
              "pulseaudio"
              "wayland"
            ];
            x11 = {
              mode = "wayland-preferred";
              action = "fallback";
              detection = {
                found = false;
                x11 = null;
              };
            };
            extraArgs = [ "--no-sandbox" ];
          };
        };
    # "zypak": wrapped with flatnix-zypak-launch in front of the group's
    # programs, no --no-sandbox, Spawn access "sandbox", zypak in the closure.
    chromium-zypak =
      check "chromium-zypak"
        (fl.wrapPackage {
          package = fakeChromium;
          chromiumSandbox = "zypak";
        })
        fakeChromium
        {
          decision = "wrapped";
          groups."io.example.Browser" = {
            layers = [
              "strict"
              "nix-zypak:program"
            ];
            # the helper's file name, found by its signature (engine.py)
            permissions.environment.ZYPAK_SANDBOX_FILENAME = "fake-suid-helper";
            extraArgs = [ ];
            wrapper = [ "${fl.zypak}/bin/flatnix-zypak-launch" ];
            options.spawn = "sandbox";
            innerSandbox = "zypak";
            innerSandboxDisabled = [ ];
            closureIncludes = [ "${fl.zypak}" ];
          };
        };
    # ... and in FHS mode, through the runScript (spawn.md 6.5): zypak in
    # front of the launcher's script, which execs the runScript
    chromium-zypak-fhs =
      check "chromium-zypak-fhs"
        (fl.wrapPackage {
          package = fakeFhsBrowser;
          chromiumSandbox = "zypak";
        })
        fakeFhsBrowser
        {
          decision = "wrapped";
          groups."io.example.FakeFhsBrowser" = {
            layers = [
              "strict"
              "nix-zypak:program"
            ];
            permissions.environment.ZYPAK_SANDBOX_FILENAME = "fake-suid-helper";
            extraArgs = [ ];
            wrapper = [ "${fl.zypak}/bin/flatnix-zypak-launch" ];
            options.spawn = "sandbox";
            chromiumKind = "chromium";
            innerSandbox = "zypak";
            closureIncludes = [ "${fl.zypak}" ];
          };
        };
    # the library default for browsers (unsandboxed-app) passes an FHS
    # browser through as any other: its own bubblewrap script runs
    chromium-fhs-default-unsandboxed =
      check "chromium-fhs-default-unsandboxed" (w fakeFhsBrowser) fakeFhsBrowser
        {
          decision = "passthrough";
        };
    # the global default for browsers, as the module passes it
    chromium-zypak-global =
      check "chromium-zypak-global"
        (fl.wrapPackage {
          package = fakeChromium;
          chromiumSandboxDefaults.browsers = "zypak";
        })
        fakeChromium
        {
          decision = "wrapped";
          groups."io.example.Browser" = {
            wrapper = [ "${fl.zypak}/bin/flatnix-zypak-launch" ];
            innerSandbox = "zypak";
          };
        };
    electron-zypak =
      check "electron-zypak"
        (fl.wrapPackage {
          package = fakeElectronApp;
          chromiumSandbox = "zypak";
          spawn = "all";
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            layers = [
              "strict"
              "nix-zypak:program"
            ];
            # zypak's default helper name (chrome-sandbox): nothing to set
            permissions.environment = { };
            wrapper = [ "${fl.zypak}/bin/flatnix-zypak-launch" ];
            # an explicit "all" is kept
            options.spawn = "all";
            innerSandbox = "zypak";
            innerSandboxDisabled = [ ];
          };
        };
    electron-unsandboxed-app = check "electron-unsandboxed-app" (fl.wrapPackage {
      package = fakeElectronApp;
      chromiumSandbox = "unsandboxed-app";
    }) fakeElectronApp { decision = "passthrough"; };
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
            permissions.environment = electronEnv // {
              ELECTRON_DISABLE_SANDBOX = null;
            };
            innerSandboxDisabled = [ ];
          };
        };
    # X11 policy (docs/wayland-only.md 2): an x11-only app keeps X11 under
    # wayland-preferred, also when it is detected as Electron (nothing adds
    # wayland the app did not ask for, and no Ozone variables are set)
    electron-x11-only =
      check "electron-x11-only"
        (fl.wrapPackage {
          package = fakeElectronApp;
          replacePermissions = true;
          permissions = [ "--socket=x11" ];
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            source = "empty";
            layers = [
              "empty"
              "nix-electron:program"
              "module:apps.fake-electron-app"
            ];
            context.sockets = [ "x11" ];
            permissions.environment = electronEnv;
          };
        };
    # ... and has no display under deny
    electron-x11-only-deny =
      check "electron-x11-only-deny"
        (fl.wrapPackage {
          package = fakeElectronApp;
          replacePermissions = true;
          permissions = [ "--socket=x11" ];
          x11 = "deny";
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            layers = [
              "empty"
              "nix-electron:program"
              "module:apps.fake-electron-app"
              "policy:x11=deny"
            ];
            context.sockets = [ ];
            permissions.environment = electronEnv;
          };
        };
    # apps.<name>.x11 = "flatpak" keeps raw X11 next to Wayland
    x11-flatpak-per-app =
      check "x11-flatpak-per-app"
        (fl.wrapPackage {
          package = fakeElectronApp;
          permissions = [ "--socket=x11" ];
          x11 = "flatpak";
          landlock = "off";
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            layers = [
              "strict"
              "nix-electron:program"
              "module:apps.fake-electron-app"
            ];
            context.sockets = [
              "wayland"
              "x11"
            ];
            permissions.environment.ELECTRON_DISABLE_SANDBOX = "1";
            options.x11 = "flatpak";
            options.landlock = "off";
          };
        };
    # architecture.md 6.7: the DynamicLauncher portal is opt-in per app
    # (absent from the profile when off)
    dynamic-launcher-opt-in =
      check "dynamic-launcher-opt-in"
        (fl.wrapPackage {
          package = fakeElectronApp;
          dynamicLauncher = true;
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp".options.dynamicLauncher = true;
        };
    dynamic-launcher-default-off =
      check "dynamic-launcher-default-off" (w fakeElectronApp) fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp".options.dynamicLauncher = null;
        };
    # hardening.ioUring (docs/security-tradeoffs.md 1.5): absent from the
    # profile with the default "allow"; "deny" per app, globally, and an
    # app's "allow" over a global "deny" (app ID key over the global value)
    io-uring-default-allow = check "io-uring-default-allow" (w fakeElectronApp) fakeElectronApp {
      decision = "wrapped";
      groups."io.example.ElApp" = {
        options.ioUring = null;
        ioUring = "allow";
      };
    };
    io-uring-deny-per-app =
      check "io-uring-deny-per-app"
        (fl.wrapPackage {
          package = fakeElectronApp;
          ioUring = "deny";
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            options.ioUring = "deny";
            ioUring = "deny";
          };
        };
    io-uring-deny-global =
      check "io-uring-deny-global"
        (fl.wrapPackage {
          package = fakeElectronApp;
          options.ioUring = "deny";
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            options.ioUring = "deny";
            ioUring = "deny";
          };
        };
    io-uring-allow-over-global =
      check "io-uring-allow-over-global"
        (fl.wrapPackage {
          package = fakeElectronApp;
          options.ioUring = "deny";
          overrides."io.example.ElApp".ioUring = "allow";
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            options.ioUring = null;
            ioUring = "allow";
          };
        };
    # Wayland/X11 client detection (docs/wayland-only.md 2.6): wayland + x11
    # keeps X11 (profile x11 = "flatpak") only when no program the app runs
    # can open a Wayland window (a complete search through its wrapper
    # chain, DT_NEEDED, dlopen() names and the plugins of the packages
    # reached) and one of them imports an X11 connection call; every other
    # case is rewritten to fallback-x11.
    x11-detect-window = check "x11-detect-window" (wxWrap fakeXdgWin { }) fakeXdgWin {
      decision = "wrapped";
      groups."org.flatnix.fake-xdgwin" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        options.x11 = "wayland-preferred";
        x11 = {
          action = "fallback";
          detection = {
            found = true;
            evidence = "fake-xdgwin-1.0/bin/fake-xdgwin -> fake-xdgwin-1.0/libexec/fake-xdgwin -> fake-xdgwin-1.0/lib/libfake-xdgwin.so";
          };
        };
      };
    };
    x11-detect-dlopen = check "x11-detect-dlopen" (wxWrap fakeDlopenWin { }) fakeDlopenWin {
      decision = "wrapped";
      groups."io.example.DlopenWin" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        x11 = {
          action = "fallback";
          detection = {
            found = true;
            evidence = "fake-dlopenwin-1.0/bin/fake-dlopenwin -> fake-xdgwin-1.0/lib/libfake-xdgwin.so";
          };
        };
      };
    };
    x11-detect-plugin = check "x11-detect-plugin" (wxWrap fakePluginWin { }) fakePluginWin {
      decision = "wrapped";
      groups."io.example.PluginWin" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        x11 = {
          action = "fallback";
          detection = {
            found = true;
            evidence = "fake-pluginwin-1.0/bin/fake-pluginwin -> fake-pluginwin-1.0/lib/fake-pluginwin/backends/libwl.so";
          };
        };
      };
    };
    x11-detect-own-package = check "x11-detect-own-package" (wxWrap fakeOptWin { }) fakeOptWin {
      decision = "wrapped";
      groups."io.example.OptWin" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        x11 = {
          action = "fallback";
          detection = {
            found = true;
            evidence = "fake-optwin-1.0/bin/fake-optwin -> fake-optwin-1.0/opt/vendor/app/fake-optwin";
          };
        };
      };
    };
    # X11-only evidence: the program imports XOpenDisplay and nothing it
    # runs carries Wayland window code: X11 kept as declared
    x11-detect-x11-client = check "x11-detect-x11-client" (wxWrap fakeX11Client { }) fakeX11Client {
      decision = "wrapped";
      groups."io.example.X11Client" = {
        context.sockets = [
          "wayland"
          "x11"
        ];
        options.x11 = "flatpak";
        x11 = {
          mode = "wayland-preferred";
          effective = "flatpak";
          action = "kept-x11-client";
          detection = {
            found = false;
            complete = true;
            programs = [ "bin/fake-x11client" ];
            x11 = {
              evidence = "bin/fake-x11client";
              program = "bin/fake-x11client";
              symbol = "XOpenDisplay";
            };
          };
        };
      };
    };
    # ... also behind a wrapper script that execs it (an exec target)
    x11-detect-x11-exec = check "x11-detect-x11-exec" (wxWrap fakeX11Exec { }) fakeX11Exec {
      decision = "wrapped";
      groups."io.example.X11Exec" = {
        context.sockets = [
          "wayland"
          "x11"
        ];
        options.x11 = "flatpak";
        x11 = {
          action = "kept-x11-client";
          detection.x11 = {
            evidence = "bin/fake-x11exec -> fake-x11client-1.0/bin/fake-x11client";
            program = "fake-x11client-1.0/bin/fake-x11client";
            symbol = "XOpenDisplay";
          };
        };
      };
    };
    # Fail-closed: every case without that evidence loses X11. A program
    # that links libX11 without opening a display (DT_NEEDED alone is no
    # evidence) ...
    x11-detect-x11-linked = check "x11-detect-x11-linked" (wxWrap fakeX11Linked { }) fakeX11Linked {
      decision = "wrapped";
      groups."io.example.X11Linked" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        options.x11 = "wayland-preferred";
        x11 = {
          effective = "wayland-preferred";
          action = "fallback";
          detection = {
            found = false;
            complete = true;
            x11 = null;
          };
        };
      };
    };
    # ... an X11 client that also carries Wayland window code ...
    x11-detect-x11-wayland = check "x11-detect-x11-wayland" (wxWrap fakeX11Wayland { }) fakeX11Wayland {
      decision = "wrapped";
      groups."io.example.X11Wayland" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        x11 = {
          action = "fallback";
          detection = {
            found = true;
            evidence = "fake-x11wayland-1.0/bin/fake-x11wayland";
            x11 = null;
          };
        };
      };
    };
    # ... a script that only names an X11 client (not code it runs) ...
    x11-detect-named-only = check "x11-detect-named-only" (wxWrap fakeX11Named { }) fakeX11Named {
      decision = "wrapped";
      groups."io.example.X11Named" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        x11 = {
          action = "fallback";
          detection = {
            found = false;
            complete = true;
            x11 = null;
          };
        };
      };
    };
    # ... an X11 client whose search a bound cut short (incomplete) ...
    # ... a deep tree of data files is no cut: complete, X11 kept ...
    x11-detect-deep-data = check "x11-detect-deep-data" (wxWrap fakeX11DeepData { }) fakeX11DeepData {
      decision = "wrapped";
      groups."io.example.X11DeepData" = {
        context.sockets = [
          "wayland"
          "x11"
        ];
        options.x11 = "flatpak";
        x11 = {
          action = "kept-x11-client";
          detection = {
            found = false;
            complete = true;
            x11 = {
              evidence = "bin/fake-x11deepdata";
              program = "bin/fake-x11deepdata";
              symbol = "XOpenDisplay";
            };
          };
        };
      };
    };
    # ... a wrapper that names a directory with Wayland window code on a
    # search path ...
    x11-detect-plugin-path =
      check "x11-detect-plugin-path" (wxWrap fakeX11PluginPath { }) fakeX11PluginPath
        {
          decision = "wrapped";
          groups."io.example.X11PluginPath" = {
            context.sockets = [
              "fallback-x11"
              "wayland"
            ];
            x11 = {
              action = "fallback";
              detection = {
                found = true;
                evidence = "fake-x11pluginpath-1.0/bin/fake-x11pluginpath -> fake-pluginwin-1.0/lib/fake-pluginwin/backends/libwl.so";
                x11 = null;
              };
            };
          };
        };
    # ... a binary wrapper that only names the X11 client in --set-default ...
    x11-detect-binwrapper-named =
      check "x11-detect-binwrapper-named" (wxWrap fakeX11BinNamed { }) fakeX11BinNamed
        {
          decision = "wrapped";
          groups."io.example.X11BinNamed" = {
            context.sockets = [
              "fallback-x11"
              "wayland"
            ];
            x11 = {
              action = "fallback";
              detection = {
                found = false;
                complete = true;
                x11 = null;
              };
            };
          };
        };
    # A wrapper that forces an X11 backend (SDL_VIDEODRIVER=x11): X11 kept
    # although the program it runs has Wayland window code
    x11-detect-forced = check "x11-detect-forced" (wxWrap fakeX11Forced { }) fakeX11Forced {
      decision = "wrapped";
      groups."io.example.X11Forced" = {
        context.sockets = [
          "wayland"
          "x11"
        ];
        options.x11 = "flatpak";
        x11 = {
          mode = "wayland-preferred";
          effective = "flatpak";
          action = "kept-x11-client";
          detection = {
            found = true;
            x11 = {
              evidence = "bin/fake-x11forced -> fake-xdgwin-1.0/libexec/fake-xdgwin";
              program = "bin/fake-x11forced";
              setting = "SDL_VIDEODRIVER=x11";
            };
          };
        };
      };
    };
    # ... also set by a binary wrapper (QT_QPA_PLATFORM=xcb)
    x11-detect-forced-binwrapper =
      check "x11-detect-forced-binwrapper" (wxWrap fakeX11ForcedBin { }) fakeX11ForcedBin
        {
          decision = "wrapped";
          groups."io.example.X11ForcedBin" = {
            context.sockets = [
              "wayland"
              "x11"
            ];
            x11 = {
              action = "kept-x11-client";
              detection.x11 = {
                evidence = "bin/fake-x11forcedbin -> fake-xdgwin-1.0/libexec/fake-xdgwin";
                program = "bin/fake-x11forcedbin";
                setting = "QT_QPA_PLATFORM=xcb";
              };
            };
          };
        };
    # ... also by a program that sets it in its own code, when its package
    # ships Qt's xcb platform plugin
    x11-detect-forced-in-code =
      check "x11-detect-forced-in-code" (wxWrap fakeQtXcbInCode { }) fakeQtXcbInCode
        {
          decision = "wrapped";
          groups."io.example.QtXcbInCode" = {
            context.sockets = [
              "wayland"
              "x11"
            ];
            options.x11 = "flatpak";
            x11 = {
              action = "kept-x11-client";
              detection = {
                found = true;
                x11 = {
                  evidence = "bin/fake-qtxcbcode";
                  program = "bin/fake-qtxcbcode";
                  setting = "QT_QPA_PLATFORM=xcb";
                  inCode = true;
                };
              };
            };
          };
        };
    # ... but not without that plugin
    x11-detect-forced-in-code-no-plugin =
      check "x11-detect-forced-in-code-no-plugin" (wxWrap fakeQtXcbNoPlugin { }) fakeQtXcbNoPlugin
        {
          decision = "wrapped";
          groups."io.example.QtXcbNoPlugin" = {
            context.sockets = [
              "fallback-x11"
              "wayland"
            ];
            x11 = {
              action = "fallback";
              detection = {
                found = true;
                x11 = null;
              };
            };
          };
        };
    # ... also behind an FHS launcher whose runScript names the wrapper by
    # its path inside the FHS root
    x11-detect-forced-fhs = check "x11-detect-forced-fhs" (wxWrap fakeFhsX11 { }) fakeFhsX11 {
      decision = "wrapped";
      groups."io.example.FakeFhsX11" = {
        context.sockets = [
          "wayland"
          "x11"
        ];
        options.x11 = "flatpak";
        x11 = {
          action = "kept-x11-client";
          detection.x11 = {
            evidence = "fake-x11forcedbin-1.0/bin/fake-x11forcedbin -> fake-xdgwin-1.0/libexec/fake-xdgwin";
            program = "fake-x11forcedbin-1.0/bin/fake-x11forcedbin";
            setting = "QT_QPA_PLATFORM=xcb";
          };
        };
      };
    };
    # ... and a vendor program in an FHS root that imports XOpenDisplay
    # but finds Wayland window code in a library of the root (its
    # ld.so.cache, not a RUNPATH) does not keep X11
    x11-detect-fhs-root-lib = check "x11-detect-fhs-root-lib" (wxWrap fakeFhsVendor { }) fakeFhsVendor {
      decision = "wrapped";
      groups."io.example.FakeFhsVendor" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        options.x11 = "wayland-preferred";
        x11 = {
          action = "fallback";
          detection = {
            found = true;
            evidence = "fake-fhsvendor-1.0/bin/fake-fhsvendor -> fake-xdgwin-1.0/lib/libfake-xdgwin.so";
          };
        };
      };
    };
    # ... but not an X11 default (--set-default: the session's environment
    # decides) or a list that names Wayland as well
    x11-detect-forced-default =
      check "x11-detect-forced-default" (wxWrap fakeX11DefaultOnly { }) fakeX11DefaultOnly
        {
          decision = "wrapped";
          groups."io.example.X11Default" = {
            context.sockets = [
              "fallback-x11"
              "wayland"
            ];
            x11 = {
              action = "fallback";
              detection = {
                found = true;
                x11 = null;
              };
            };
          };
        };
    x11-detect-forced-list =
      check "x11-detect-forced-list" (wxWrap fakeX11OrWayland { }) fakeX11OrWayland
        {
          decision = "wrapped";
          groups."io.example.X11OrWayland" = {
            context.sockets = [
              "fallback-x11"
              "wayland"
            ];
            x11 = {
              action = "fallback";
              detection = {
                found = true;
                x11 = null;
              };
            };
          };
        };
    # The app's own environment (Flathub's `--env`, apps.<name>.permissions)
    # forces it as well; a wrapper's default leaves that value in place
    x11-detect-forced-env =
      check "x11-detect-forced-env"
        (wxWrap fakeXdgWin {
          permissions = [
            "--socket=wayland"
            "--socket=x11"
            "--env=GDK_BACKEND=x11"
          ];
        })
        fakeXdgWin
        {
          decision = "wrapped";
          groups."org.flatnix.fake-xdgwin" = {
            context.sockets = [
              "wayland"
              "x11"
            ];
            x11 = {
              action = "kept-x11-client";
              detection = {
                found = true;
                x11 = {
                  evidence = "bin/fake-xdgwin -> libexec/fake-xdgwin";
                  program = null;
                  setting = "GDK_BACKEND=x11";
                };
              };
            };
          };
        };
    x11-detect-forced-env-default =
      check "x11-detect-forced-env-default"
        (wxWrap fakeX11DefaultOnly {
          permissions = [
            "--socket=wayland"
            "--socket=x11"
            "--env=GDK_BACKEND=x11"
          ];
        })
        fakeX11DefaultOnly
        {
          decision = "wrapped";
          groups."io.example.X11Default" = {
            context.sockets = [
              "wayland"
              "x11"
            ];
            x11 = {
              action = "kept-x11-client";
              detection.x11 = {
                evidence = "bin/fake-x11default -> fake-xdgwin-1.0/libexec/fake-xdgwin";
                program = null;
                setting = "GDK_BACKEND=x11";
              };
            };
          };
        };
    x11-detect-forced-exec-env =
      check "x11-detect-forced-exec-env" (wxWrap fakeX11ExecEnv { }) fakeX11ExecEnv
        {
          decision = "wrapped";
          groups."io.example.X11ExecEnv" = {
            context.sockets = [
              "wayland"
              "x11"
            ];
            x11 = {
              action = "kept-x11-client";
              detection.x11 = {
                evidence = "bin/fake-x11execenv -> fake-xdgwin-1.0/libexec/fake-xdgwin";
                program = "share/applications/io.example.X11ExecEnv.desktop";
                setting = "SDL_VIDEODRIVER=x11";
              };
            };
          };
        };
    x11-detect-incomplete = check "x11-detect-incomplete" (wxWrap fakeX11Deep { }) fakeX11Deep {
      decision = "wrapped";
      groups."io.example.X11Deep" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        x11 = {
          action = "fallback";
          detection = {
            found = false;
            complete = false;
            x11 = null;
          };
        };
      };
    };
    # ... libwayland-client without xdg-shell, and a plain program
    x11-detect-no-shell = check "x11-detect-no-shell" (wxWrap fakeWlNoShell { }) fakeWlNoShell {
      decision = "wrapped";
      groups."io.example.WlNoShell" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        x11 = {
          action = "fallback";
          detection = {
            found = false;
            programs = [ "bin/fake-wlnoshell" ];
            complete = true;
            x11 = null;
          };
        };
      };
    };
    x11-detect-plain = check "x11-detect-plain" (wxWrap fakePlain { }) fakePlain {
      decision = "wrapped";
      groups."io.example.Plain" = {
        context.sockets = [
          "fallback-x11"
          "wayland"
        ];
        x11.action = "fallback";
      };
    };
    # apps.<name>.x11 wins over the detection, also "wayland-preferred"
    x11-detect-per-app =
      check "x11-detect-per-app" (wxWrap fakeX11Client { x11 = "wayland-preferred"; }) fakeX11Client
        {
          decision = "wrapped";
          groups."io.example.X11Client" = {
            context.sockets = [
              "fallback-x11"
              "wayland"
            ];
            options.x11 = "wayland-preferred";
            x11 = {
              action = "fallback";
              detection = null;
            };
          };
        };
    # the report's CHECK lines for the three outcomes
    x11-detect-report =
      let
        wx = {
          replacePermissions = true;
          permissions = [
            "--socket=wayland"
            "--socket=x11"
          ];
        };
        r =
          fl.report
            {
              overrides = {
                fake-x11client = wx;
                fake-x11forced = wx;
                fake-x11linked = wx;
                fake-xdgwin = wx;
              };
            }
            [
              fakeX11Client
              fakeX11Forced
              fakeX11Linked
              fakeXdgWin
            ];
      in
      pkgs.runCommand "flatnix-lib-x11-detect-report" { } ''
        cat ${r}/report.txt
        grep "io.example.X11Client" ${entries r} | grep -qF 'NOTE: X11 kept: bin/fake-x11client uses X11 (imports XOpenDisplay) and has no Wayland client code'
        grep "io.example.X11Forced" ${entries r} | grep -qF 'NOTE: X11 kept: bin/fake-x11forced sets SDL_VIDEODRIVER=x11, which selects X11 whatever Wayland code the app has'
        grep "io.example.X11Linked" ${entries r} | grep -qF 'CHECK: X11 removed (wayland-preferred): no Wayland window code found, but no X11-only evidence either. If the app shows no window, set apps.fake-x11linked.x11 = "flatpak"'
        grep "org.flatnix.fake-xdgwin" ${entries r} | grep -qF 'CHECK: x11 -> fallback-x11 (wayland-preferred): the app declared X11 next to Wayland and gets no X11 while Wayland is available (Wayland client support: fake-xdgwin-1.0/lib/libfake-xdgwin.so)'
        if grep "org.flatnix.fake-xdgwin" ${entries r} | grep -qF "X11 kept"; then exit 1; fi
        if grep "io.example.X11Linked" ${entries r} | grep -qF "X11 kept"; then exit 1; fi
        touch $out
      '';
    # the global option (library `options`): deny
    x11-deny =
      check "x11-deny"
        (fl.wrapPackage {
          package = fakeOwnId;
          options.x11 = "deny";
        })
        fakeOwnId
        {
          decision = "wrapped";
          groups."io.example.FakeApp" = {
            layers = [
              "strict"
              "policy:x11=deny"
            ];
            context.sockets = [ "wayland" ];
            options.x11 = "deny";
          };
        };

    # Gecko: wrapped like any app; the manifest marks it for the report's
    # NOTE (docs/spawn.md 6.4).
    gecko = check "gecko" (w fakeGecko) fakeGecko {
      decision = "wrapped";
      groups."io.example.Gecko" = {
        layers = [ "strict" ];
        innerSandbox = null;
        chromiumKind = null;
        gecko = true;
        # opt-in only: a Gecko engine alone allows no user namespaces
        options.userNamespaces = null;
        userNamespaces = null;
      };
    };
    # apps.<name>.allowUserNamespaces (docs/apps.md, "Firefox-based browsers"):
    # profile options.userNamespaces and the manifest mark, nothing else
    # of the profile changes (same layers and context as `gecko`)
    userns-opt-in =
      check "userns-opt-in"
        (fl.wrapPackage {
          package = fakeGecko;
          allowUserNamespaces = true;
        })
        fakeGecko
        {
          decision = "wrapped";
          groups."io.example.Gecko" = {
            layers = [ "strict" ];
            context = strictCtx;
            gecko = true;
            options = {
              userNamespaces = true;
              x11 = "wayland-preferred";
              landlock = "auto";
            };
            userNamespaces = true;
          };
        };
    # ... by app ID key, through the module-style overrides
    userns-opt-in-app-id =
      check "userns-opt-in-app-id"
        (fl.wrapPackage {
          package = fakeGecko;
          overrides."io.example.Gecko".allowUserNamespaces = true;
        })
        fakeGecko
        {
          decision = "wrapped";
          groups."io.example.Gecko" = {
            options.userNamespaces = true;
            userNamespaces = true;
          };
        };
    # ... and any other app (no per-app knowledge either way)
    userns-opt-in-any-app =
      check "userns-opt-in-any-app"
        (fl.wrapPackage {
          package = fakeElectronApp;
          chromiumSandbox = "disabled";
          allowUserNamespaces = true;
        })
        fakeElectronApp
        {
          decision = "wrapped";
          groups."io.example.ElApp" = {
            options.userNamespaces = true;
            userNamespaces = true;
            permissions.environment.ELECTRON_DISABLE_SANDBOX = "1";
          };
        };
    # docs/apps.md, "Firefox-based browsers": with user namespaces, the PipeWire
    # socket that a lower layer grants is withheld (nix-userns:pipewire,
    # after flathub and nix-overrides, before apps.<name>)
    userns-pipewire-withheld =
      check "userns-pipewire-withheld"
        (flPw.wrapPackage {
          package = fakeGecko;
          appId = "io.example.PwGecko";
          allowUserNamespaces = true;
        })
        fakeGecko
        {
          decision = "wrapped";
          groups."io.example.PwGecko" = {
            layers = [
              "flathub:io.example.PwGecko"
              "nix-userns:pipewire"
            ];
            context.filesystems = [
              "xdg-download"
              "!xdg-run/pipewire-0"
            ];
            context.sockets = [
              "pulseaudio"
              "wayland"
            ];
            options.userNamespaces = true;
            userNamespaces = true;
            userNamespacesWithheld = [ "xdg-run/pipewire-0" ];
          };
        };
    # ... the same app without the option keeps its grant
    userns-pipewire-control =
      check "userns-pipewire-control"
        (flPw.wrapPackage {
          package = fakeGecko;
          appId = "io.example.PwGecko";
        })
        fakeGecko
        {
          decision = "wrapped";
          groups."io.example.PwGecko" = {
            layers = [ "flathub:io.example.PwGecko" ];
            context.filesystems = [
              "xdg-download"
              "xdg-run/pipewire-0:ro"
            ];
            options.userNamespaces = null;
            userNamespaces = null;
            userNamespacesWithheld = null;
          };
        };
    # ... and an explicit apps.<name>.permissions grant wins
    userns-pipewire-regrant =
      check "userns-pipewire-regrant"
        (flPw.wrapPackage {
          package = fakeGecko;
          appId = "io.example.PwGecko";
          allowUserNamespaces = true;
          permissions = [ "--filesystem=xdg-run/pipewire-0" ];
        })
        fakeGecko
        {
          decision = "wrapped";
          groups."io.example.PwGecko" = {
            layers = [
              "flathub:io.example.PwGecko"
              "nix-userns:pipewire"
              "module:apps.fake-gecko"
            ];
            context.filesystems = [
              "xdg-download"
              "xdg-run/pipewire-0"
            ];
            options.userNamespaces = true;
            userNamespaces = true;
            userNamespacesWithheld = null;
          };
        };
    # the report: a NOTE while the layer withholds the socket; the
    # identity CHECK names it again once the user grants it back
    userns-pipewire-report =
      let
        rWithheld = flPw.report {
          overrides.fake-gecko = {
            appId = "io.example.PwGecko";
            allowUserNamespaces = true;
          };
        } [ fakeGecko ];
        rRegrant = flPw.report {
          overrides.fake-gecko = {
            appId = "io.example.PwGecko";
            allowUserNamespaces = true;
            permissions = [ "--filesystem=xdg-run/pipewire-0" ];
          };
        } [ fakeGecko ];
      in
      pkgs.runCommand "flatnix-lib-userns-pipewire-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        set -x
        cat ${rWithheld}/report.txt
        jq -e '.packages[0].groups[0].userNamespacesWithheld == ["xdg-run/pipewire-0"]' ${rWithheld}/report.json
        jq -e '.packages[0].groups[0].userNamespacesIdentity == ["pulseaudio", "wayland"]' ${rWithheld}/report.json
        grep -qF "NOTE: direct PipeWire socket withheld because of allowUserNamespaces (xdg-run/pipewire-0). Grant it again in apps.fake-gecko.permissions" ${entries rWithheld}
        grep -qF "reached through: pulseaudio wayland (only without the security context) (docs/apps.md" ${entries rWithheld}
        cat ${rRegrant}/report.txt
        jq -e '.packages[0].groups[0].userNamespacesWithheld == null' ${rRegrant}/report.json
        jq -e '.packages[0].groups[0].userNamespacesIdentity == ["pulseaudio", "wayland", "xdg-run/pipewire-0"]' ${rRegrant}/report.json
        grep -qF "reached through: pulseaudio wayland (only without the security context) xdg-run/pipewire-0 (docs/apps.md" ${entries rRegrant}
        if grep -qF "withheld because of allowUserNamespaces" ${entries rRegrant}; then exit 1; fi
        set +x
        touch $out
      '';
    # zypak's sub-sandboxes join the app's namespaces: with user namespaces
    # allowed there, a build error that names both settings
    userns-zypak-conflict =
      let
        f = expectBuildFailure (
          fl.wrapPackage {
            package = fakeChromium;
            chromiumSandbox = "zypak";
            allowUserNamespaces = true;
          }
        );
      in
      pkgs.runCommand "flatnix-lib-userns-zypak-conflict" { } ''
        log=${f}/testBuildFailure.log
        cat "$log"
        grep -qF 'io.example.Browser: allowUserNamespaces and chromiumSandbox = "zypak" exclude each other' "$log"
        grep -qF 'apps.<name>.chromiumSandbox = "disabled"' "$log"
        touch $out
      '';
    # Chromium's host code in a library (Qt WebEngine, CEF) and a setuid
    # helper nothing starts: not a Chromium app, nothing changes.
    webengine-not-chromium =
      check "webengine-not-chromium"
        (fl.wrapPackage {
          package = fakeWebEngine;
          chromiumSandbox = "zypak";
        })
        fakeWebEngine
        {
          decision = "wrapped";
          groups."io.example.WebEngine" = {
            layers = [ "strict" ];
            permissions.environment = { };
            extraArgs = [ ];
            wrapper = [ ];
            innerSandbox = null;
            chromiumKind = null;
            gecko = null;
          };
        };

    # A host the wrapper only names, and a large host nothing it runs
    # names: not a Chromium app, so no chromium-own-sandbox passthrough.
    names-browser-not-chromium =
      check "names-browser-not-chromium" (w fakeNamesBrowser) fakeNamesBrowser
        {
          decision = "wrapped";
          groups."io.example.NamesBrowser" = {
            layers = [ "strict" ];
            extraArgs = [ ];
            wrapper = [ ];
            innerSandbox = null;
            chromiumKind = null;
            gecko = null;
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
      inertOutputs = [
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
          "e.socket"
        ];
      };
      mustNotExist = [
        "lib/systemd/user/app-.service.d"
        "lib/systemd/user/service.d"
      ];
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
        "lib/systemd/user/e.socket" = "ListenStream=@io.example.Units";
      };
      fileLacks."lib/systemd/user/d.service" = "ExecSearchPath";
      fileLacks."lib/systemd/user/e.socket" = "ssh-agent";
    };

    units-linked = check "units-linked" (w fakeUnitLinks) fakeUnitLinks {
      decision = "wrapped";
      groups."io.example.UnitLinks".method = "own-id";
      fileContains = lib.genAttrs [
        "lib/systemd/user/raw.service"
        "lib/systemd/user/abs.service"
        "lib/systemd/user/abs.service.d/x.conf"
        "share/systemd/user/abs.service"
      ] (_: "=${launcherPath} --profile ");
      inertFiles = [
        "lib/edge/units/raw.service"
        "lib/edge/units/d/x.conf"
      ];
    };

    linked-output = check "linked-output" (w fakeLink) fakeLink {
      decision = "wrapped";
      groups."io.example.Units" = {
        method = "own-id";
        closureIncludes = [ "${fakeUnits}" ];
      };
      fileContains = {
        "bin/unitapp" = "exec ${launcherPath} --profile ";
        "share/applications/io.example.Units.desktop" = "Exec=${launcherPath} --profile ";
        "lib/systemd/user/c.service" = "ExecStart=${launcherPath} --profile ";
      };
    };
    linked-output-nowhere =
      let
        f = expectBuildFailure (w fakeLinkNowhere);
      in
      pkgs.runCommand "flatnix-lib-linked-output-nowhere" { } ''
        grep -F 'output out is a link to /home/me/result, which leads to nothing in the store' ${f}/testBuildFailure.log
        grep -F 'exclude = [ "fake-link-nowhere" ]' ${f}/testBuildFailure.log
        touch $out
      '';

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

    # Outputs the wrapper does not build are linked into profiles by
    # extraOutputsToInstall ("doc", "info" by default on NixOS): only their
    # documentation, headers and debug symbols, never programs, autostart
    # entries or D-Bus services.
    inert-other-outputs =
      let
        d = (fl.wrapPackage { package = fakeDocOut; }).doc;
      in
      pkgs.runCommand "flatnix-lib-check-inert-other-outputs" { } ''
        test -e ${d}/share/doc/docapp/README
        for p in bin etc share/dbus-1 share/applications; do
          if [ -e "${d}/$p" ]; then echo "$p of the doc output is linked unwrapped" >&2; exit 1; fi
        done
        touch $out
      '';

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
        "share/thumbnailers/bare.thumbnailer"
        "share/foo/plugin.conf"
        "lib/mozilla/native-messaging-hosts/y.json"
        "lib/mozilla/native-messaging-hosts/z.json"
        "lib/systemd/system-generators"
        "lib/systemd/system-shutdown"
        "lib/systemd/system-sleep"
      ];
      manifest.leftOut =
        map
          (d: {
            file = "lib/${d}";
            reason = "a browser would start its program outside the sandbox";
          })
          [
            "mozilla/native-messaging-hosts/y.json"
            "mozilla/native-messaging-hosts/z.json"
          ]
        ++
          map
            (d: {
              file = "lib/systemd/system-${d}/hook";
              reason = "systemd would run it as root on its own";
            })
            [
              "generators"
              "shutdown"
              "sleep"
            ];
      fileContains = {
        "share/kio/servicemenus/extra.desktop" = "--file-forwarding -- ${fakeExtra}/bin/extra @@ %F @@";
        "lib/mozilla/native-messaging-hosts/x.json" = "/bin/extra\"";
      };
      fileLacks."lib/mozilla/native-messaging-hosts/x.json" = "${fakeExtra}";
    };

    export-allowlist = check "export-allowlist" (w fakeHostConfig) fakeHostConfig {
      decision = "wrapped";
      groups."io.example.HostConfig" = { };
      mustNotExist = [
        "etc/xdg/gtk-3.0"
        "share/gtk-3.0"
        "share/themes"
        "etc/xdg/mimeapps.list"
        "etc/xdg/gnome-mimeapps.list"
        "etc/xdg/kdeglobals"
        "etc/xdg/kioslaverc"
        "etc/xdg/xdg-desktop-portal"
        "share/xdg-desktop-portal"
        "share/glib-2.0"
        "share/nvim"
        "share/thumbnailers"
        "share/locale"
        "share/icons/default/index.theme"
        "share/icons/Evil/index.theme"
        "share/icons/Evil/cursors/left_ptr"
        "share/icons/hicolor/icon-theme.cache"
        "libexec"
      ];
      mustExist = [
        "share/icons/hicolor/48x48/apps/io.example.HostConfig.png"
        "share/metainfo/io.example.HostConfig.metainfo.xml"
        "share/man/man1/hostcfg.1"
      ];
      fileContains."share/applications/io.example.HostConfig.desktop" = "Exec=${launcherPath} --profile ";
    };

    export-sanitisation = check "export-sanitisation" (w fakeExports) fakeExports {
      decision = "wrapped";
      groups."io.example.Exports" = {
        method = "own-id";
        dbusExported = [ "io.example.Exports.service" ];
        dbusRemoved = [ "io.example.Exports.Other.service" ];
      };
      mustNotExist = [
        "share/applications/expo-link.desktop"
        "share/applications/mimeapps.list"
        "share/mime/mime.cache"
        "share/dbus-1/services/io.example.Exports.Other.service"
        "share/gnome-shell/search-providers/steal.ini"
        "share/krunner/dbusplugins/evil.desktop"
        "share/kio/servicemenus/expo-only-evil.desktop"
        "share/kio/servicemenus/linked.desktop"
        "share/kio/servicemenus/upper.DESKTOP"
        "share/kservices5/expo-kf5.desktop"
        "share/kservices5/expo-kf5-hex.desktop"
        "share/kglobalaccel/org.kde.konsole.desktop"
        "share/contractor/expo-upload.contract"
        "share/vulkan/implicit_layer.d"
        "share/vulkan/icd.d"
        "etc/xdg/vulkan"
        "share/kwin"
        "share/kwin-wayland"
        "share/plasma"
      ];
      fileContains = {
        "share/kio/servicemenus/expo.desktop" = [
          "Exec=${launcherPath} --profile "
          "Actions=open;"
        ];
        "share/file-manager/actions/expo.desktop" = "Exec=${launcherPath} --profile ";
        "share/kglobalaccel/io.example.Exports.desktop" = "Exec=${launcherPath} --profile ";
        "share/applications/io.example.Exports.desktop" = [
          "Exec=${launcherPath} --profile "
          "X-Flatpak=io.example.Exports"
        ];
        "etc/xdg/autostart/expo-tray.desktop" = "Hidden=true";
        "etc/xdg/autostart/expo-session.desktop" = "Hidden=true";
        "share/mime/packages/expo.xml" = ''weight="5"'';
        "share/gnome-shell/search-providers/io.example.Exports.search-provider.ini" =
          "DefaultDisabled=true";
        "share/krunner/dbusplugins/io.example.Exports.desktop" = [
          "X-Plasma-DBusRunner-Service=io.example.Exports"
          "X-Flatpak=io.example.Exports"
        ];
      };
      fileLacks = {
        "share/applications/io.example.Exports.desktop" = [
          "SubstituteUID"
          "ExtraInfoScript"
          "Exec[de]"
          "X-Hidden"
          "--hidden"
        ];
        "etc/xdg/autostart/expo-tray.desktop" = "Autostart-enabled";
        "etc/xdg/autostart/expo-session.desktop" = "Autostart-Phase";
        "share/mime/packages/expo.xml" = [
          "magic"
          "EXPO"
          "root-XML"
          ''weight="100"''
        ];
        "share/dbus-1/services/io.example.Exports.service" = "User=";
        "share/gnome-shell/search-providers/io.example.Exports.search-provider.ini" =
          "DefaultDisabled=false";
        "share/krunner/dbusplugins/io.example.Exports.desktop" = "EnabledByDefault";
        "share/kio/servicemenus/expo.desktop" = [
          "expo-evil-menu"
          "ShowIfDBusCall"
        ];
        "share/file-manager/actions/expo.desktop" = [
          "expo-evil-show"
          "ShowIfTrue"
        ];
        "share/kglobalaccel/io.example.Exports.desktop" = "X-KDE-Shortcuts";
      };
    };

    export-links-outside-store =
      check "export-links-outside-store" (w fakeExportLinks) fakeExportLinks
        {
          decision = "wrapped";
          groups."io.example.Links" = { };
          mustNotExist = [
            "etc/xdg/autostart"
            "share/kio/servicemenus"
            "share/kservices5"
            "share/file-manager/actions/fma.desktop"
            "bin/linky-helper"
            "share/kglobalaccel"
          ];
          buildFindings = [
            "s: is a link that leads nowhere (/run/user/1000/app/io.example.Links/a/b)"
          ];
          mustExist = [
            "etc/xdg"
            "share/kio"
            "bin/linky"
          ];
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

    # Two launcher entries that the configuration wrote (Home Manager's
    # xdg.desktopEntries) start the same app with different arguments, next
    # to the app itself: one buildEnv (home.path has no ignoreCollisions)
    # holds all three, and each entry runs its own arguments. Home Manager
    # installs its entries with hiPrio, so a file of an entry that has the
    # name of one of the app's own would silently replace it.
    buildenv-launchers-same-app =
      let
        calc = "${pkgs.gnome-calculator}/bin/gnome-calculator";
        adv = lib.hiPrio (launcher "calc-advanced" "${calc} --mode=advanced");
        basic = lib.hiPrio (launcher "calc-basic" "${calc} --mode=basic");
        wf = fl.mkWrapFn {
          userLaunchers.paths = map toString [
            adv
            basic
          ];
        };
        env = pkgs.buildEnv {
          name = "flatnix-test-env-launchers";
          paths = map wf [
            adv
            basic
            pkgs.gnome-calculator
          ];
        };
      in
      pkgs.runCommand "flatnix-lib-buildenv-launchers" { nativeBuildInputs = [ pkgs.jq ]; } ''
        set -x
        # the app's own profile keeps its app ID as file name (app index,
        # flatnix info); each launcher entry's is its own
        jq -e '.command.binaries | has("gnome-calculator")' ${env}/share/flatnix/org.gnome.Calculator.profile.json
        for m in advanced basic; do
          d=${env}/share/applications/calc-$m.desktop
          grep -q -- "-- ${calc} --mode=$m" $d
          prof=$(sed -n 's/^Exec=.* --profile \([^ ]*\) .*/\1/p' $d)
          [ "$(basename "$prof")" = org.gnome.Calculator@calc-$m.profile.json ]
          test -f ${env}/share/flatnix/org.gnome.Calculator@calc-$m.profile.json
          test -f ${env}/share/flatnix/org.gnome.Calculator@calc-$m.closure
          jq -e --arg c "''${prof%.profile.json}.closure" '.appId == "org.gnome.Calculator" and .storeClosure == $c' "$prof"
        done
        set +x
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
      # it stays for the system's owner, and the report lists it
      manifest.systemUnits = [ "lib/systemd/system/unused.service" ];
      mustExist = [ "lib/systemd/system/unused.service" ];
    };

    # Another app's desktop ID without its program gets neither its identity nor
    # its grants; inline unit commands, unit auto-enablement and host-loaded
    # code do not survive wrapping.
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

    # A dropped bus-name wildcard that covers the tray names (Flathub's
    # org.kde.*=own, about fifteen apps) leaves them, and its match.dropped
    # entry lists them in `kept`: the profile passes the schema and the
    # launcher's own check (check_wrapper.py), and the names are granted.
    escape-tray-names =
      let
        app = pkgs.runCommand "fake-tray-1.0" { } (
          script "tray"
          + desktop {
            id = "tray";
            exec = "tray";
          }
        );
        appId = "me.timschneeberger.GalaxyBudsClient";
        wrapped = fl.wrapPackage {
          package = app;
          inherit appId;
        };
        prof = "share/flatnix/${appId}.profile.json";
      in
      pkgs.runCommand "flatnix-lib-escape-tray-names"
        {
          nativeBuildInputs = [ pkgs.jq ];
          checks = [
            (check "escape-tray-names" wrapped app {
              decision = "wrapped";
              groups.${appId} = {
                method = "override";
                source = "flathub";
              };
            })
          ];
        }
        ''
          jq -e '.permissions.sessionBus["org.kde.*"] == null' ${wrapped}/${prof}
          jq -e '.permissions.sessionBus["org.kde.StatusNotifierItem-2-1"] == "own"' ${wrapped}/${prof}
          jq -e '[.match.dropped[] | select(.value == "org.kde.*=own") | .kept[]]
            | index("org.kde.StatusNotifierWatcher=talk") != null' ${wrapped}/${prof}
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
          "ExecStop=/run/current-system/sw/bin/true ; ${launcherPath} --profile "
          " -- ${fakeEdge}/bin/edge-helper stop"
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

    # The library refuses the binds the modules refuse (architecture.md
    # 6.11): without the check, the profile would mount the raw session bus
    # or X11 socket after the proxies. Evaluation only; the allowed
    # `~/Games` bind is the `overrides` check above, which builds.
    bind-refusals =
      let
        refusedDrv = w: !(builtins.tryEval w.drvPath).success;
        bus = [ { src = "$XDG_RUNTIME_DIR/bus"; } ];
        direct = fl.wrapPackage {
          package = pkgs.swayimg;
          extraBinds = bus;
        };
        viaOverrides = fl.mkWrapFn { overrides.swayimg.extraBinds = bus; } pkgs.swayimg;
        # an app ID key applies to every wrapper
        viaAppId = fl.mkWrapFn {
          overrides."org.example.Other".extraBinds = bus;
        } pkgs.swayimg;
        x11 = fl.wrapPackage {
          package = pkgs.swayimg;
          extraBinds = [ { src = "/tmp/.X11-unix/X0"; } ];
        };
        tmpAncestor = fl.wrapPackage {
          package = pkgs.swayimg;
          extraBinds = [
            {
              src = "/tmp";
              dest = "/mnt/tmp";
            }
          ];
        };
        allowed = fl.wrapPackage {
          package = pkgs.swayimg;
          extraBinds = [
            {
              src = "~/Games";
              mode = "rw";
            }
          ];
        };
      in
      assert lib.assertMsg (refusedDrv direct) "bind-refusals: wrapPackage binds $XDG_RUNTIME_DIR/bus";
      assert lib.assertMsg (refusedDrv viaOverrides)
        "bind-refusals: mkWrapFn overrides.<pname> binds $XDG_RUNTIME_DIR/bus";
      assert lib.assertMsg (refusedDrv viaAppId)
        "bind-refusals: mkWrapFn overrides.<appId> binds $XDG_RUNTIME_DIR/bus";
      assert lib.assertMsg (refusedDrv x11) "bind-refusals: wrapPackage binds /tmp/.X11-unix/X0";
      assert lib.assertMsg (refusedDrv tmpAncestor) "bind-refusals: wrapPackage binds /tmp";
      assert lib.assertMsg (!refusedDrv allowed) "bind-refusals: wrapPackage refuses ~/Games";
      pkgs.runCommand "flatnix-lib-bind-refusals" { } "touch $out";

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

    # broadGrantsCheck = "error" (docs/security-tradeoffs.md 4.2), end to
    # end: Flathub's org.gnome.TextEditor has filesystems=host, and the
    # builder resolves gnome-text-editor to it. Unacknowledged, the build
    # stops and names the app and both fixes; acknowledged by app ID,
    # narrowed, or passed through unwrapped, it builds. The report lists
    # the app as an error with the same message and keeps its groups, so
    # its CHECK line and broadGrants entry stay.
    broad-grants-check =
      let
        te = pkgs.gnome-text-editor;
        cfgWith = extra: { broadGrantsCheck = "error"; } // extra;
        wrapWith = extra: fl.mkWrapFn (cfgWith extra) te;
        f = expectBuildFailure (wrapWith { });
        acked = wrapWith {
          overrides."org.gnome.TextEditor".acknowledgedBroadGrants = [ "host" ];
        };
        narrowed = wrapWith {
          overrides.gnome-text-editor.permissions = [
            "--nofilesystem=host"
            "--filesystem=xdg-documents"
          ];
        };
        disabled = wrapWith { overrides."org.gnome.TextEditor".enable = false; };
        r = fl.report (cfgWith { }) [ te ];
      in
      pkgs.runCommand "flatnix-lib-broad-grants-check" { nativeBuildInputs = [ pkgs.jq ]; } ''
        log=${f}/testBuildFailure.log
        cat "$log"
        grep -qF "(package name gnome-text-editor, app ID org.gnome.TextEditor) keeps the broad Flathub filesystem grant host," "$log"
        grep -qF 'apps.gnome-text-editor.permissions = [ "--nofilesystem=host" ];' "$log"
        grep -qF 'apps.gnome-text-editor.acknowledgedBroadGrants = [ "host" ];' "$log"
        jq -e '.groups[0].appId == "org.gnome.TextEditor" and .groups[0].broadGrants == ["host"]' ${acked}/nix-support/flatnix-manifest.json
        jq -e '.groups[0].broadGrants == []' ${narrowed}/nix-support/flatnix-manifest.json
        # passed through: the original package, linked
        test "$(readlink -f ${disabled})" = "$(readlink -f ${te})"
        jq -e '.packages[0].decision == "error" and (.packages[0].reason | contains("acknowledgedBroadGrants = [ \"host\" ]"))' ${r}/report.json
        jq -e '.packages[0].classified == "wrapped" and .packages[0].groups[0].broadGrants == ["host"]' ${r}/report.json
        jq -e '.broadGrants == [{"package": "${te.name}", "pname": "gnome-text-editor", "appId": "org.gnome.TextEditor", "filesystems": ["host"]}]' ${r}/report.json
        grep -q "org.gnome.TextEditor .*CHECK: not meaningfully sandboxed: host reaches" ${entries r}
        touch $out
      '';

    # strictness = "narrowed" (docs/security-tradeoffs.md 4.14), end to
    # end: Flathub's org.gnome.TextEditor has filesystems=host, and GTK 4
    # carries the FileChooser portal's client code. Narrowed, its host
    # grant becomes xdg-documents and xdg-download, broadGrantsCheck
    # passes, and the report says NOTE: narrowed with the evidence. A
    # grant the configuration adds stays; the default leaves the profile
    # as it was.
    narrowing =
      let
        te = pkgs.gnome-text-editor;
        cfg = {
          strictness = "narrowed";
          broadGrantsCheck = "error";
        };
        narrowed = fl.mkWrapFn cfg te;
        userHost = fl.mkWrapFn {
          strictness = "narrowed";
          overrides.gnome-text-editor.permissions = [ "--filesystem=host:ro" ];
        } te;
        perApp = fl.mkWrapFn { overrides."org.gnome.TextEditor".strictness = "narrowed"; } te;
        plain = fl.mkWrapFn { } te;
        r = fl.report cfg [ te ];
        profileOf = w: "${w}/share/flatnix/org.gnome.TextEditor.profile.json";
      in
      pkgs.runCommand "flatnix-lib-narrowing" { nativeBuildInputs = [ pkgs.jq ]; } ''
        m=${narrowed}/nix-support/flatnix-manifest.json
        jq . "$m" | head -c 20000
        jq -e '.groups[0].appId == "org.gnome.TextEditor" and .groups[0].broadGrants == []' "$m"
        jq -e '.groups[0].narrowing.narrowed | length == 1' "$m"
        jq -e '.groups[0].narrowing.narrowed[0] | .grant == "host" and .replacement == ["xdg-documents", "xdg-download"] and (.evidence | length > 0)' "$m"
        jq -e '.groups[0].layers[0:2] == ["flathub:org.gnome.TextEditor", "nix-narrowed"]' "$m"
        p=${profileOf narrowed}
        jq -e '.permissions.context.filesystems as $f | ($f | index("!host")) != null and ($f | index("xdg-documents")) != null and ($f | index("xdg-download")) != null and ($f | index("host")) == null' "$p"
        # the per-app option does the same
        jq -e '.groups[0].narrowing.narrowed[0].grant == "host"' ${perApp}/nix-support/flatnix-manifest.json
        # a grant the configuration adds is never narrowed
        jq -e '.permissions.context.filesystems | index("host:ro") != null' ${profileOf userHost}
        jq -e '.groups[0].narrowing.kept == [{"grant": "host", "reason": "granted-again"}]' ${userHost}/nix-support/flatnix-manifest.json
        # the default: no narrowing, the Flathub grant as before
        jq -e '(.groups[0] | has("narrowing") | not) and .groups[0].broadGrants == ["host"]' ${plain}/nix-support/flatnix-manifest.json
        jq -e '.permissions.context.filesystems | index("host") != null' ${profileOf plain}
        # the report
        jq -e '.packages[0].decision == "wrapped" and .packages[0].groups[0].narrowing.narrowed[0].grant == "host"' ${r}/report.json
        grep -q "org.gnome.TextEditor .*NOTE: narrowed: host -> xdg-documents xdg-download, FileChooser portal" ${entries r}
        touch $out
      '';

    # permissionOrigins (docs/configuration.md, "Where a permission comes
    # from"), end to end: with it the profile records what each layer set
    # (match.layerGrants, valid against the schema: check_wrapper.py),
    # without it the profile has no record, and the effective permissions
    # are the same either way.
    permission-origins =
      let
        te = pkgs.gnome-text-editor;
        overrides.gnome-text-editor.permissions = [
          "--nofilesystem=host"
          "--filesystem=xdg-documents"
        ];
        on = fl.mkWrapFn {
          inherit overrides;
          permissionOrigins = true;
        } te;
        off = fl.mkWrapFn { inherit overrides; } te;
        prof = w: "${w}/share/flatnix/org.gnome.TextEditor.profile.json";
        valid = check "permission-origins" on te {
          decision = "wrapped";
          groups."org.gnome.TextEditor".layers = [
            "flathub:org.gnome.TextEditor"
            "module:apps.gnome-text-editor"
          ];
        };
      in
      pkgs.runCommand "flatnix-lib-permission-origins" { nativeBuildInputs = [ pkgs.jq ]; } ''
        test -e ${valid}
        jq -e '.match | has("layerGrants") | not' ${prof off}
        jq -e '[.match.layerGrants[].layer] == ["flathub:org.gnome.TextEditor", "module:apps.gnome-text-editor"]' ${prof on}
        jq -e '.match.layerGrants[0].permissions.context.filesystems | index("host") != null' ${prof on}
        jq -e '.match.layerGrants[1].args == ["--nofilesystem=host", "--filesystem=xdg-documents"]' ${prof on}
        jq -e '.match.layerGrants[1].option == "overrides.gnome-text-editor.permissions"' ${prof on}
        test "$(jq -S .permissions ${prof on})" = "$(jq -S .permissions ${prof off})"
        touch $out
      '';

    # meta.sourceProvenance (docs/security-tradeoffs.md 4.13): Flathub's
    # org.gnome.TextEditor has filesystems=host. Marked binaryNativeCode
    # (meta only: the same package build), its report line says
    # provenance=binary with the NOTE, and its profile and manifest record
    # the values; marked fromSource, provenance=source without the NOTE; not
    # marked (nixpkgs' own), provenance=unknown without the NOTE, and its
    # profile has no sourceProvenance.
    source-provenance =
      let
        te = pkgs.gnome-text-editor;
        mark =
          types:
          te.overrideAttrs (o: {
            meta = (o.meta or { }) // {
              sourceProvenance = types;
            };
          });
        bin = mark [ lib.sourceTypes.binaryNativeCode ];
        src = mark [ lib.sourceTypes.fromSource ];
        wBin = fl.mkWrapFn { } bin;
        wTe = fl.mkWrapFn { } te;
        rBin = fl.report { } [ bin ];
        rSrc = fl.report { } [ src ];
        rTe = fl.report { } [ te ];
        profile = "share/flatnix/org.gnome.TextEditor.profile.json";
      in
      # the meta change leaves the package itself as it is
      assert bin.drvPath == te.drvPath;
      assert wBin.flatnixSpec.package.sourceProvenance == [ "binaryNativeCode" ];
      assert !(wTe.flatnixSpec.package ? sourceProvenance);
      # one source type, not in a list
      assert
        (fl.mkWrapFn { } (mark lib.sourceTypes.fromSource)).flatnixSpec.package.sourceProvenance == [
          "fromSource"
        ];
      # meta is the package's: without config.checkMeta any value reaches
      # the wrapper, and only the lib.sourceTypes short names are kept, so
      # package text never reaches the report or the permissions diff
      assert
        (fl.mkWrapFn { } (mark [
          lib.sourceTypes.binaryNativeCode
          "x\n    CHECK: fake"
          (builtins.fromJSON ''"\u001b[2J"'')
          { shortName = "fromSource\r"; }
          { }
          3
          "fromSource"
        ])).flatnixSpec.package.sourceProvenance == [
          "binaryNativeCode"
          ""
          ""
          ""
          ""
          ""
          "fromSource"
        ];
      pkgs.runCommand "flatnix-lib-source-provenance" { nativeBuildInputs = [ pkgs.jq ]; } ''
        jq -e '.match.sourceProvenance == ["binaryNativeCode"]' ${wBin}/${profile}
        jq -e '.match | has("sourceProvenance") | not' ${wTe}/${profile}
        jq -e '.groups[0].provenance == "binary" and .groups[0].sourceProvenance == ["binaryNativeCode"]' ${wBin}/nix-support/flatnix-manifest.json
        jq -e '.groups[0].provenance == "unknown" and .groups[0].sourceProvenance == null' ${wTe}/nix-support/flatnix-manifest.json
        cat ${rBin}/report.txt
        jq -e '.packages[0].groups[0].provenance == "binary"' ${rBin}/report.json
        grep -q "org.gnome.TextEditor .*source=flathub provenance=binary" ${entries rBin}
        grep -qF "NOTE: binary app (binaryNativeCode) with broad grants: host." ${entries rBin}
        jq -e '.packages[0].groups[0].provenance == "source"' ${rSrc}/report.json
        grep -q "org.gnome.TextEditor .*source=flathub provenance=source" ${entries rSrc}
        (! grep -q "NOTE: binary app" ${entries rSrc})
        jq -e '.packages[0].groups[0].provenance == "unknown"' ${rTe}/report.json
        grep -q "org.gnome.TextEditor .*source=flathub provenance=unknown" ${entries rTe}
        (! grep -q "NOTE: binary app" ${entries rTe})
        touch $out
      '';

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
            # named after where it came from (wrap.py option_name)
            grep -q "^flatnix-mkprofile: error: flatnix.lib.wrapPackage argument permissions (swayimg-5.7): invalid finish-arg" err-${n}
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

    # cli sandboxes (docs/cli-sandbox.md 6.4): profile valid, programs
    # selection, only bin/ exported, no lib/data or DB in the spec, the
    # generic Electron runtime detection, and the shell-only entry.
    cli =
      let
        tool = pkgs.runCommand "fake-tool-1.0" { } (
          script "tool"
          + script "tool-helper"
          + ''
            mkdir -p $out/share/man/man1 $out/share/bash-completion/completions $out/share/applications
            echo man > $out/share/man/man1/tool.1
            echo complete > $out/share/bash-completion/completions/tool
            printf '[Desktop Entry]\nType=Application\nName=t\nExec=tool\n' > $out/share/applications/tool.desktop
          ''
        );
        all = fl.wrapCli {
          name = "tool";
          package = tool;
          network = true;
          allowSshAgent = true;
          env.FOO = "bar";
          envPassthrough = [ "MY_KEY" ];
          projectReadOnly = [ ".envrc" ];
          projectRootMarkers = [ "flake.nix" ];
          binds = [
            {
              src = "~/.ssh/known_hosts";
              dest = "~/.ssh/known_hosts";
              optional = true;
            }
          ];
        };
        one = fl.wrapCli {
          name = "one";
          package = tool;
          programs = [ "tool" ];
          allowNixDaemon = true;
          nixPackage = pkgs.nix;
        };
        # the daemon with the user's own trust: no proxy
        oneInherit = fl.wrapCli {
          name = "one-inherit";
          package = tool;
          programs = [ "tool" ];
          allowNixDaemon = true;
          nixDaemonTrust = "inherit";
          nixPackage = pkgs.nix;
        };
        electron = fl.wrapCli {
          name = "el";
          package = fakeElectronApp;
        };
        electronUserns = fl.wrapCli {
          name = "el2";
          package = fakeElectronApp;
          allowUserNamespaces = true;
        };
        shellOnly = fl.wrapCli {
          name = "sh-only";
          protectHostExecuted = [ ".hg/hgrc" ];
        };
        # hardening.ioUring = "deny" for a cli sandbox (the module passes
        # the global or the entry's value as options.ioUring)
        ioUringDeny = fl.wrapCli {
          name = "iou";
          package = tool;
          options.ioUring = "deny";
        };
        # portals: the session bus (filtered to the portals) and the
        # document portal, nothing else
        portals = fl.wrapCli {
          name = "pt";
          package = tool;
          portals = true;
        };
        # Landlock per entry (cli.<name>.landlock reaches wrapCli as options)
        llReq = fl.wrapCli {
          name = "llreq";
          package = tool;
          network = true;
          options.landlock = "require";
        };
        # the report section: the eval-time grants, then the CHECKs of the
        # generic classifiers (docs/cli-sandbox.md 6.1)
        report = fl.cliReport [
          {
            name = "a";
            appId = "org.flatnix.cli.a";
            package = "a-1";
            grants = [ "network" ];
            spec = {
              name = "a";
              permissions = [ "--talk-name=org.freedesktop.Flatpak" ];
              allowUserNamespaces = false;
              cli.binds = [
                {
                  src = "~/x";
                  mode = "rw";
                }
              ];
            };
          }
          {
            name = "b";
            appId = "org.flatnix.cli.b";
            package = "(shell only)";
            grants = [ "home ~/.var/cli/b" ];
            spec = {
              name = "b";
              permissions = [ ];
              allowUserNamespaces = false;
              cli.binds = [ ];
            };
          }
        ];
        # the default of protectHostExecuted (the one documented exception
        # to the no-per-tool-knowledge rule) reaches the profile as data
        hostExecutedJSON = builtins.toJSON (import ../cli-host-executed.nix);
        sh = fl.mkCliShell {
          entries = {
            inherit all one;
          };
        };
        prof = w: "${w}/share/flatnix/${w.flatnixCli.appId}.profile.json";
      in
      assert lib.assertMsg (all.flatnixWrapped && all.meta.priority < 5) "cli: not a hiPrio wrapper";
      assert lib.assertMsg (
        !(lib.hasInfix "flathub" (builtins.toJSON all.drvAttrs.flatnix or ""))
      ) "cli: the spec names the Flathub database";
      pkgs.runCommand "flatnix-lib-cli"
        {
          nativeBuildInputs = [
            py
            pkgs.jq
          ];
        }
        ''
          set -x
          for p in ${prof all} ${prof one} ${prof oneInherit} ${prof electron} ${prof electronUserns} ${prof shellOnly} ${prof portals} ${prof llReq} ${prof ioUringDeny}; do
            PYTHONPATH=${mkprofileLib} python3 -I -B -c 'import sys; sys.path.insert(0, sys.argv[1]); from flatnix_mkprofile.cli import main; sys.exit(main(sys.argv[2:]))' \
              ${mkprofileLib} check-profile --schema ${schema} "$p"
          done
          ls ${all}/bin | sort | tr '\n' ' ' | grep -qx 'tool tool-helper '
          ls ${one}/bin | tr '\n' ' ' | grep -qx 'tool '
          test ! -e ${all}/share/man && test ! -e ${all}/share/applications && test ! -e ${all}/share/bash-completion
          grep -q -- '--profile ${prof all} -- ${tool}/bin/tool "$@"' ${all}/bin/tool
          jq -e '.appId == "org.flatnix.cli.tool" and .match.source == "cli"' ${prof all}
          jq -e '.permissions.context.shared == ["network"] and .permissions.context.sockets == ["ssh-auth"]' ${prof all}
          jq -e '.permissions.environment == {"FOO": "bar"} and .options.extraEnvPassthrough == ["MY_KEY"]' ${prof all}
          jq -e '.cli.project.readOnly == [".envrc"] and .cli.binds[0].dest == "~/.ssh/known_hosts" and .cli.sessionBus == false' ${prof all}
          jq -e '.options.a11yBus == false and .options.documentPortal == false' ${prof all}
          jq -e '.options.landlock == "require"' ${prof llReq}
          jq -e '.options.landlock == "auto"' ${prof all}
          grep -q '^org.flatnix.cli.a  a-1  network, CHECK: host-escape grant: org.freedesktop.Flatpak=talk ' ${report}/report.txt
          grep -q 'CHECK: writable home path: bind ~/x rw ' ${report}/report.txt
          grep -qx 'org.flatnix.cli.b  (shell only)  home ~/.var/cli/b' ${report}/report.txt
          cmp ${report}/report.txt ${report.txt}
          jq -e '.schemaVersion == 1 and (.cli | map(.name)) == ["a", "b"] and .cli[1].grants == ["home ~/.var/cli/b"]' ${report}/report.json
          jq -e '.options.ioUring == null' ${prof all}
          jq -e '.options.ioUring == "deny"' ${prof ioUringDeny}
          jq -e '.cli.sessionBus == true and .options.documentPortal == true and .options.a11yBus == false' ${prof portals}
          jq -e '(.permissions.sessionBus // {}) == {} and (.permissions.systemBus // {}) == {} and (.permissions.context.sockets // []) == []' ${prof portals}
          jq -e '.cli.project.mode == "cwd" and .cli.project.rootMarkers == ["flake.nix"]' ${prof all}
          jq -e '.cli.project == {"mode": "cwd", "path": null, "rootMarkers": [], "readOnly": [], "readOnlyIfPresent": ${hostExecutedJSON}}' ${prof one}
          jq -e '.cli.project.readOnlyIfPresent == [".hg/hgrc"]' ${prof shellOnly}
          jq -e '.cli.nixDaemon and .cli.nixStore == "all" and (.command.path | map(test("-nix-")) | any)' ${prof one}
          # the build-time probe: the pinned Nix runs the untrusted daemon
          # proxy (docs/cli-sandbox.md 5.9)
          jq -e '.cli.nixDaemonTrust == "untrusted" and .cli.nixDaemonProxy == "${lib.getBin pkgs.nix}/bin/nix"' ${prof one}
          jq -e '.cli.nixDaemonTrust == "inherit" and (.cli | has("nixDaemonProxy") | not)' ${prof oneInherit}
          jq -e '(.cli | has("nixDaemonTrust") | not) and (.cli | has("nixDaemonProxy") | not)' ${prof all}
          jq -e '.permissions.environment.ELECTRON_DISABLE_SANDBOX == "1"' ${prof electron}
          jq -e '.permissions.environment | has("ELECTRON_DISABLE_SANDBOX") | not' ${prof electronUserns}
          jq -e '.cli.userNamespaces' ${prof electronUserns}
          jq -e '.command.default == [.cli.shell] and .command.binaries == {}' ${prof shellOnly}
          test ! -e ${shellOnly}/bin
          jq -e '.decision == "wrapped-cli"' ${all}/nix-support/flatnix-manifest.json
          grep -q "profile=${prof one}" ${sh}/bin/flatnix-shell
          # --help/--version on stdout (exit 0), usage errors exit 125
          ${sh}/bin/flatnix-shell --help > help.txt
          grep -q "^usage: flatnix-shell " help.txt
          grep -qx "sandboxes: all one" help.txt
          [ "$(${sh}/bin/flatnix-shell --version)" = "flatnix-shell ${flatnix-run.version or "unknown"}" ]
          usage_error() {
            rc=0
            ${sh}/bin/flatnix-shell "$@" > out.txt 2> err.txt || rc=$?
            cat err.txt
            [ "$rc" = 125 ] && [ ! -s out.txt ] && grep -q "^usage: flatnix-shell " err.txt
          }
          usage_error --bogus && grep -qx "flatnix-shell: unknown option '--bogus'" err.txt
          usage_error a b && grep -qx "flatnix-shell: more than one DIR: 'a' and 'b'" err.txt
          usage_error -s && grep -qx "flatnix-shell: -s needs a sandbox name" err.txt
          usage_error -s nosuch && grep -qx "flatnix-shell: no cli sandbox named 'nosuch'" err.txt
          usage_error -- true && grep -q "several sandboxes exist" err.txt
          # the completions offer the entry names
          ${pkgs.bashInteractive}/bin/bash -euc '
            source "$1"
            COMP_WORDS=(flatnix-shell -s "")
            COMP_CWORD=2
            _flatnix_shell
            [ "''${COMPREPLY[*]}" = "all one" ]
            COMP_WORDS=(flatnix-shell --v)
            COMP_CWORD=1
            _flatnix_shell
            [ "''${COMPREPLY[*]}" = "--version" ]
          ' _ ${sh}/share/bash-completion/completions/flatnix-shell.bash
          ${pkgs.zsh}/bin/zsh -n ${sh}/share/zsh/site-functions/_flatnix-shell
          grep -q "sandbox:(all one)" ${sh}/share/zsh/site-functions/_flatnix-shell
          touch $out
        '';

    # --- desktop components (architecture.md 5.1.1) -----------------------
    # Detected, and sandboxed by default (desktopComponents = "sandboxed"):
    # the signals are the package's own claim.
    component-panel = check "component-panel" (w fakePanel) fakePanel {
      decision = "wrapped";
      groups."org.flatnix.fake-panel".source = "strict";
    };
    # desktopComponents = "unsandboxed": left unsandboxed as a whole
    # (passthrough symlinks).
    component-unsandboxed = check "component-unsandboxed" (wcu fakePanel) fakePanel {
      decision = "passthrough";
    };
    # `exclude` exempts one component (it then runs unsandboxed): the
    # package is left as it is, unwrapped.
    component-excluded =
      let
        ex = fl.mkWrapFn { exclude = [ "fake-panel" ]; } fakePanel;
      in
      pkgs.runCommand "flatnix-lib-check-component-excluded" { } ''
        test "$(readlink -f ${ex})" = "$(readlink -f ${fakePanel})"
        touch $out
      '';
    # ... also behind an FHS launcher whose runScript runs it (issue 183),
    # with desktopComponents = "unsandboxed"
    component-fhs-panel = check "component-fhs-panel" (wcu fakeFhsPanel) fakeFhsPanel {
      decision = "passthrough";
    };
    # A launcher entry that starts the panel with its own arguments: not
    # the panel's own command, so sandboxed as the launcher's own app.
    component-entry = check "component-entry" (w fakePanelEntry) fakePanelEntry {
      decision = "wrapped";
      groups."io.example.PanelEntry".source = "strict";
    };
    # Ordinary app linking another package's two-family library.
    not-component-lib-user = check "not-component-lib-user" (w fakeLibUser) fakeLibUser {
      decision = "wrapped";
      groups."io.example.LibUser".source = "strict";
    };
    not-component-activation-unit =
      check "not-component-activation-unit" (w fakeActivationUnit) fakeActivationUnit
        {
          decision = "wrapped";
          groups."io.example.ActApp".source = "strict";
        };
    not-component-single-instance =
      check "not-component-single-instance" (w fakeSingleInstanceUnit) fakeSingleInstanceUnit
        {
          decision = "wrapped";
          groups."io.example.SiApp".source = "strict";
        };
    component-session-unit = check "component-session-unit" (wcu fakeSessionUnit) fakeSessionUnit {
      decision = "passthrough";
    };
    component-notifier = check "component-notifier" (wcu fakeNotifier) fakeNotifier {
      decision = "passthrough";
    };
    # Not components: wrapped as before.
    not-component-overlay = check "not-component-overlay" (w fakeOverlay) fakeOverlay {
      decision = "wrapped";
      groups."org.flatnix.fake-overlay".source = "strict";
    };
    not-component-catalog = check "not-component-catalog" (w fakeCatalog) fakeCatalog {
      decision = "wrapped";
      groups."org.flatnix.fake-catalog".source = "strict";
    };
    not-component-xdg = check "not-component-xdg" (w fakeXdgWin) fakeXdgWin {
      decision = "wrapped";
      groups."org.flatnix.fake-xdgwin".source = "strict";
    };
    not-component-idle-unit = check "not-component-idle-unit" (w fakeIdleUnit) fakeIdleUnit {
      decision = "wrapped";
      groups."io.example.IdleUnit".units = [ "idle.service" ];
    };
    # desktopComponents = "sandboxed" and extraPackagesToWrap sandbox it.
    component-sandboxed =
      check "component-sandboxed" (fl.mkWrapFn { desktopComponents = "sandboxed"; } fakePanel) fakePanel
        {
          decision = "wrapped";
          groups."org.flatnix.fake-panel".source = "strict";
        };
    component-forced =
      check "component-forced" (fl.mkWrapFn { extraPackagesToWrap = [ fakePanel ]; } fakePanel) fakePanel
        {
          decision = "wrapped";
          groups."org.flatnix.fake-panel".source = "strict";
        };
    # Reasons and evidence (classification JSON). `r` classifies with
    # desktopComponents = "unsandboxed", so that the reason names the
    # signal; `d` with the default.
    components =
      let
        r =
          p:
          fl.resolveAppId {
            package = p;
            desktopComponents = "unsandboxed";
          };
        d = p: fl.resolveAppId { package = p; };
        ro =
          p:
          fl.resolveAppId {
            package = p;
            desktopComponents = "sandboxed";
          };
        # the deprecated name of "sandboxed" (before 0.3)
        old =
          p:
          fl.resolveAppId {
            package = p;
            desktopComponents = "report-only";
          };
      in
      pkgs.runCommand "flatnix-lib-components" { nativeBuildInputs = [ pkgs.jq ]; } ''
        # the default sandboxes a detected component and names it
        jq -e '.decision == "wrapped" and .desktopComponents.mode == "sandboxed" and .desktopComponents.detected[0].sandboxed and .desktopComponents.detected[0].pname == "fake-panel"' ${d fakePanel}
        jq -e '.decision == "wrapped" and .desktopComponents.detected[0].sandboxed' ${d fakeSessionUnit}
        jq -e '.decision == "wrapped" and .desktopComponents.detected[0].sandboxed' ${d fakeNotifier}
        jq -e '.decision == "passthrough" and .reason == "desktop-component"' ${r fakePanel}
        # FHS mode: the program the launcher's runScript runs in the root
        # (issue 183), not the bubblewrap script
        jq -e '.decision == "passthrough" and .reason == "desktop-component" and (.desktopComponents.detected[0].evidence[0] | startswith("Wayland layer-shell+window-management (zwlr_foreign_toplevel_manager_v1 zwlr_layer_shell_v1 in fake-panel-1.0/bin/fake-panel (another package) -> "))' ${r fakeFhsPanel}
        # the chain from the package's own program; its own library counts in full
        jq -e '.desktopComponents.detected[0].evidence == ["Wayland layer-shell+window-management (zwlr_foreign_toplevel_manager_v1 zwlr_layer_shell_v1 in bin/fake-panel -> libexec/fake-panel -> lib/libfake-panel.so)"]' ${r fakePanel}
        jq -e '.decision == "wrapped" and .launcherOnly and .groups[0].appId == "io.example.PanelEntry"' ${r fakePanelEntry}
        # another package's program named by the package's own script
        jq -e '.reason == "desktop-component" and (.desktopComponents.detected[0].evidence[0] | endswith("in bin/borrowed -> fake-panel-1.0/bin/fake-panel (another package) -> fake-panel-1.0/libexec/fake-panel (another package) -> fake-panel-1.0/lib/libfake-panel.so (another package))"))' ${r fakeBorrowed}
        # another package's library: one family at most
        jq -e '.decision == "wrapped" and .desktopComponents.detected == []' ${r fakeLibUser}
        # the total once, then what each file added
        jq -e '.reason == "desktop-component" and (.desktopComponents.detected[0].evidence[0] | test("^Wayland layer-shell\\+window-management: layer-shell \\(zwlr_layer_shell_v1 [^;]*in bin/fake-two-files\\); window-management \\(zwlr_foreign_toplevel_manager_v1 in bin/fake-two-files -> fake-top-lib-1.0/lib/libfaketop.so \\(another package\\)\\)$"))' ${r fakeTwoFiles}
        jq -e '.reason == "desktop-component" and .desktopComponents.detected[0].evidence == ["systemd user unit osd.service (PartOf=graphical-session.target)"]' ${r fakeSessionUnit}
        # activation and single-instance units of the app's own D-Bus names
        jq -e '.decision == "wrapped" and .desktopComponents.detected == []' ${r fakeActivationUnit}
        jq -e '.decision == "wrapped" and .desktopComponents.detected == []' ${r fakeSingleInstanceUnit}
        # an infrastructure BusName counts; a unit in both directories is one line
        jq -e '.reason == "desktop-component" and .desktopComponents.detected[0].evidence == ["systemd user unit notifyd.service (PartOf=graphical-session.target)"]' ${r fakeNotifierUnit}
        jq -e '.reason == "desktop-component" and .desktopComponents.detected[0].evidence == ["D-Bus session service org.freedesktop.Notifications"]' ${r fakeNotifier}
        jq -e '.decision == "wrapped" and .desktopComponents.detected == []' ${r fakeOverlay}
        jq -e '.decision == "wrapped" and .desktopComponents.detected == []' ${r fakeCatalog}
        jq -e '.decision == "wrapped" and .desktopComponents.detected == []' ${r fakeXdgWin}
        jq -e '.decision == "wrapped" and .desktopComponents.detected == []' ${r fakeIdleUnit}
        # an app's server mode started by its socket
        jq -e '.decision == "wrapped" and .desktopComponents.detected == []' ${r fakeSocketServer}
        # an aggregate of a component: says so
        jq -e '.reason == "desktop-component" and .desktopComponents.detected[0].owner == "fake-notifier-1.0"' ${r notifierBundle}
        jq -e '.decision == "wrapped" and .desktopComponents.mode == "sandboxed" and .desktopComponents.detected[0].sandboxed' ${ro fakePanel}
        jq -e '.decision == "wrapped" and .desktopComponents.mode == "sandboxed" and .desktopComponents.detected[0].sandboxed' ${old fakePanel}
        set +x
        touch $out
      '';
    # Every session-infrastructure name is one that no Flathub app may own
    # (a sandboxed app can own e.g. org.freedesktop.secrets: not a signal).
    component-names-not-flathub-owned =
      pkgs.runCommand "flatnix-lib-component-names" { nativeBuildInputs = [ pkgs.python3 ]; }
        ''
          python3 -I -B - ${mkprofileLib} ${database}/share/flatnix/flathub-permissions.json <<'PY'
          import json, sys
          sys.path.insert(0, sys.argv[1])
          from flatnix_mkprofile import component as c
          db = json.load(open(sys.argv[2]))
          bad = []
          for app, e in db.items():
              for name, policy in (e.get("sessionBus") or {}).items():
                  base = name[:-2] if name.endswith(".*") else name
                  # (wildcards like org.kde.* are for tray items, not the watcher)
                  if policy == "own" and (c.bus_name_is_session_infrastructure(base) or (base + ".").startswith(c.SESSION_BUS_PREFIXES)):
                      bad.append((app, name))
          print(bad)
          sys.exit(1 if bad else 0)
          PY
          touch $out
        '';

    # --- launcher-only packages (architecture.md 5.1.2) ---------------------
    # An entry that repeats an app's own command gets that app's identity
    # and permissions.
    launcher-app = check "launcher-app" (w calcLauncher) calcLauncher {
      decision = "wrapped";
      groups."org.gnome.Calculator" = {
        method = "metainfo";
        source = "flathub";
        alias = null;
        desktopFiles = [ "calc-launcher.desktop" ];
        closureInfo = closureOf [ pkgs.gnome-calculator ];
        context.shared = [
          "ipc"
          "network"
        ];
      };
      fileContains."share/applications/calc-launcher.desktop" = [
        "-- ${pkgs.gnome-calculator}/bin/gnome-calculator"
        "X-Flatpak=org.gnome.Calculator"
      ];
      mustNotExist = [ "share/applications/org.gnome.Calculator.desktop" ];
    };
    # The configuration's own entry may add arguments.
    launcher-app-same-id = check "launcher-app-same-id" (wu calcLauncherSameId) calcLauncherSameId {
      decision = "wrapped";
      groups."org.gnome.Calculator" = {
        method = "metainfo";
        source = "flathub";
        alias = null;
        desktopFiles = [ "org.gnome.Calculator.desktop" ];
      };
      fileContains."share/applications/org.gnome.Calculator.desktop" =
        "-- ${pkgs.gnome-calculator}/bin/gnome-calculator --mode=advanced";
    };
    # Glue that the configuration wrote (script, script bin, C helper), or
    # a program from PATH: left alone.
    launcher-glue = check "launcher-glue" (wu glueLauncher) glueLauncher { decision = "passthrough"; };
    launcher-glue-bin = check "launcher-glue-bin" (wu glueBinLauncher) glueBinLauncher {
      decision = "passthrough";
    };
    launcher-glue-c = check "launcher-glue-c" (wu glueCLauncher) glueCLauncher {
      decision = "passthrough";
    };
    launcher-path = check "launcher-path" (wu pathLauncher) pathLauncher { decision = "passthrough"; };
    # Mixed: the app entry is sandboxed, the glue entry is not.
    launcher-mixed = check "launcher-mixed" (wu mixedLauncher) mixedLauncher {
      decision = "wrapped";
      groups."org.gnome.Calculator".desktopFiles = [ "calc-launcher.desktop" ];
      passthroughGroups.user-launcher = [ "glue-launcher.desktop" ];
    };
    # Glue that the configuration did not vouch for (local-only or not):
    # wrapped as an unknown app.
    launcher-foreign-glue = check "launcher-foreign-glue" (w foreignGlueLauncher) foreignGlueLauncher {
      decision = "wrapped";
      groups."org.flatnix.foreign-launcher" = {
        method = "synthesized";
        source = "strict";
      };
    };
    launcher-local-glue-untrusted =
      check "launcher-local-glue-untrusted" (w glueLauncher) glueLauncher
        {
          decision = "wrapped";
          groups."org.flatnix.glue-launcher_desktop".source = "strict";
        };
    # An entry that runs commands of its own gets neither the target's identity
    # nor its exclusion.
    launcher-steal-action = check "launcher-steal-action" (w stealAction) stealAction {
      decision = "wrapped";
      groups."org.flatnix.notes-launcher" = {
        method = "synthesized";
        source = "strict";
      };
      fileContains."share/applications/notes-launcher.desktop" = [
        "flatnix-run --profile"
        "X-Flatpak=org.flatnix.notes-launcher"
      ];
    };
    launcher-excluded-action = check "launcher-excluded-action" (w excludedAction) excludedAction {
      decision = "wrapped";
      groups."org.flatnix.term-shortcut".source = "strict";
    };
    launchers =
      let
        r = p: fl.resolveAppId { package = p; };
        ru =
          p:
          fl.resolveAppId {
            package = p;
            userLauncher = true;
          };
        # desktopComponents = "unsandboxed": entries that start a component
        # stay as they are
        rc =
          p:
          fl.resolveAppId {
            package = p;
            desktopComponents = "unsandboxed";
          };
        ruc =
          p:
          fl.resolveAppId {
            package = p;
            userLauncher = true;
            desktopComponents = "unsandboxed";
          };
        ro =
          overrides: p:
          fl.resolveAppId {
            package = p;
            inherit overrides;
          };
        own = ''.decision == "wrapped" and .launcherOnly and ([.groups[] | select(.launcher)] == []) and .groups[0].method == "synthesized"'';
      in
      pkgs.runCommand "flatnix-lib-launchers" { nativeBuildInputs = [ pkgs.jq ]; } ''
        jq -e '.decision == "wrapped" and .launcherOnly and .groups[0].appId == "org.gnome.Calculator" and .groups[0].method == "metainfo" and .groups[0].launcher' ${r calcLauncher}
        jq -e '.groups[0].evidence[0] | test("^Exec starts gnome-calculator-[^/]*/bin/gnome-calculator \\(org.gnome.Calculator, as gnome-calculator-")' ${r calcLauncher}
        jq -e '.groups[0].evidence[1] | test("^Exec: gnome-calculator-[^/]*/bin/gnome-calculator$")' ${r calcLauncher}
        jq -e '.groups[0].evidence[2] | test("^the same commands as gnome-calculator-.*own entry org.gnome.Calculator.desktop$")' ${r calcLauncher}
        # other arguments: only when the configuration wrote the entry
        jq -e '${own}' ${r calcLauncherSameId}
        jq -e '.groups[0].appId == "org.gnome.Calculator" and (.groups[0].evidence | index("entry of userLauncher = true"))' ${ru calcLauncherSameId}
        for f in ${ru glueLauncher} ${ru glueBinLauncher} ${ru glueCLauncher} ${ru pathLauncher}; do
          jq -e '.decision == "passthrough" and .reason == "user-launcher"' $f
        done
        jq -e '.groups[0].evidence == ["Exec runs some-tool from PATH", "Exec: some-tool --flag", "entry of userLauncher = true"]' ${ru pathLauncher}
        jq -e '.reason == "user-launcher" and (.groups[0].evidence[-1] | test("^starts gnome-calculator-.* by store path \\(UNSANDBOXED\\)$"))' ${ru glueAppLauncher}
        # no configuration anchor: package-declared local-only is not trust
        for f in ${r glueLauncher} ${r pathLauncher} ${r glueAppLauncher} ${r forgedLocalGlue}; do
          jq -e '${own}' $f
        done
        # the target's own command: left as the target is
        jq -e '.reason == "launcher:excluded" and (.groups[0].evidence | any(test("^Exec: foot-[^/]*/bin/foot$")))' ${r excludedLauncher}
        jq -e '.reason == "launcher:desktop-component" and (.groups[0].evidence | map(select(startswith("Wayland"))) | length == 1)' ${rc panelLauncher}
        # commands of their own
        for f in ${r stealAction} ${r stealArgv} ${r excludedArgs} ${r excludedAction}; do
          jq -e '${own}' $f
        done
        jq -e '${own}' ${r foreignGlueLauncher}
        # %c / %i pass the launcher's Name and Icon
        # (also with desktopComponents = "sandboxed")
        for f in ${r termInject} ${r calcInject} ${
          fl.resolveAppId {
            package = termInject;
            desktopComponents = "sandboxed";
          }
        }; do
          jq -e '${own}' $f
        done
        # a desktop component without entries of its own: under
        # desktopComponents = "unsandboxed" its bare program, or any command
        # the configuration wrote; not arguments of a third-party launcher,
        # nor under the default (desktopComponents = "sandboxed")
        jq -e '.reason == "launcher:desktop-component" and (.groups[0].evidence | any(test("^systemd user unit fake-bar.service")))' ${rc barLauncher}
        jq -e '.reason == "launcher:desktop-component" and (.groups[0].evidence | index("entry of userLauncher = true"))' ${ruc barArgsLauncher}
        jq -e '${own}' ${rc barArgsLauncher}
        jq -e '${own} and (.groups[0].evidence[0] | test("starts desktop component fake-bar-1.0, SANDBOXED"))' ${r barLauncher}
        jq -e '${own} and (.groups[0].evidence[0] | test("starts desktop component fake-bar-1.0, SANDBOXED"))' ${
          fl.resolveAppId {
            package = barLauncher;
            desktopComponents = "sandboxed";
          }
        }
        jq -e '.decision == "wrapped" and .groups[0].appId == "org.flatnix.multi-launcher_desktop" and (.groups[0].launcher | not)' ${r multiOutLauncher}
        # apps.<target pname> applies to the entries that take its identity
        jq -e '.groups[0].appId == "org.gnome.Calculator" and (.groups[0].layers | index("module:apps.gnome-calculator") != null)' ${
          ro { gnome-calculator.permissions = [ "--share=network" ]; } calcLauncher
        }
        jq -e '.groups[0].appId == "io.example.Calc" and .groups[0].method == "override"' ${
          ro { gnome-calculator.appId = "io.example.Calc"; } calcLauncher
        }
        jq -e '.decision == "passthrough" and .reason == "launcher:disabled"' ${
          ro { gnome-calculator.enable = false; } calcLauncher
        }
        set +x
        touch $out
      '';
    eval-user-launcher =
      let
        spec = cfg: p: (fl.mkWrapFn cfg p).flatnixSpec;
        hm.userLaunchers.desktopEntries = {
          "glue-launcher.desktop" = hmNotesEntry;
          "foreign-launcher-1.0" = hmNotesEntry;
        };
        sameName = pkgs.runCommand "glue-launcher.desktop" { } (desktop {
          id = "glue-launcher";
          exec = "x";
        });
        ok =
          # Home Manager's xdg.desktopEntries: name and local-only
          (spec hm glueLauncher).package.userLauncher == {
            desktopIds = [ "glue-launcher.desktop" ];
            via = "xdg.desktopEntries.glue-launcher";
            # what the entry must say (wrap.py entry_differs)
            expect = hmNotesEntry;
          }
          # a substitutable package of the same name is not the entry
          && (spec hm sameName).package.userLauncher == null
          && (spec hm foreignGlueLauncher).package.userLauncher == null
          # userLaunchers: by store path
          &&
            (spec { userLaunchers.paths = [ "${calcLauncherSameId}" ]; } calcLauncherSameId)
            .package.userLauncher.desktopIds == null
          && (spec { } glueLauncher).package.userLauncher == null
          # the apps.<pname> entries reach local-only packages only
          && (spec { overrides.gnome-calculator.permissions = [ ]; } calcLauncher).launcherOverrides
            ? gnome-calculator
          && (spec { overrides.gnome-calculator.permissions = [ ]; } fakeOwnId).launcherOverrides == { };
      in
      pkgs.runCommand "flatnix-lib-eval-user-launcher" { } (
        if ok then "touch $out" else throw "flatnix: userLauncher/launcherOverrides is wrong"
      );

    # Home Manager entries: trusted only if the entry says what the
    # configuration wrote (a package that takes the entry's derivation
    # name must not pass); report lines of untrusted launchers.
    report-launcher-trust =
      let
        rep = cfg: ps: fl.report cfg ps;
        ok = rep hmNotesCfg [ hmNotes ];
        forged = rep hmNotesCfg [ forgedHmNotes ];
        forgedEnv = rep hmNotesCfg [ forgedHmNotesEnv ];
        bars = rep { desktopComponents = "unsandboxed"; } [
          barLauncher
          barArgsLauncher
        ];
      in
      pkgs.runCommand "flatnix-lib-report-launcher-trust" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${ok}/report.txt ${forged}/report.txt ${forgedEnv}/report.txt ${bars}/report.txt
        jq -e '.packages[0].decision == "passthrough" and .packages[0].reason == "user-launcher"' ${ok}/report.json
        jq -e '.packages[0].groups[0].evidence | index("entry of xdg.desktopEntries.notes")' ${ok}/report.json
        for f in ${forged} ${forgedEnv}; do
          jq -e '.packages[0].decision == "wrapped" and .packages[0].groups[0].method == "synthesized" and .packages[0].groups[0].launcherDefault and .unsandboxedLaunchers == []' $f/report.json
          awk -f ${./report-entries.awk} $f/report.txt > entries.txt
          grep -q "notes.desktop named like xdg.desktopEntries.notes, but its commands are not the configured ones: not the configuration's entry" entries.txt
          grep -q "CHECK: unknown app .*\. If your configuration wrote this launcher, list its package in security.flatnix.userLaunchers" entries.txt
        done
        # a component started by a third-party launcher: CHECK, and listed
        grep -q "^    CHECK: launcher entries bar-launcher.desktop stay UNSANDBOXED (launcher:desktop-component)" ${entries bars}
        grep -q "^    fake-bar-1.0 (started by launcher entries bar-launcher.desktop of bar-launcher.desktop)" ${entries bars}
        jq -e '[.unsandboxedComponents[].owner] == ["fake-bar-1.0"]' ${bars}/report.json
        set +x
        touch $out
      '';

    # Unsandboxed components (desktopComponents = "unsandboxed") and
    # launchers, unknown apps and the Home Manager sections in the report.
    report-components =
      let
        r =
          fl.reportWithSections
            {
              desktopComponents = "unsandboxed";
              overrides.fake-catalog.permissions = [ "--share=network" ];
              userLaunchers.paths = map toString [
                mixedLauncher
                glueAppLauncher
              ];
            }
            [
              fakePanel
              fakeNotifier
              fakeXdgWin
              fakeCatalog
              calcLauncher
              mixedLauncher
              glueAppLauncher
              stealAction
              excludedLauncher
            ]
            [
              {
                label = "Home Manager user test";
                report = fl.report { } [ pkgs.swayimg ];
              }
            ];
      in
      pkgs.runCommand "flatnix-lib-report-components" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt
        grep -q "^fake-panel-1.0  *passthrough  *desktop-component$" ${entries r}
        grep -q "(UNSANDBOXED desktop component with desktop entries fake-panel.desktop: Wayland layer-shell+window-management" ${entries r}
        # one line per component
        [ "$(grep -c "desktop entries fake-panel.desktop" ${entries r})" = 1 ]
        grep -q "^=== CHECK: Unsandboxed: desktop components ===$" ${entries r}
        grep -q "^    fake-notifier-1.0  *D-Bus session service org.freedesktop.Notifications$" ${entries r}
        grep -q "org.flatnix.fake-xdgwin .*CHECK: unknown app sandboxed with the strict profile (no network, no bus names, no host files): grant permissions with apps.fake-xdgwin.permissions or exclude it$" ${entries r}
        # an apps.* entry acknowledges it
        (! grep "org.flatnix.fake-catalog .*CHECK: unknown app" ${entries r})
        grep -q "org.gnome.Calculator .*method=metainfo .*source=flathub provenance=unknown launcher: Exec starts gnome-calculator" ${entries r}
        grep -q "^    launcher entries glue-launcher.desktop stay UNSANDBOXED (user-launcher): .*Exec: flatnix-test-glue %U; entry of security.flatnix.userLaunchers" ${entries r}
        grep -q "^    CHECK: launcher entries glue-app-launcher.desktop stay UNSANDBOXED (user-launcher): .*by store path (UNSANDBOXED)" ${entries r}
        # left alone on package-level facts (not the configuration's): CHECK
        grep -q "^    CHECK: launcher entries term-launcher.desktop stay UNSANDBOXED (launcher:excluded): .*the same commands as foot-" ${entries r}
        grep -q "^=== Unsandboxed: launcher entries ===$" ${entries r}
        # a launcher entry with commands of its own: the launcher's own unknown app
        grep -q "org.flatnix.notes-launcher .*CHECK: unknown app sandboxed with the strict profile .*apps.notes-launcher.permissions" ${entries r}
        grep -q "^=== Home Manager user test ===$" ${entries r}
        grep -q "org.flatnix.swayimg .*CHECK: unknown app" ${entries r}
        jq -e '[.unsandboxedComponents[].owner] == ["fake-panel-1.0","fake-notifier-1.0"]' ${r}/report.json
        jq -e '[.unsandboxedLaunchers[].reason] == ["user-launcher","user-launcher","launcher:excluded"]' ${r}/report.json
        jq -e '.sections[0].label == "Home Manager user test" and .sections[0].report.packages[0].groups[0].appId == "org.flatnix.swayimg"' ${r}/report.json
        set +x
        touch $out
      '';

    # The default (desktopComponents = "sandboxed"): detected components
    # are sandboxed, and the report names each one, its evidence and how
    # to exempt it; an excluded one is not listed.
    report-components-sandboxed =
      let
        r = fl.report { } [
          fakePanel
          fakeNotifier
        ];
        ex = fl.report { exclude = [ "fake-panel" ]; } [
          fakePanel
          fakeNotifier
        ];
      in
      pkgs.runCommand "flatnix-lib-report-components-sandboxed" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt ${ex}/report.txt
        grep -q "^=== CHECK: Sandboxed: desktop components ===$" ${entries r}
        grep -q '^    fake-panel-1.0  *Wayland layer-shell+window-management .*, exempt: exclude = \[ "fake-panel" \]$' ${entries r}
        grep -q '^    fake-notifier-1.0  *D-Bus session service org.freedesktop.Notifications, exempt: exclude = \[ "fake-notifier" \]$' ${entries r}
        grep -q 'CHECK: desktop component fake-panel-1.0 is SANDBOXED (desktopComponents = sandboxed): .*\. If it is your panel or launcher and you trust it, exclude = \[ "fake-panel" \] runs it unsandboxed' ${entries r}
        (! grep -q "Unsandboxed: desktop components" ${entries r})
        jq -e '.unsandboxedComponents == [] and [.sandboxedComponents[] | [.owner, .pname]] == [["fake-panel-1.0","fake-panel"],["fake-notifier-1.0","fake-notifier"]]' ${r}/report.json
        jq -e '[.packages[] | .decision] == ["wrapped","wrapped"]' ${r}/report.json
        # exempted with `exclude`: unsandboxed, not a component line
        jq -e '[.sandboxedComponents[].owner] == ["fake-notifier-1.0"] and .unsandboxedComponents == []' ${ex}/report.json
        set +x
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
          fakeChromium
          fakeElectronApp
          fakeGecko
        ];
        rUserns = fl.report { overrides.fake-gecko.allowUserNamespaces = true; } [ fakeGecko ];
        # the identity caveat names the grants that reach a service that
        # identifies clients by /.flatpak-info (generic: from the profile)
        rUsernsIdent = fl.report {
          overrides.fake-gecko = {
            allowUserNamespaces = true;
            permissions = [
              "--nosocket=wayland"
              "--socket=pulseaudio"
              "--filesystem=xdg-run/pipewire-0"
            ];
          };
        } [ fakeGecko ];
        # paths under /run or the runtime directory that hold no sound or
        # compositor socket are not named
        rUsernsNoise = fl.report {
          overrides.fake-gecko = {
            allowUserNamespaces = true;
            permissions = [
              "--socket=wayland"
              "--filesystem=/run/udev:ro"
              "--filesystem=xdg-run/speech-dispatcher:ro"
            ];
          };
        } [ fakeGecko ];
        # waylandSecurityContext = "require": the plain compositor socket is
        # never passed, so the wayland socket is not an identity channel
        rUsernsRequire = fl.report {
          options.waylandSecurityContext = "require";
          overrides.fake-gecko.allowUserNamespaces = true;
        } [ fakeGecko ];
      in
      pkgs.runCommand "flatnix-lib-report" { nativeBuildInputs = [ pkgs.jq ]; } ''
        cat ${r}/report.txt
        grep -q "NOTE: possible Flathub match com.visualstudio.code" ${entries r}
        grep -q "CHECK: Chromium's own sandbox is DISABLED (ELECTRON_DISABLE_SANDBOX=1)" ${entries r}
        # a file named chrome-sandbox is no engine (docs/spawn.md 6.5)
        jq -e '.packages[5].chromiumSandbox == ["lib/hostcode/chrome-sandbox"] and .packages[5].groups[0].innerSandbox == null and .packages[5].groups[0].chromiumKind == null' ${r}/report.json
        jq -e '.packages[9].groups[0].innerSandbox == "disabled" and .packages[9].groups[0].chromiumKind == "electron" and (.packages[9].groups[0].engine | test("^Chromium setuid-sandbox host with ELECTRON_DISABLE_SANDBOX in bin/elapp -> .*fake-runtime-99.0.0/libexec/rt/rt [(]another package[)]. Setuid helper .*fake-runtime-99.0.0/libexec/rt/chrome-sandbox"))' ${r}/report.json
        jq -e '.packages[10].groups[0].gecko == true and .packages[10].groups[0].chromiumKind == null' ${r}/report.json
        grep -q "NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay active inside flatnix" ${entries r}
        # no user namespaces without the opt-in, and no CHECK for them
        grep -q "namespaces are unavailable (as on Flathub) unless apps.fake-gecko.allowUserNamespaces is set" ${entries r}
        (! grep -q "CHECK: user namespaces allowed" ${entries r})
        jq -e '[.packages[].groups[] | select(.userNamespaces != null)] == []' ${r}/report.json
        cat ${rUserns}/report.txt
        jq -e '.packages[0].groups[0].gecko == true and .packages[0].groups[0].userNamespaces == true' ${rUserns}/report.json
        grep -q "io.example.Gecko .*CHECK: user namespaces allowed (allowUserNamespaces): more kernel attack surface. Set only for apps that build their own sandbox, e.g. Gecko-based browsers" ${entries rUserns}
        grep -q "NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay active inside flatnix, and with allowUserNamespaces also its chroot" ${entries rUserns}
        jq -e '.packages[0].groups[0].userNamespacesIdentity == ["wayland"]' ${rUserns}/report.json
        grep -q "io.example.Gecko .*CHECK: user namespaces allowed .*hide or forge its /.flatpak-info .*Wayland compositors without the security context), reached through: wayland (only without the security context) (docs/apps.md: Firefox-based browsers)" ${entries rUserns}
        cat ${rUsernsIdent}/report.txt
        jq -e '.packages[0].groups[0].userNamespacesIdentity == ["pulseaudio", "xdg-run/pipewire-0"]' ${rUsernsIdent}/report.json
        grep -q "reached through: pulseaudio xdg-run/pipewire-0 (docs/apps.md" ${entries rUsernsIdent}
        cat ${rUsernsNoise}/report.txt
        jq -e '.packages[0].groups[0].userNamespacesIdentity == ["wayland"]' ${rUsernsNoise}/report.json
        grep -q "reached through: wayland (only without the security context) (docs/apps.md" ${entries rUsernsNoise}
        (! grep -o "reached through: [^(]*" ${entries rUsernsNoise} | grep -q "udev\|speech-dispatcher")
        cat ${rUsernsRequire}/report.txt
        jq -e '.packages[0].groups[0].userNamespaces == true and (.packages[0].groups[0].userNamespacesIdentity // []) == []' ${rUsernsRequire}/report.json
        grep -q "io.example.Gecko .*CHECK: user namespaces allowed (allowUserNamespaces)" ${entries rUsernsRequire}
        (! grep -q "With chroot" ${entries rUsernsRequire})
        jq -e '[.packages[].groups[] | select(.userNamespacesIdentity != null)] == []' ${r}/report.json
        # Chromium-family browsers are not wrapped by default (docs/spawn.md 6.4)
        jq -e '.packages[8].decision == "passthrough" and .packages[8].reason == "chromium-own-sandbox"' ${r}/report.json
        grep -q "CHECK: Chromium-family app NOT sandboxed by flatnix (chromium-own-sandbox)" ${entries r}
        grep -q "CHECK: host-escape grants not applied: org.freedesktop.Flatpak=talk" ${entries r}
        grep -q "CHECK: system component. Its desktop entries io.example.WmSettings.desktop" ${entries r}
        jq -e '[.packages[] | .decision] == ["wrapped","passthrough","not-wrapped","not-wrapped","wrapped","wrapped","wrapped","passthrough","passthrough","wrapped","wrapped"]' ${r}/report.json
        jq -e '.packages[2].reason == "builtin-exclude" and .packages[3].reason == "excluded"' ${r}/report.json
        jq -e '.packages[4].groups[0].appId == "org.flatnix.swayimg"' ${r}/report.json
        grep -q "org.flatnix.swayimg .* CHECK: unknown app sandboxed with the strict profile" ${entries r}
        # Flathub org.gnome.TextEditor has filesystems=host: the "not
        # meaningfully sandboxed" NOTE (as under Flatpak), not the plain
        # broad-grant NOTE (security-tradeoffs.md 6.2); still in the
        # broad-grant listing
        grep -q "org.gnome.TextEditor .*CHECK: not meaningfully sandboxed: host reaches the raw session bus and the compositor, PipeWire and PulseAudio sockets in your runtime directory, even read-only" ${entries r}
        (! grep -q "NOTE: broad Flathub filesystem grant: host" ${entries r})
        grep -q "^=== Broad filesystem grants kept from Flathub ===$" ${entries r}
        jq -e '.packages[0].groups[0].broadGrants == ["host"]' ${r}/report.json
        jq -e '.packages[0].groups[0].hostGrants == ["host"]' ${r}/report.json
        jq -e '.packages[4].groups[0].hostGrants == []' ${r}/report.json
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
