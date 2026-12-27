# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-sockets: the sound, X11 and accessibility sockets with real servers in
# the VM (architecture.md 6.3, 6.9, 6.10; Flatpak's flatpak-run-pulseaudio.c,
# flatpak-run-x11.c and flatpak_run_add_a11y_dbus_args):
#   * PipeWire with pipewire-pulse and WirePlumber run in alice's session, a
#     null sink stands in for a sound card. A wrapped app with
#     sockets=pulseaudio gets the socket at /run/flatpak/pulse/native
#     (PULSE_SERVER, PULSE_CLIENTCONFIG with enable-shm=no): `pactl info`
#     reaches "PulseAudio (on PipeWire)" and `paplay` plays a tone into the
#     null sink; the host sees the stream on that sink, from a client that
#     PipeWire identified as the Flatpak app. It gets no pipewire-0. An app
#     with filesystems=xdg-run/pipewire-0 reaches PipeWire natively
#     (`pw-cli info 0`) and gets no pulse socket. An app with neither (the
#     strict profile) sees no pulse or pipewire socket and reaches neither
#     server, even when it names the host path itself.
#   * audio is not isolated (docs/security-tradeoffs 6.7): an app whose
#     Flathub-style profile (an entry of the test's database) declares
#     sockets=pulseaudio records from a virtual source standing in for a
#     microphone, without any dialog, and lists another app's stream. The
#     same profile with --nosocket=pulseaudio in apps.<name>.permissions
#     has no socket and reaches no server. The sound card's device nodes
#     (snd-dummy) come with the socket, as under Flatpak: the first app sees
#     /dev/snd and opens the card's control device (the user's access stands
#     in for a desktop seat's ACL), bypassing the sound server; the second
#     has no /dev/snd.
#   * X11 under a standalone Xwayland (:5, cookie authentication enforced:
#     the host itself fails without the cookie). The host's Xauthority holds
#     cookies for :5, :6, another host's :5 and a TCP :5. An app with
#     sockets=x11 (and a Wayland socket present) gets DISPLAY=:5,
#     XAUTHORITY=/run/flatpak/Xauthority with exactly the :5 cookie,
#     /tmp/.X11-unix with only X5, and xdpyinfo works without a network. With
#     only the other cookies on the host, the filtered file is empty and
#     xdpyinfo fails. The host file is found as libXau finds it: with
#     XAUTHORITY unset ~/.Xauthority is filtered, with XAUTHORITY set but
#     empty no file is (and no cookie reaches the sandbox, as for a host
#     client). fallback-x11 (strict profile): no X11 at all while the
#     Wayland socket exists; with WAYLAND_DISPLAY naming no socket it gets
#     X11 exactly as sockets=x11 does.
#   * a11y bus (at-spi2-core): every app gets the proxy socket at
#     /run/flatpak/at-spi-bus (AT_SPI_BUS_ADDRESS), not the host's
#     $XDG_RUNTIME_DIR/at-spi. The proxy's a11y argv is exactly Flatpak's
#     fixed rule set, also for an app with session-bus talk/own grants;
#     inside, the registry's GetRegisteredEvents works while Introspect and
#     Ping on the same peer, a host name on the a11y bus (by well-known and
#     unique name) and RequestName are refused; the host reaches all of
#     them. With options.a11yBus = false there is no a11y socket.
#   * session bus, names on a desktop shell's connection (architecture.md
#     6.7, SHARED_CONNECTIONS): a host helper (sharedconn.py) owns
#     org.gnome.Shell, org.gnome.Mutter.RemoteDesktop,
#     org.gnome.Mutter.IdleMonitor, org.kde.plasmashell and
#     org.freedesktop.Notifications on one connection. An app with talk to
#     IdleMonitor and Notifications gets `see` plus call rules on their
#     objects: inside, GetIdletime and GetCapabilities work, while calls
#     on the connection's other objects are refused by the granted names
#     and by the unique name; the host reaches all of them.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;
  py = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);
  typelibs = lib.concatStringsSep ":" [
    "${lib.getLib pkgs.glib}/lib/girepository-1.0"
    "${lib.getLib pkgs.gobject-introspection}/lib/girepository-1.0"
  ];
  toolPath = lib.makeBinPath [
    pkgs.bash
    pkgs.coreutils
    pkgs.pulseaudio
    pkgs.pipewire
    pkgs.xdpyinfo
    pkgs.xauth
    (lib.getBin pkgs.glib)
  ];

  # A GUI app whose one bin/ entry runs its arguments as a command, with
  # pactl/paplay, pw-cli, xdpyinfo, xauth and the a11y checker on PATH.
  # Built once per pname, so each copy gets its own profile.
  mkAvApp =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/libexec $out/share/applications $out/share/${pname}
      cat > $out/libexec/a11ycheck <<EOF
      #!${pkgs.bash}/bin/bash
      export GI_TYPELIB_PATH=${typelibs}
      exec ${py}/bin/python3 -I ${./a11ycheck.py} "\$@"
      EOF
      cat > $out/libexec/pulseprobe <<EOF
      #!${pkgs.bash}/bin/bash
      exec ${pkgs.python3}/bin/python3 -I ${./pulseprobe.py} "\$@"
      EOF
      cat > $out/bin/${pname} <<EOF
      #!${pkgs.bash}/bin/bash
      export PATH=$out/libexec:${toolPath}
      exec "\$@"
      EOF
      chmod 0755 $out/bin/${pname} $out/libexec/a11ycheck $out/libexec/pulseprobe
      # 8 s of a 440 Hz tone, 48 kHz stereo s16le
      ${pkgs.python3}/bin/python3 -I -c '
      import math, struct, sys, wave
      w = wave.open(sys.argv[1], "wb")
      w.setnchannels(2); w.setsampwidth(2); w.setframerate(48000)
      s = [int(8000 * math.sin(2 * math.pi * 440 * i / 48000)) for i in range(48000)]
      w.writeframes(b"".join(struct.pack("<hh", v, v) for v in s) * 8)
      w.close()
      ' $out/share/${pname}/tone.wav
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Icon=utilities-terminal
      Terminal=false
      Categories=AudioVideo;
      EOF
    '';

  apps = {
    pulse = mkAvApp "flatnix-vmtest-pulse";
    pw = mkAvApp "flatnix-vmtest-pw";
    x11 = mkAvApp "flatnix-vmtest-x11";
    plain = mkAvApp "flatnix-vmtest-plain";
    a11y = mkAvApp "flatnix-vmtest-a11y";
    shared = mkAvApp "flatnix-vmtest-shared";
    # allowUserNamespaces with the PulseAudio socket, with and without
    # devices=all (pipewire-pulse's identity check, below)
    pulse-ns-all = mkAvApp "flatnix-vmtest-pulse-ns-all";
    pulse-ns-dri = mkAvApp "flatnix-vmtest-pulse-ns-dri";
    # the PulseAudio socket from a Flathub-style profile, and the same
    # profile with the socket removed in apps.<name>.permissions
    pulse-db = mkAvApp "flatnix-vmtest-pulse-db";
    pulse-nosock = mkAvApp "flatnix-vmtest-pulse-nosock";
    # apps.<name>.audio = "playback-only" (docs/configuration.md, "Audio:
    # playback only")
    pulse-play = mkAvApp "flatnix-vmtest-pulse-play";
  };
  # Flathub-style profiles that declare sockets=pulseaudio, as most media
  # apps on Flathub do, as entries of the test's database (so that the
  # test does not follow Flathub's data)
  pulseDbIds = {
    pulse-db = "io.example.PulseGranted";
    pulse-nosock = "io.example.PulseRevoked";
  };
  pulseDbEntry = {
    arches = [
      "x86_64"
      "aarch64"
    ];
    context = {
      devices = [ "dri" ];
      # a grant the strict profile lacks, so that the --nosocket app shows
      # that its database profile applies, not the strict fallback
      filesystems = [ "xdg-music:ro" ];
      shared = [ "ipc" ];
      sockets = [
        "wayland"
        "fallback-x11"
        "pulseaudio"
      ];
    };
  };
  # a Flathub-style profile with every way to the sound card a Flathub
  # entry can declare: the socket, devices=all and PipeWire's own socket
  pulsePlayId = "io.example.PulsePlayback";
  pulsePlayEntry = lib.recursiveUpdate pulseDbEntry {
    context = {
      devices = [ "all" ];
      filesystems = [
        "xdg-music:ro"
        "xdg-run/pipewire-0"
      ];
    };
  };
  testDb = common.mkTestDb "flatnix-vmtest-db-pulse" (
    lib.mapAttrs' (_: id: lib.nameValuePair id pulseDbEntry) pulseDbIds
    // {
      ${pulsePlayId} = pulsePlayEntry;
    }
  );
in
{
  name = "flatnix-sockets";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        database = testDb;
        apps = {
          flatnix-vmtest-pulse.permissions = [ "--socket=pulseaudio" ];
          flatnix-vmtest-pulse-db.appId = pulseDbIds.pulse-db;
          # docs/security-tradeoffs 6.7: the recommended way to take sound
          # and the microphone from an app that needs neither
          flatnix-vmtest-pulse-nosock = {
            appId = pulseDbIds.pulse-nosock;
            permissions = [ "--nosocket=pulseaudio" ];
          };
          flatnix-vmtest-pulse-play = {
            appId = pulsePlayId;
            audio = "playback-only";
          };
          flatnix-vmtest-pw.permissions = [ "--filesystem=xdg-run/pipewire-0" ];
          # raw X11 next to Wayland needs the per-app policy key: under the
          # default x11 = "wayland-preferred" the grant becomes fallback-x11
          # (vm-x11-policy)
          flatnix-vmtest-x11 = {
            permissions = [ "--socket=x11" ];
            x11 = "flatpak";
          };
          flatnix-vmtest-pulse-ns-all = {
            allowUserNamespaces = true;
            permissions = [
              "--socket=pulseaudio"
              "--device=all"
            ];
          };
          flatnix-vmtest-pulse-ns-dri = {
            allowUserNamespaces = true;
            permissions = [
              "--socket=pulseaudio"
              "--device=dri"
            ];
          };
          flatnix-vmtest-a11y.permissions = [
            "--talk-name=org.flatnix.A11ySecret"
            "--own-name=org.flatnix.A11yOwn"
          ];
          flatnix-vmtest-shared.permissions = [
            "--talk-name=org.gnome.Mutter.IdleMonitor"
            "--talk-name=org.freedesktop.Notifications"
          ];
        };
      };
      environment.systemPackages = lib.attrValues apps;
      # a sound card without hardware: /dev/snd for the device checks (6.7)
      boot.kernelModules = [ "snd-dummy" ];

      services.pipewire = {
        enable = true;
        pulse.enable = true;
      };
      services.gnome.at-spi2-core.enable = true;
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      import time

      SW = "/run/current-system/sw/bin"
      PACTL = "${pkgs.pulseaudio}/bin/pactl"
      PAPLAY = "${pkgs.pulseaudio}/bin/paplay"
      PW_DUMP = "${pkgs.pipewire}/bin/pw-dump"
      XWAYLAND = "${pkgs.xwayland}/bin/Xwayland"
      XAUTH = "${pkgs.xauth}/bin/xauth"
      XDPYINFO = "${pkgs.xdpyinfo}/bin/xdpyinfo"
      A11Y_HOST = "${apps.a11y}/libexec/a11ycheck"
      SHARED_HOST = "env GI_TYPELIB_PATH=${typelibs} ${py}/bin/python3 -I ${./sharedconn.py}"
      TONE = "${apps.pulse}/share/flatnix-vmtest-pulse/tone.wav"
      # the same tone in the playback-only app's own package (its sandbox sees
      # only its closure)
      PLAY_TONE = "${apps.pulse-play}/share/flatnix-vmtest-pulse-play/tone.wav"
      SINK = "vmtest_null"
      MIC = "vmtest_mic"


      def av(app: str) -> str:
          return f"{SW}/flatnix-vmtest-{app}"


      def inside(app: str, script: str, env: str = "") -> tuple[int, str]:
          """Run a bash script in app's sandbox; (status, stdout + launcher stderr)."""
          err = f"/tmp/av-{app}.err"
          status, out = machine.execute(  # noqa: F821
              as_alice(f"{env} {av(app)} bash -c {shlex.quote(script)} 2>{err}")
          )
          err_text = machine.execute(f"cat {err}")[1]  # noqa: F821
          return status, out + "\n--- stderr ---\n" + err_text


      def inside_ok(app: str, script: str, env: str = "") -> str:
          status, out = inside(app, script, env)
          check(status == 0, f"{app}: `{script}` exited {status}:\n{out[-4000:]}")
          return out


      def kv(out: str) -> dict[str, str]:
          """KEY=value lines of a script's output."""
          return dict(
              line.split("=", 1) for line in out.splitlines() if re.fullmatch(r"[A-Z_0-9]+=.*", line)
          )


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          prof = {
              a: read_json(wrapper_script(av(a))[1])
              for a in ("pulse", "pw", "x11", "plain", "a11y", "pulse-ns-all", "pulse-ns-dri", "pulse-db", "pulse-nosock",
                        "pulse-play")
          }
          for a, p in prof.items():
              machine.log(f"{a}: {p['appId']} sockets={p['permissions']['context'].get('sockets')} "  # noqa: F821
                          f"filesystems={p['permissions']['context'].get('filesystems')}")
          sockets = {a: set(p["permissions"]["context"].get("sockets", [])) for a, p in prof.items()}
          check("pulseaudio" in sockets["pulse"], f"pulse profile: {sockets['pulse']}")
          check("pulseaudio" not in sockets["plain"] | sockets["pw"], "plain/pw profile has pulseaudio")
          check(
              "xdg-run/pipewire-0" in prof["pw"]["permissions"]["context"].get("filesystems", []),
              "pw profile lacks xdg-run/pipewire-0",
          )
          check(sockets["plain"] == {"wayland", "fallback-x11"}, f"plain sockets {sockets['plain']}")
          check("x11" in sockets["x11"], f"x11 sockets {sockets['x11']}")
          # X11 must work through the bound socket, not the abstract one or TCP
          for a in ("x11", "plain"):
              shared = prof[a]["permissions"]["context"].get("shared", [])
              check("network" not in shared, f"{a} profile shares the network: {shared}")

          # ------------------------------------------------------------ sound
          with subtest("host: PipeWire with pipewire-pulse and a null sink"):
              machine.wait_until_succeeds(as_alice(f"{PACTL} info"), timeout=90)  # noqa: F821
              info = alice(f"{PACTL} info")
              check("on PipeWire" in info, f"pulse server is not pipewire-pulse:\n{info}")
              alice(f"{PACTL} load-module module-null-sink sink_name={SINK}")
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(f"{PACTL} list short sinks | grep -q {SINK}"), timeout=30
              )
              sh(f"test -S {RUNTIME}/pulse/native && test -S {RUNTIME}/pipewire-0")
              # the positive control of the "no sound permission" subtest's
              # pipewire-0-manager check: the host has the socket
              sh(f"test -S {RUNTIME}/pipewire-0-manager")
              # a virtual source stands in for a microphone (PipeWire's
              # recipe for a virtual microphone)
              alice(
                  f"{PACTL} load-module module-null-sink media.class=Audio/Source/Virtual "
                  f"sink_name={MIC} channel_map=front-left,front-right"
              )
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(f"{PACTL} list short sources | grep -qw {MIC}"), timeout=30
              )
              # snd-dummy's card. On a desktop, logind's seat ACL lets the
              # user open /dev/snd/*; alice has no seat, so the same ACL is
              # set on the control device by hand (only there, so that
              # PipeWire still cannot open the card's PCMs)
              machine.wait_until_succeeds("test -c /dev/snd/controlC0", timeout=30)  # noqa: F821
              sh(f"setfacl -m u:{CFG['user']}:rw /dev/snd/controlC0")

          with subtest("sockets=pulseaudio: a client.conf cannot name another socket"):
              # an app that may write ~/.config/pulse points default-server
              # at the session bus: the launcher binds the sound server's
              # socket anyway (docs/security-tradeoffs.md 6.9)
              conf = f"{HOME}/.config/pulse/client.conf"
              alice(f"mkdir -p {HOME}/.config/pulse && echo 'default-server = unix:{RUNTIME}/bus' > {conf}")
              try:
                  out = inside_ok("pulse", "pactl info")
                  check("on PipeWire" in out, f"client.conf redirected the pulse socket:\n{out}")
              finally:
                  alice(f"rm -f {conf}")

          with subtest("sockets=pulseaudio: pactl info and paplay into the null sink"):
              out = inside_ok(
                  "pulse",
                  'echo "PULSE_SERVER=$PULSE_SERVER"; echo "PULSE_CLIENTCONFIG=$PULSE_CLIENTCONFIG"; '
                  'echo "CONFIG=$(cat "$PULSE_CLIENTCONFIG")"; '
                  'test -S /run/flatpak/pulse/native && echo FP_SOCKET=yes; '
                  'test -S "$XDG_RUNTIME_DIR/pulse/native" && echo RT_SOCKET=yes; '
                  'test -e "$XDG_RUNTIME_DIR/pipewire-0" && echo PW0=yes; '
                  "pactl info",
              )
              v = kv(out)
              check(v.get("PULSE_SERVER") == "unix:/run/flatpak/pulse/native", f"PULSE_SERVER:\n{out}")
              check(v.get("PULSE_CLIENTCONFIG") == "/run/flatpak/pulse/config", f"PULSE_CLIENTCONFIG:\n{out}")
              check(v.get("CONFIG") == "enable-shm=no", f"client config:\n{out}")
              check(v.get("FP_SOCKET") == "yes" and v.get("RT_SOCKET") == "yes", f"pulse socket:\n{out}")
              check("PW0" not in v, f"sockets=pulseaudio also exposes pipewire-0:\n{out}")
              check("on PipeWire" in out, f"pactl info inside did not reach the server:\n{out}")

              machine.succeed(  # noqa: F821
                  as_alice(
                      f"(date +%s.%N; {av('pulse')} paplay -d {SINK} {TONE}; echo $? >/tmp/av-paplay.rc; date +%s.%N) "
                      ">/tmp/av-paplay.log 2>&1 &"
                  )
              )
              sink_index = next(
                  s["index"] for s in json.loads(alice(f"{PACTL} -f json list sinks")) if s["name"] == SINK
              )

              def stream() -> dict[str, Any] | None:
                  for si in json.loads(alice(f"{PACTL} -f json list sink-inputs")):
                      if si.get("properties", {}).get("application.name") == "paplay":
                          return si
                  return None

              # The sink-input appears before PipeWire links it to a sink
              # (sink 0xFFFFFFFF until then): wait for the link, not only for
              # the stream. The tone is 8 s, so paplay ending first is a failure.
              UNLINKED = 0xFFFFFFFF
              si = None
              linked = False
              deadline = time.monotonic() + 30
              while time.monotonic() < deadline:
                  si = stream()
                  if si is not None and si.get("sink") != UNLINKED:
                      linked = True
                      break
                  if machine.execute("test -s /tmp/av-paplay.rc")[0] == 0:  # noqa: F821
                      break
                  time.sleep(0.2)  # sleep-ok: the poll interval (until the stream is linked)
              if not linked:
                  diag = machine.execute(  # noqa: F821
                      f"cat /tmp/av-paplay.rc /tmp/av-paplay.log; {CFG['asAlice']} '{PACTL} list sink-inputs'"
                  )[1]
                  exited = machine.execute("test -s /tmp/av-paplay.rc")[0] == 0  # noqa: F821
                  what = "exited before its stream was linked" if exited else "had no linked stream after 30 s"
                  raise AssertionError(f"paplay {what} (last sink-input: {si}):\n{diag}")
              assert si is not None
              props = si["properties"]
              machine.log(f"sandboxed sink-input: sink={si['sink']} props={json.dumps(props, sort_keys=True)}")  # noqa: F821
              check(si["sink"] == sink_index, f"stream plays to sink {si['sink']}, not {SINK} ({sink_index})")
              # pipewire-pulse identifies Flatpak clients by the peer's
              # /proc/<pid>/root/.flatpak-info (pw_check_flatpak)
              check(props.get("pipewire.client.access") == "flatpak", f"PipeWire did not see a Flatpak client: {props}")
              check(
                  props.get("pipewire.access.portal.app_id") == prof["pulse"]["appId"],
                  f"PipeWire's app ID for the stream: {props.get('pipewire.access.portal.app_id')}",
              )
              check(
                  re.fullmatch(r"[0-9]+", props.get("pipewire.access.portal.instance_id", "")) is not None,
                  f"instance id {props.get('pipewire.access.portal.instance_id')}",
              )
              machine.wait_until_succeeds("test -s /tmp/av-paplay.rc", timeout=60)  # noqa: F821
              rc = sh("cat /tmp/av-paplay.rc").strip()
              check(rc == "0", f"paplay exited {rc}:\n{sh('cat /tmp/av-paplay.log')}")

          with subtest("filesystems=xdg-run/pipewire-0: native PipeWire, no pulse"):
              out = inside_ok(
                  "pw",
                  'test -S "$XDG_RUNTIME_DIR/pipewire-0" && echo PW0=yes; '
                  'test -e "$XDG_RUNTIME_DIR/pulse" && echo RT_PULSE=yes; '
                  'test -e /run/flatpak/pulse && echo FP_PULSE=yes; '
                  "timeout 20 pw-cli info 0",
              )
              v = kv(out)
              check(v.get("PW0") == "yes", f"no pipewire-0 inside:\n{out}")
              check("RT_PULSE" not in v and "FP_PULSE" not in v, f"pipewire-0 grant exposes pulse:\n{out}")
              check("PipeWire:Interface:Core" in out, f"pw-cli info 0 failed:\n{out}")

          with subtest("no sound permission: neither server is reachable"):
              status, out = inside(
                  "plain",
                  'echo "PULSE_SERVER=''${PULSE_SERVER-unset}"; '
                  'for p in "$XDG_RUNTIME_DIR/pulse" /run/flatpak/pulse "$XDG_RUNTIME_DIR/pipewire-0" '
                  '"$XDG_RUNTIME_DIR/pipewire-0-manager"; do test -e "$p" && echo "VISIBLE=$p"; done; '
                  "timeout 20 pactl info; echo PACTL_RC=$?; "
                  'PULSE_SERVER=unix:$XDG_RUNTIME_DIR/pulse/native timeout 20 pactl info; echo PACTL_HOST_RC=$?; '
                  "timeout 20 pw-cli info 0; echo PW_RC=$?",
              )
              check(status == 0, f"plain app failed to run ({status}):\n{out}")
              v = kv(out)
              check(v.get("PULSE_SERVER") == "unset", f"PULSE_SERVER inside:\n{out}")
              check("VISIBLE" not in v, f"sound socket visible without permission:\n{out}")
              # pw-cli's exit status does not reflect a failed connection
              for k in ("PACTL_RC", "PACTL_HOST_RC"):
                  check(v.get(k) not in (None, "0"), f"{k}={v.get(k)}: server reachable without permission:\n{out}")
              check("on PipeWire" not in out and "PipeWire:Interface:Core" not in out, f"reached a server:\n{out}")

          # docs/security-tradeoffs 6.7: audio is not isolated. An app
          # whose Flathub-style profile declares sockets=pulseaudio gets the
          # socket, records from a source (the virtual microphone) without
          # any dialog and sees another app's stream; --nosocket=pulseaudio
          # in apps.<name>.permissions takes the socket away again.
          with subtest("Flathub-style sockets=pulseaudio: recording and other apps' streams; --nosocket removes it"):
              for a, want in (("pulse-db", "${pulseDbIds.pulse-db}"), ("pulse-nosock", "${pulseDbIds.pulse-nosock}")):
                  check(prof[a]["appId"] == want, f"{a}: app ID {prof[a]['appId']}, not the database entry {want}")
                  # xdg-music is not in the strict profile: the database
                  # entry applies, not the strict fallback
                  fs = prof[a]["permissions"]["context"].get("filesystems", [])
                  check(any(f.startswith("xdg-music") for f in fs), f"{a}: not the database profile: {fs}")
              check("pulseaudio" in sockets["pulse-db"], f"pulse-db sockets {sockets['pulse-db']}")
              check("pulseaudio" not in sockets["pulse-nosock"], f"pulse-nosock sockets {sockets['pulse-nosock']}")
              check("wayland" in sockets["pulse-nosock"], f"pulse-nosock lost other sockets: {sockets['pulse-nosock']}")

              # another app's stream: a host player on the null sink
              HOST_PLAYER = "vmtest-host-player"
              machine.succeed(  # noqa: F821
                  as_alice(
                      # silence from /dev/zero: plays until killed below
                      f"({PAPLAY} --raw --client-name={HOST_PLAYER} -d {SINK} /dev/zero "
                      ">/tmp/av-host-paplay.log 2>&1 &)"
                  )
              )
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(f"{PACTL} list sink-inputs | grep -q {HOST_PLAYER}"), timeout=30
              )
              status, out = inside(
                  "pulse-db",
                  'test -S /run/flatpak/pulse/native && echo FP_SOCKET=yes; '
                  # the card's nodes, past the sound server
                  "test -c /dev/snd/controlC0 && test -c /dev/snd/pcmC0D0c && echo SND_NODES=yes; "
                  "(exec 3<>/dev/snd/controlC0) && echo SND_CTL=open; "
                  f"timeout 3 parec -d {MIC} >\"$XDG_RUNTIME_DIR/rec.raw\"; "
                  'echo REC_BYTES=$(stat -c %s "$XDG_RUNTIME_DIR/rec.raw"); '
                  # no grep in the sandbox: the listing is checked below
                  "timeout 20 pactl list sink-inputs; echo LIST_RC=$?",
              )
              sh(f"pkill -f '[p]aplay --raw --client-name={HOST_PLAYER} ' || true")
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(no_match(f"{PACTL} list sink-inputs", HOST_PLAYER)), timeout=30
              )
              check(status == 0, f"pulse-db failed to run ({status}):\n{out}")
              v = kv(out)
              check(v.get("FP_SOCKET") == "yes", f"pulse-db has no PulseAudio socket:\n{out}")
              check(v.get("SND_NODES") == "yes", f"pulse-db has no /dev/snd:\n{out}")
              check(v.get("SND_CTL") == "open", f"pulse-db cannot open the sound card's control device:\n{out}")
              check(int(v.get("REC_BYTES") or 0) > 0, f"pulse-db recorded nothing from the virtual microphone:\n{out}")
              check(v.get("LIST_RC") == "0" and HOST_PLAYER in out.split("--- stderr ---")[0],
                    f"pulse-db does not see the host player's stream:\n{out}")

              status, out = inside(
                  "pulse-nosock",
                  'echo "PULSE_SERVER=''${PULSE_SERVER-unset}"; '
                  'for p in "$XDG_RUNTIME_DIR/pulse" /run/flatpak/pulse /dev/snd; do test -e "$p" && echo "VISIBLE=$p"; done; '
                  "timeout 20 pactl info; echo PACTL_RC=$?; "
                  'PULSE_SERVER=unix:$XDG_RUNTIME_DIR/pulse/native timeout 20 pactl info; echo PACTL_HOST_RC=$?; '
                  f"timeout 5 parec -d {MIC} >/dev/null; echo PAREC_RC=$?",
              )
              check(status == 0, f"pulse-nosock failed to run ({status}):\n{out}")
              v = kv(out)
              check(v.get("PULSE_SERVER") == "unset", f"PULSE_SERVER inside pulse-nosock:\n{out}")
              check("VISIBLE" not in v, f"PulseAudio socket or /dev/snd visible after --nosocket:\n{out}")
              for k in ("PACTL_RC", "PACTL_HOST_RC", "PAREC_RC"):
                  check(v.get(k) not in (None, "0"), f"{k}={v.get(k)}: server reachable after --nosocket:\n{out}")
              check("on PipeWire" not in out, f"pulse-nosock reached the server:\n{out}")

          # docs/configuration.md, "Audio: playback only"; security-tradeoffs
          # 6.7: an app with audio = "playback-only" gets the socket of the
          # playback-only server (a second pipewire-pulse) in place of the
          # session's. It plays into the null sink; it cannot record from the
          # virtual microphone or the sink's monitor, also when it claims to be
          # a sound manager or unrestricted; it cannot mute or change the
          # volume of the sink, mute or end another app's stream, or load a
          # module; it does not see the microphone; it has no /dev/snd under
          # devices=all and no pipewire-0. An app with the full socket
          # (pulse-db, the subtest above; and here) still records and ends
          # another app's stream: without the option nothing changes.
          with subtest("audio = playback-only: plays; no recording, no control, no /dev/snd"):
              pp = prof["pulse-play"]
              check(pp["appId"] == "${pulsePlayId}", f"pulse-play: app ID {pp['appId']}")
              check(pp["options"].get("audio") == "playback-only", f"pulse-play options: {pp['options']}")
              for a in ("pulse", "pulse-db", "pw", "plain"):
                  check("audio" not in prof[a]["options"], f"{a}: options.audio without the option")
              pctx = pp["permissions"]["context"]
              check("pulseaudio" in pctx.get("sockets", []), f"pulse-play sockets {pctx.get('sockets')}")
              check("all" in pctx.get("devices", []), f"pulse-play devices {pctx.get('devices')}")
              check("!xdg-run/pipewire-0" in pctx.get("filesystems", []),
                    f"pulse-play: pipewire-0 not withheld: {pctx.get('filesystems')}")
              PLAY_SOCK = f"{RUNTIME}/flatnix-pulse-playback/native"
              machine.wait_until_succeeds(f"test -S {PLAY_SOCK}", timeout=60)  # noqa: F821

              HOST_PLAYER = "vmtest-host-player2"

              def host_player() -> dict[str, Any] | None:
                  for si in json.loads(alice(f"{PACTL} -f json list sink-inputs")):
                      if si.get("properties", {}).get("application.name") == HOST_PLAYER:
                          return si
                  return None

              def start_host_player() -> dict[str, Any]:
                  machine.succeed(  # noqa: F821
                      as_alice(
                          f"({PAPLAY} --raw --client-name={HOST_PLAYER} -d {SINK} /dev/zero "
                          ">/tmp/av-host-paplay2.log 2>&1 &)"
                      )
                  )
                  machine.wait_until_succeeds(  # noqa: F821
                      as_alice(f"{PACTL} list sink-inputs | grep -q {HOST_PLAYER}"), timeout=30
                  )
                  si = host_player()
                  assert si is not None
                  return si

              def sink_muted() -> bool:
                  return next(s for s in json.loads(alice(f"{PACTL} -f json list sinks")) if s["name"] == SINK)["mute"]

              si = start_host_player()
              hidx = si["index"]
              # a second output, to move the host player's stream to
              OTHER_SINK = "vmtest_other"
              other_module = alice(
                  f"{PACTL} load-module module-null-sink sink_name={OTHER_SINK} "
                  f"sink_properties=device.description={OTHER_SINK}"
              ).strip()
              machine.wait_until_succeeds(as_alice(f"{PACTL} list short sinks | grep -q {OTHER_SINK}"), timeout=30)  # noqa: F821
              claim = (
                  "PULSE_PROP='media.category=Manager pipewire.client.access=unrestricted "
                  "pipewire.access=unrestricted pipewire.sec.flatpak=true flatnix.audio=full'"
              )
              status, out = inside(
                  "pulse-play",
                  'echo "PULSE_SERVER=$PULSE_SERVER"; '
                  'test -S /run/flatpak/pulse/native && echo FP_SOCKET=yes; '
                  'test -e "$XDG_RUNTIME_DIR/pipewire-0" && echo PW0=yes; '
                  'test -d /dev/dri -o -e /dev/null && echo DEV=yes; '
                  'for f in /dev/snd/*; do test -e "$f" && echo "SND=$f"; done; '
                  "timeout 20 pactl info >/dev/null; echo INFO_RC=$?; "
                  f"timeout 5 parec -d {MIC} >\"$XDG_RUNTIME_DIR/rec.raw\"; echo REC_RC=$?; "
                  'echo REC_BYTES=$(stat -c %s "$XDG_RUNTIME_DIR/rec.raw"); '
                  f"timeout 5 parec -d {SINK}.monitor >\"$XDG_RUNTIME_DIR/mon.raw\"; echo MON_RC=$?; "
                  'echo MON_BYTES=$(stat -c %s "$XDG_RUNTIME_DIR/mon.raw"); '
                  f"{claim} timeout 5 parec -d {MIC} >\"$XDG_RUNTIME_DIR/claim.raw\"; echo CLAIM_REC_RC=$?; "
                  'echo CLAIM_REC_BYTES=$(stat -c %s "$XDG_RUNTIME_DIR/claim.raw"); '
                  f"timeout 20 pactl set-sink-volume {SINK} 10%; echo VOL_RC=$?; "
                  f"timeout 20 pactl set-sink-mute {SINK} 1; echo MUTE_RC=$?; "
                  f"{claim} timeout 20 pactl set-sink-mute {SINK} 1; echo CLAIM_MUTE_RC=$?; "
                  f"timeout 20 pactl set-sink-input-mute {hidx} 1; echo SIMUTE_RC=$?; "
                  f"timeout 20 pactl set-sink-input-volume {hidx} 10%; echo SIVOL_RC=$?; "
                  f"timeout 20 pactl move-sink-input {hidx} {OTHER_SINK}; echo MOVE_RC=$?; "
                  "timeout 20 pactl load-module module-null-sink sink_name=vmtest_evil; echo LOAD_RC=$?; "
                  'echo "SOURCES=$(timeout 20 pactl list short sources | tr "\\n\\t" "  ")"',
              )
              machine.log(f"pulse-play:\n{out}")  # noqa: F821
              check(status == 0, f"pulse-play failed to run ({status}):\n{out}")
              v = kv(out)
              check(v.get("PULSE_SERVER") == "unix:/run/flatpak/pulse/native", f"PULSE_SERVER:\n{out}")
              check(v.get("FP_SOCKET") == "yes" and v.get("INFO_RC") == "0", f"no playback-only server:\n{out}")
              check("PW0" not in v, f"pulse-play has pipewire-0:\n{out}")
              check(v.get("DEV") == "yes" and "SND" not in v, f"pulse-play has /dev/snd under devices=all:\n{out}")
              for k in ("REC", "MON", "CLAIM_REC"):
                  check(v.get(f"{k}_RC") not in (None, "0") and int(v.get(f"{k}_BYTES") or 0) == 0,
                        f"pulse-play recorded ({k}):\n{out}")
              for k in ("VOL_RC", "MUTE_RC", "CLAIM_MUTE_RC", "SIMUTE_RC", "SIVOL_RC", "MOVE_RC", "LOAD_RC"):
                  check(v.get(k) not in (None, "0"), f"{k}={v.get(k)}: refused operation succeeded:\n{out}")
              check(MIC not in v.get("SOURCES", ""), f"pulse-play sees the microphone: {v.get('SOURCES')}")
              # pactl has no verb for these: ending another app's stream and
              # changing the default output, with every claim of more access
              status, out = inside("pulse-play", f"pulseprobe control vmtest-control {SINK} {hidx}")
              machine.log(f"pulse-play control:\n{out}")  # noqa: F821
              probe = json.loads(next(ln[6:] for ln in out.splitlines() if ln.startswith("PROBE ")))
              check(probe.get("client_name") == "ok", f"pulse-play control probe did not connect: {probe}")
              # pipewire-pulse acknowledges KILL_SINK_INPUT before PipeWire
              # decides; whether the stream survived is checked below
              check(probe.get("set_default_sink") != "ok", f"pulse-play changed the default output: {probe}")
              # what the server did, seen from the session's server
              time.sleep(2)  # sleep-ok: kill and mute act asynchronously
              check(not sink_muted(), "pulse-play muted the sink")
              after = host_player()
              check(after is not None, "pulse-play ended the host player's stream")
              assert after is not None
              check(not after["mute"], "pulse-play muted the host player's stream")
              check(after["volume"] == si["volume"], f"pulse-play changed the host player's volume: {after['volume']}")
              check(after["sink"] == si["sink"], "pulse-play moved the host player's stream")
              alice(f"{PACTL} unload-module {other_module}")
              check(not any(s["name"] == "vmtest_evil" for s in json.loads(alice(f"{PACTL} -f json list sinks"))),
                    "pulse-play loaded a module")

              # the server alone chooses its PipeWire connection: a client
              # that names a socket of its own in its properties gets the
              # restricted client on pipewire-0, with WirePlumber's
              # flatnix-playback-only permissions
              rname = "flatnix-probe-remote"
              rsock = f"{HOME}/.var/app/${pulsePlayId}/pw-remote"
              rout = "/tmp/pp-remote.out"
              sh(f"rm -f {rout} {rout}.rc")
              machine.succeed(  # noqa: F821
                  as_alice(
                      f"({av('pulse-play')} pulseprobe remote {rname} {rsock} 120 >{rout} 2>&1; "
                      f"echo $? >{rout}.rc) >/dev/null 2>&1 &"
                  )
              )
              machine.wait_until_succeeds(f"grep -q '^PROBE ' {rout} || test -s {rout}.rc", timeout=90)  # noqa: F821
              text = sh(f"cat {rout}")
              machine.log(f"pulse-play remote:\n{text}")  # noqa: F821
              line = next((ln for ln in text.splitlines() if ln.startswith("PROBE ")), None)
              check(line is not None, f"pulse-play remote: no report from the probe:\n{text}")
              assert line is not None
              res = json.loads(line[len("PROBE ") :])
              check(res.get("connections") == 0,
                    f"the playback-only server connected to a socket the client named: {res}")
              check(res.get("stage") == "done" and res.get("client_name") == "ok", f"pulse-play remote probe: {res}")
              rprops: dict[str, Any] = {}
              for _ in range(15):
                  for o in json.loads(alice(PW_DUMP)):
                      p = ((o.get("info") or {}).get("props") or {})
                      if o.get("type") == "PipeWire:Interface:Client" and p.get("application.name") == rname:
                          rprops = p
                  if "pipewire.access.effective" in rprops:
                      break
                  time.sleep(1)  # sleep-ok: the poll interval (until WirePlumber sets the access)
              machine.log(f"pulse-play remote client: {json.dumps(rprops, sort_keys=True)}")  # noqa: F821
              check(rprops.get("pipewire.client.access") == "restricted"
                    and rprops.get("flatnix.audio") == "playback-only"
                    and rprops.get("pipewire.access.effective") == "flatnix-playback-only"
                    and rprops.get("pipewire.sec.socket") == "pipewire-0",
                    f"pulse-play remote: not the restricted playback-only client: {rprops}")
              sh(f"pkill -f '[p]ulseprobe.py remote {rname} ' || true")
              machine.wait_until_succeeds(f"test -s {rout}.rc", timeout=30)  # noqa: F821

              # it plays: a linked stream on the null sink, from a restricted client
              machine.succeed(  # noqa: F821
                  as_alice(
                      f"({av('pulse-play')} paplay -d {SINK} {PLAY_TONE}; echo $? >/tmp/av-paplay-play.rc) "
                      ">/tmp/av-paplay-play.log 2>&1 &"
                  )
              )
              sink_index = next(
                  s["index"] for s in json.loads(alice(f"{PACTL} -f json list sinks")) if s["name"] == SINK
              )
              mine = None
              deadline = time.monotonic() + 30
              while time.monotonic() < deadline:
                  for x in json.loads(alice(f"{PACTL} -f json list sink-inputs")):
                      if x.get("properties", {}).get("application.name") == "paplay" and x.get("sink") == sink_index:
                          mine = x
                  if mine is not None or machine.execute("test -s /tmp/av-paplay-play.rc")[0] == 0:  # noqa: F821
                      break
                  time.sleep(0.2)  # sleep-ok: the poll interval (until the stream is linked)
              check(mine is not None, f"pulse-play has no linked stream: {sh('cat /tmp/av-paplay-play.log; true')}")
              assert mine is not None
              props = mine["properties"]
              machine.log(f"playback-only sink-input: {json.dumps(props, sort_keys=True)}")  # noqa: F821
              check(props.get("pipewire.client.access") == "restricted" and props.get("flatnix.audio") == "playback-only",
                    f"the stream does not come from the playback-only server: {props}")
              machine.wait_until_succeeds("test -s /tmp/av-paplay-play.rc", timeout=60)  # noqa: F821
              rc = sh("cat /tmp/av-paplay-play.rc").strip()
              check(rc == "0", f"pulse-play: paplay exited {rc}:\n{sh('cat /tmp/av-paplay-play.log')}")

              # without the option (the full socket): the same app profile
              # records and ends another app's stream
              status, out = inside(
                  "pulse-db",
                  f"timeout 3 parec -d {MIC} >\"$XDG_RUNTIME_DIR/rec.raw\"; "
                  'echo REC_BYTES=$(stat -c %s "$XDG_RUNTIME_DIR/rec.raw"); '
                  f"pulseprobe control vmtest-control {SINK} {hidx}",
              )
              machine.log(f"pulse-db (full):\n{out}")  # noqa: F821
              v = kv(out)
              check(int(v.get("REC_BYTES") or 0) > 0, f"pulse-db recorded nothing:\n{out}")
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(no_match(f"{PACTL} list sink-inputs", HOST_PLAYER)), timeout=30
              )
              sh(f"pkill -f '[p]aplay --raw --client-name={HOST_PLAYER} ' || true")

          # ------------------------------- PulseAudio socket and app identity
          # docs/security-tradeoffs.md 1.1, docs/apps.md "Firefox-based browsers":
          # pipewire-pulse identifies a client of the PulseAudio socket by
          # /proc/<pid>/root/.flatpak-info. With allowUserNamespaces an app
          # can connect from a root without the file (hidden) or with a
          # forged one, without any mount. Any client can also declare
          # itself a sound manager (claim). Measured for each: what
          # pipewire-pulse and WirePlumber make of the client, whether it
          # may mute the null sink (management: write permission on another
          # node) and whether it can record from the sink's monitor.
          def pw_client(name: str, log: bool = False) -> dict[str, Any] | None:
              clients = [o for o in json.loads(alice(PW_DUMP)) if o.get("type") == "PipeWire:Interface:Client"]
              for o in clients:
                  if name in ((o.get("info") or {}).get("props") or {}).values():
                      return o
              if log:
                  machine.log(  # noqa: F821
                      f"no PipeWire client for {name}; clients:\n"
                      + "\n".join(json.dumps((o.get("info") or {}).get("props"), sort_keys=True) for o in clients)
                  )
              return None

          def sink_muted() -> bool:
              return alice(f"{PACTL} get-sink-mute {SINK}").strip().endswith("yes")

          def pulse_probe(app: str, mode: str) -> tuple[dict[str, Any], dict[str, Any], bool]:
              """Run pulseprobe in app's sandbox; (report, client props, sink muted)."""
              name = f"flatnix-probe-{app}-{mode}"
              out = f"/tmp/pp-{app}-{mode}.out"
              sh(f"rm -f {out} {out}.rc")
              alice(f"{PACTL} set-sink-mute {SINK} 0")
              check(not sink_muted(), "null sink still muted before the probe")
              machine.succeed(  # noqa: F821
                  as_alice(f"({av(app)} pulseprobe {mode} {name} {SINK} 120 >{out} 2>&1; echo $? >{out}.rc) >/dev/null 2>&1 &")
              )
              machine.wait_until_succeeds(f"grep -q '^PROBE ' {out} || test -s {out}.rc", timeout=90)  # noqa: F821
              text = sh(f"cat {out}")
              line = next((ln for ln in text.splitlines() if ln.startswith("PROBE ")), None)
              check(line is not None, f"{app} {mode}: no report from the probe:\n{text}")
              assert line is not None
              res = json.loads(line[len("PROBE ") :])
              props: dict[str, Any] = {}
              muted = False
              if res.get("stage") == "done":
                  for i in range(15):
                      client = pw_client(name, log=i == 14)
                      props = (client or {}).get("info", {}).get("props", {})
                      if "pipewire.access.effective" in props:
                          break
                      time.sleep(1)  # sleep-ok: the poll interval (until PipeWire sets the access)
                  # the mute is applied asynchronously
                  for _ in range(5):
                      muted = sink_muted()
                      if muted:
                          break
                      time.sleep(1)  # sleep-ok: the poll interval (the mute is asynchronous)
              # [p]: the pattern must not match this shell's own command line
              sh(f"pkill -f '[p]ulseprobe.py {mode} {name} ' || true")
              machine.wait_until_succeeds(f"test -s {out}.rc", timeout=30)  # noqa: F821
              alice(f"{PACTL} set-sink-mute {SINK} 0")
              keys = (
                  "pipewire.access", "pipewire.client.access", "pipewire.access.effective",
                  "pipewire.access.portal.app_id", "media.category",
              )
              machine.log(  # noqa: F821
                  f"pulse identity {app} {mode}: report={json.dumps(res, sort_keys=True)} "
                  f"client={json.dumps({k: props.get(k) for k in keys}, sort_keys=True)} muted={muted}"
              )
              return res, props, muted

          with subtest("allowUserNamespaces: pipewire-pulse's verdict for a hidden or forged identity"):
              for a in ("pulse-ns-all", "pulse-ns-dri"):
                  check(prof[a]["options"].get("userNamespaces") is True, f"{a}: options {prof[a]['options']}")
                  check("pulseaudio" in sockets[a], f"{a}: sockets {sockets[a]}")
              check("userNamespaces" not in prof["pulse"]["options"], f"pulse: options {prof['pulse']['options']}")
              devices = {a: set(prof[a]["permissions"]["context"].get("devices", [])) for a in prof}
              check("all" in devices["pulse-ns-all"], f"pulse-ns-all devices {devices['pulse-ns-all']}")
              check("all" not in devices["pulse-ns-dri"] and "dri" in devices["pulse-ns-dri"],
                    f"pulse-ns-dri devices {devices['pulse-ns-dri']}")
              check("all" not in devices["pulse"], f"pulse devices {devices['pulse']}")

              # WirePlumber (0.5) labels every Flatpak client of
              # pipewire-pulse `pipewire.access.effective=flatpak`; with
              # media.category=Manager it still grants it all permissions
              # (the mute below), without it read and execute only
              def expected(app: str, mode: str) -> dict[str, Any]:
                  if mode == "hidden":
                      # no file: a host client, full access
                      return {"pipewire.access": "unrestricted", "pipewire.access.effective": "unrestricted",
                              "pipewire.access.portal.app_id": None, "media.category": None, "manage": True}
                  if mode == "forged":
                      # the forged ID and devices=all are believed
                      return {"pipewire.access": "flatpak", "pipewire.access.effective": "flatpak",
                              "pipewire.access.portal.app_id": "org.flatnix.Forged", "media.category": "Manager",
                              "manage": True}
                  # genuine: Manager with devices=all, or when the client
                  # declares it itself (claim)
                  manager = mode == "claim" or "all" in devices[app]
                  return {"pipewire.access": "flatpak", "pipewire.access.effective": "flatpak",
                          "pipewire.access.portal.app_id": prof[app]["appId"],
                          "media.category": "Manager" if manager else None, "manage": manager}

              cases = [("pulse", "genuine"), ("pulse", "claim")] + [
                  (a, m) for a in ("pulse-ns-dri", "pulse-ns-all") for m in ("genuine", "hidden", "forged")
              ]
              # every case runs; the failures are reported together
              failures: list[str] = []

              def soft(cond: bool, msg: str) -> None:
                  if not cond:
                      machine.log(f"FAIL: {msg}")  # noqa: F821
                      failures.append(msg)

              for app, mode in cases:
                  tid = f"{app} {mode}"
                  res, props, muted = pulse_probe(app, mode)
                  soft(res.get("stage") == "done" and "exception" not in res, f"{tid}: probe failed: {res}")
                  if mode in ("hidden", "forged"):
                      soft(res.get("flatpak_info_in_root") is (mode == "forged"), f"{tid}: root: {res}")
                  soft(res.get("auth") == "ok" and res.get("client_name") == "ok", f"{tid}: handshake {res}")
                  want = expected(app, mode)
                  for k, v in want.items():
                      if k != "manage":
                          soft(props.get(k) == v, f"{tid}: client {k} is {props.get(k)!r}, expected {v!r}: {props}")
                  # management access: muting another node (the null sink);
                  # pipewire-pulse refuses it without write permission
                  # (PA_ERR_ACCESS)
                  soft(muted is want["manage"], f"{tid}: sink muted {muted}, expected {want['manage']}")
                  soft(res.get("set_sink_mute") == ("ok" if want["manage"] else "error 1"),
                       f"{tid}: SET_SINK_MUTE answered {res.get('set_sink_mute')}")
                  # recording works with every verdict: a client of the
                  # PulseAudio socket may always capture
                  soft(res.get("record_stream") == "ok" and int(res.get("record_bytes") or 0) > 0,
                       f"{tid}: no audio recorded from the monitor: {res}")
              check(not failures, "pulse identity:\n  " + "\n  ".join(failures))

          with subtest("without allowUserNamespaces the identity cannot be hidden"):
              status, out = inside("pulse", "pulseprobe hidden flatnix-probe-pulse-hidden " + SINK + " 0")
              line = next((ln for ln in out.splitlines() if ln.startswith("PROBE ")), None)
              check(line is not None, f"no report:\n{out}")
              assert line is not None
              res = json.loads(line[len("PROBE ") :])
              machine.log(f"pulse hidden (no option): {res}")  # noqa: F821
              check(res.get("stage") == "unshare" and res.get("error") == "EPERM",
                    f"the app without the option created a user namespace: {res}")
              check(pw_client("flatnix-probe-pulse-hidden") is None, "a client connected from a hidden root")

          # ------------------------------------------------------------ X11
          hostname = sh("uname -n").strip()
          XA = f"{HOME}/.Xauthority-vmtest-av"
          XA_BAD = f"{HOME}/.Xauthority-vmtest-bad"
          XA_SERVER = "/tmp/vmtest-xwayland.auth"
          C5, C6, CO, CI = "a5" * 16, "b6" * 16, "c7" * 16, "d8" * 16

          with subtest("host: Xwayland :5 with cookie authentication"):
              sh("mkdir -p -m 1777 /tmp/.X11-unix")
              alice(
                  f"rm -f {XA} {XA_BAD} {XA_SERVER}; "
                  f"{XAUTH} -f {XA_SERVER} add :5 MIT-MAGIC-COOKIE-1 {C5}; "
                  f"{XAUTH} -f {XA} add :5 MIT-MAGIC-COOKIE-1 {C5}; "
                  f"{XAUTH} -f {XA} add :6 MIT-MAGIC-COOKIE-1 {C6}; "
                  f"{XAUTH} -f {XA} add otherhost/unix:5 MIT-MAGIC-COOKIE-1 {CO}; "
                  f"{XAUTH} -f {XA} add 10.0.0.1:5 MIT-MAGIC-COOKIE-1 {CI}; "
                  f"{XAUTH} -f {XA_BAD} add :6 MIT-MAGIC-COOKIE-1 {C6}; "
                  f"{XAUTH} -f {XA_BAD} add otherhost/unix:5 MIT-MAGIC-COOKIE-1 {CO}"
              )
              machine.log(alice(f"{XAUTH} -n -f {XA} list"))  # noqa: F821
              alice(f"{XWAYLAND} :5 -auth {XA_SERVER} -nolisten tcp >/tmp/vmtest-xwayland.log 2>&1 &")
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(f"XAUTHORITY={XA} {XDPYINFO} -display :5 >/dev/null"), timeout=60
              )
              sh("test -S /tmp/.X11-unix/X5")
              # the cookie is what lets a client in
              machine.fail(as_alice(f"XAUTHORITY=/dev/null {XDPYINFO} -display :5"))  # noqa: F821
              machine.fail(as_alice(f"XAUTHORITY={XA_BAD} {XDPYINFO} -display :5"))  # noqa: F821

          X11_PROBE = (
              'echo "DISPLAY=''${DISPLAY-unset}"; echo "XAUTHORITY=''${XAUTHORITY-unset}"; '
              'echo "X11DIR=$(ls -A /tmp/.X11-unix | tr "\\n" " ")"; '
              'test -e /run/flatpak/Xauthority && echo FP_XAUTH=yes; '
              'if [ -n "''${XAUTHORITY-}" ]; then xauth -i -n -f "$XAUTHORITY" list | while read -r l; do echo "COOKIE $l"; done; fi; '
              "timeout 20 xdpyinfo -display :5 >/dev/null; echo XDPY_RC=$?"
          )

          def cookies(out: str) -> list[list[str]]:
              return [line.split()[1:] for line in out.splitlines() if line.startswith("COOKIE ")]

          def check_x11_granted(app: str, out: str) -> None:
              v = kv(out)
              check(v.get("DISPLAY") == ":5", f"{app}: DISPLAY {v.get('DISPLAY')}:\n{out}")
              check(v.get("XAUTHORITY") == "/run/flatpak/Xauthority", f"{app}: XAUTHORITY:\n{out}")
              check(v.get("X11DIR", "").split() == ["X5"], f"{app}: /tmp/.X11-unix holds {v.get('X11DIR')}")
              got = cookies(out)
              check(
                  got == [[f"{hostname}/unix:5", "MIT-MAGIC-COOKIE-1", C5]],
                  f"{app}: filtered Xauthority holds {got}, expected only the :5 cookie:\n{out}",
              )
              check(v.get("XDPY_RC") == "0", f"{app}: xdpyinfo failed inside:\n{out}")

          with subtest("sockets=x11: filtered Xauthority, xdpyinfo works"):
              out = inside_ok("x11", X11_PROBE, env=f"DISPLAY=:5 XAUTHORITY={XA}")
              check_x11_granted("x11", out)

          with subtest("sockets=x11 with only foreign cookies: empty Xauthority, no access"):
              out = inside_ok("x11", X11_PROBE, env=f"DISPLAY=:5 XAUTHORITY={XA_BAD}")
              v = kv(out)
              check(v.get("FP_XAUTH") == "yes" and cookies(out) == [], f"bad cookies propagated:\n{out}")
              check(v.get("XDPY_RC") not in (None, "0"), f"xdpyinfo worked without the cookie:\n{out}")

          with subtest("Xauthority file name as libXau's XauFileName"):
              alice(f"cp {XA} {HOME}/.Xauthority")
              # unset: ~/.Xauthority
              out = inside_ok("x11", X11_PROBE, env="unset XAUTHORITY; DISPLAY=:5")
              check_x11_granted("x11 (XAUTHORITY unset)", out)
              # set but empty: names no file (not ~/.Xauthority), like a host client
              machine.fail(as_alice(f"XAUTHORITY= {XDPYINFO} -display :5"))  # noqa: F821
              out = inside_ok("x11", X11_PROBE, env="DISPLAY=:5 XAUTHORITY=")
              v = kv(out)
              check(cookies(out) == [] and v.get("XDPY_RC") not in (None, "0"), f"empty XAUTHORITY:\n{out}")
              alice(f"rm {HOME}/.Xauthority")

          with subtest("fallback-x11 with a Wayland socket: no X11"):
              out = inside_ok("plain", X11_PROBE, env=f"DISPLAY=:5 XAUTHORITY={XA}")
              v = kv(out)
              check(v.get("DISPLAY") == "unset", f"DISPLAY inside:\n{out}")
              check(v.get("X11DIR", "").strip() == "", f"/tmp/.X11-unix not empty:\n{out}")
              check("FP_XAUTH" not in v and v.get("XAUTHORITY") == "unset", f"Xauthority inside:\n{out}")
              check(v.get("XDPY_RC") not in (None, "0"), f"X server reachable:\n{out}")

          with subtest("fallback-x11 without a Wayland socket: X11 as with sockets=x11"):
              out = inside_ok(
                  "plain", X11_PROBE, env=f"WAYLAND_DISPLAY=wayland-vmtest-none DISPLAY=:5 XAUTHORITY={XA}"
              )
              check_x11_granted("plain (no wayland)", out)

          # ------------------------------------------------------------ a11y
          with subtest("host: at-spi bus with a secret name"):
              ctl_addr = alice(
                  f"{CFG['gdbus']} call --session --dest org.a11y.Bus --object-path /org/a11y/bus "
                  "--method org.a11y.Bus.GetAddress"
              )
              check("unix:path=" in ctl_addr, f"a11y address {ctl_addr}")
              sh("rm -f /tmp/a11y-secret.unique")
              alice(f"{A11Y_HOST} own org.flatnix.A11ySecret /tmp/a11y-secret.unique >/tmp/a11y-owner.log 2>&1 &")
              machine.wait_until_succeeds("test -s /tmp/a11y-secret.unique", timeout=30)  # noqa: F821
              unique = sh("cat /tmp/a11y-secret.unique").strip()
              host = json.loads(alice(f"{A11Y_HOST} host {unique}"))
              machine.log(f"a11y host control: {json.dumps(host, sort_keys=True)}")  # noqa: F821
              check(host["connect"] == "OK", f"host a11y connect: {host}")
              check("org.flatnix.A11ySecret" in host["list_names"], f"host ListNames: {host['list_names']}")
              for k in ("registered_events", "registry_introspect", "registry_ping", "ping_secret", "ping_secret_unique"):
                  check(host[k]["ok"] is True, f"host control {k}: {host[k]}")

          FIXED_A11Y = [
              "--filter",
              "--sloppy-names",
              "--broadcast=org.a11y.atspi.Registry=org.a11y.atspi.Registry.EventListenerRegistered@/org/a11y/atspi/registry",
              "--broadcast=org.a11y.atspi.Registry=org.a11y.atspi.Registry.EventListenerDeregistered@/org/a11y/atspi/registry",
              "--call=org.a11y.atspi.Registry=org.a11y.atspi.Socket.Embed@/org/a11y/atspi/accessible/root",
              "--call=org.a11y.atspi.Registry=org.a11y.atspi.Socket.Unembed@/org/a11y/atspi/accessible/root",
              "--call=org.a11y.atspi.Registry=org.a11y.atspi.Registry.GetRegisteredEvents@/org/a11y/atspi/registry",
              "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.GetKeystrokeListeners@/org/a11y/atspi/registry/deviceeventcontroller",
              "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.GetDeviceEventListeners@/org/a11y/atspi/registry/deviceeventcontroller",
              "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.NotifyListenersSync@/org/a11y/atspi/registry/deviceeventcontroller",
              "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.NotifyListenersAsync@/org/a11y/atspi/registry/deviceeventcontroller",
              "--filter",
          ]

          with subtest("a11y proxy argv: only Flatpak's fixed rules"):
              run, prof_path, _ = wrapper_script(av("a11y"))
              app = prof["a11y"]["appId"]
              dry = json.loads(alice(f"{run} --profile {prof_path} --print-bwrap-args=json --with-proxy"))
              px = dry["proxy"]
              check(px is not None and "{proxy:a11y}" in px, f"no a11y bus in the proxy argv: {px}")
              i = px.index("{proxy:a11y}")
              check(px[i - 1].startswith("unix:path=") and "/at-spi/" in px[i - 1], f"a11y address {px[i - 1]}")
              a11y_args = px[i + 1 :]
              want = FIXED_A11Y + [f"--call={app}.Sandboxed.*=org.a11y.atspi.Socket.Embedded"]
              check(a11y_args == want, f"a11y proxy rules differ from Flatpak's:\n{a11y_args}\nwant\n{want}")
              session = px[: i - 1]
              check(
                  "--talk=org.flatnix.A11ySecret" in session and "--own=org.flatnix.A11yOwn" in session,
                  f"session grants missing from the session bus rules: {session}",
              )
              check(dry["env"].get("AT_SPI_BUS_ADDRESS") == "unix:path=/run/flatpak/at-spi-bus", f"env {dry['env']}")

          with subtest("a11y bus inside: the proxy socket, filtered"):
              for a in ("a11y", "plain"):
                  out = inside_ok(a, f"a11ycheck inside {unique}")
                  res = json.loads(out.split("\n--- stderr ---\n")[0].strip().splitlines()[-1])
                  machine.log(f"a11y inside {a}: {json.dumps(res, sort_keys=True)}")  # noqa: F821
                  check(res["env"] == "unix:path=/run/flatpak/at-spi-bus", f"{a}: AT_SPI_BUS_ADDRESS {res['env']}")
                  check(res["flatpak_socket"] is True, f"{a}: /run/flatpak/at-spi-bus {res['flatpak_socket']}")
                  check(res["runtime_at_spi"] is False, f"{a}: host $XDG_RUNTIME_DIR/at-spi visible")
                  check(res["connect"] == "OK", f"{a}: connect {res.get('connect')}")
                  check(res["registered_events"]["ok"] is True, f"{a}: GetRegisteredEvents {res['registered_events']}")
                  names = res["list_names"]
                  check(isinstance(names, list), f"{a}: ListNames {names}")
                  check("org.flatnix.A11ySecret" not in names, f"{a}: secret visible: {names}")
                  wk = {n for n in names if not n.startswith(":")}
                  check(wk <= {"org.freedesktop.DBus", "org.a11y.atspi.Registry"}, f"{a}: names {sorted(wk)}")
                  for k in ("registry_introspect", "registry_ping", "ping_secret", "ping_secret_unique", "request_name"):
                      check(res[k]["ok"] is False, f"{a}: {k} allowed on the a11y bus: {res[k]}")

          with subtest("options.a11yBus = false: no a11y socket"):
              _, plain_prof, plain_orig = wrapper_script(av("plain"))
              sh(
                  f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                  f"p[\"options\"][\"a11yBus\"]=False; json.dump(p,open(sys.argv[2],\"w\"))' "
                  f"{plain_prof} /tmp/av-noa11y.profile.json && chmod 0644 /tmp/av-noa11y.profile.json"
              )
              out = alice_run(
                  f"{run} --profile /tmp/av-noa11y.profile.json -- {plain_orig} a11ycheck inside",
                  "/tmp/av-noa11y.err",
              )
              res = json.loads(out.strip().splitlines()[-1])
              check(res["env"] is None and res["flatpak_socket"] is not True, f"a11y bus without a11yBus: {res}")
              check(res["runtime_at_spi"] is False, "host at-spi dir visible")

          # ------------------------------------------- shared connections
          with subtest("session bus: names on a desktop shell's connection reach only their objects"):
              sh("rm -f /tmp/sharedconn.unique")
              alice(f"{SHARED_HOST} /tmp/sharedconn.unique >/tmp/sharedconn.log 2>&1 &")
              machine.wait_until_succeeds("test -s /tmp/sharedconn.unique", timeout=30)  # noqa: F821
              shell = sh("cat /tmp/sharedconn.unique").strip()
              run, prof_path, _ = wrapper_script(av("shared"))
              px = json.loads(alice(f"{run} --profile {prof_path} --print-bwrap-args=json --with-proxy"))["proxy"]
              for want in (
                  "--see=org.gnome.Mutter.IdleMonitor",
                  "--see=org.freedesktop.Notifications",
                  "--call=org.gnome.Mutter.IdleMonitor=*@/org/gnome/Mutter/IdleMonitor/*",
                  "--broadcast=org.gnome.Mutter.IdleMonitor=*@/org/gnome/Mutter/IdleMonitor/*",
                  "--call=org.freedesktop.Notifications=*@/org/freedesktop/Notifications",
                  "--broadcast=org.freedesktop.Notifications=*@/org/freedesktop/Notifications",
              ):
                  check(want in px, f"{want} not in the proxy argv: {px}")
              for gone in ("--talk=org.gnome.Mutter.IdleMonitor", "--talk=org.freedesktop.Notifications"):
                  check(gone not in px, f"{gone} left as written: {px}")
              # (key, destination, path, interface.method, reachable from the sandbox)
              calls = [
                  ("IDLE", "org.gnome.Mutter.IdleMonitor", "/org/gnome/Mutter/IdleMonitor/Core",
                   "org.gnome.Mutter.IdleMonitor.GetIdletime", True),
                  ("NOTIFY", "org.freedesktop.Notifications", "/org/freedesktop/Notifications",
                   "org.freedesktop.Notifications.GetCapabilities", True),
                  ("OTHER1_BY_IDLE", "org.gnome.Mutter.IdleMonitor", "/org/gnome/Mutter/RemoteDesktop",
                   "org.flatnix.Test.Ping", False),
                  ("OTHER1_BY_UNIQUE", shell, "/org/gnome/Mutter/RemoteDesktop", "org.flatnix.Test.Ping", False),
                  ("OTHER2_BY_IDLE", "org.gnome.Mutter.IdleMonitor", "/org/gnome/Shell",
                   "org.flatnix.Test.Ping", False),
                  ("OTHER3_BY_NOTIFY", "org.freedesktop.Notifications", "/PlasmaShell",
                   "org.flatnix.Test.Ping", False),
                  ("OTHER3_BY_UNIQUE", shell, "/PlasmaShell", "org.flatnix.Test.Ping", False),
              ]
              script = "; ".join(
                  f'echo "{k}=$(gdbus call --session -d {d} -o {p} -m {m} 2>&1 | head -n 1)"'
                  for k, d, p, m, _ in calls
              )
              v = kv(inside_ok("shared", script))
              for k, d, p, m, ok in calls:
                  host = alice(f"{CFG['gdbus']} call --session -d {d} -o {p} -m {m}")
                  check("reached" in host, f"host control {k}: {host}")
                  if ok:
                      check("reached" in v.get(k, ""), f"{k}: {m} at {p} not reachable inside: {v.get(k)}")
                  else:
                      check("AccessDenied" in v.get(k, ""), f"{k}: {m} at {p} via {d} not refused: {v.get(k)}")

          sh("pkill -f 'a11ycheck.py [o]wn' || true; pkill -f 'sharedconn.[p]y' || true; pkill -x Xwayland || true")
    '';
}
