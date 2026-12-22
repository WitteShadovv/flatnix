# SPDX-License-Identifier: GPL-3.0-or-later
#
# The playback-only PulseAudio server for apps with
# `apps.<name>.audio = "playback-only"` (docs/configuration.md, "Audio:
# playback only"; docs/security-tradeoffs.md 6.7; docs/roadmap-v2.md 6.18).
#
# A second pipewire-pulse per user, socket-activated at
# $XDG_RUNTIME_DIR/flatnix-pulse-playback/native, which the launcher binds
# into such an app in place of the session's PulseAudio socket. The
# identity of a client is the socket it connected to: every client of this
# server is restricted, so nothing depends on what the client says about
# itself or on /.flatpak-info.
#
#   * pulse.rules: one rule that matches every client (two alternatives on
#     one key, of which a value can fail at most one) applies the quirks
#     block-record-stream (no record stream: no microphone, no monitor),
#     block-sink-volume and block-source-volume, and sets
#     pipewire.client.access = "restricted" and flatnix.audio =
#     "playback-only" on the client's PipeWire connection. pipewire-pulse
#     applies the rule after it merged the client's own properties, so the
#     client cannot override it; PipeWire refuses later changes of an
#     existing pipewire.* key. The rule also removes remote.name and
#     remote.intention: the server alone chooses its PipeWire connection
#     (the unit sets PIPEWIRE_REMOTE).
#   * pulse.allow-module-loading = false: no module that records or
#     forwards a source (loopback, RTP, tunnels), no server-side changes.
#   * server.dbus-name = "": the session's server keeps
#     org.pulseaudio.Server.
#   * The config file is a store path given by absolute path: PipeWire then
#     reads drop-ins only from "<path>.d" in the store, never from
#     ~/.config/pipewire.
#   * WirePlumber: clients with flatnix.audio = "playback-only" get the
#     permission manager "flatnix-playback-only": read and execute by
#     default (as WirePlumber's own default for "restricted"); read only
#     on clients, playback streams and devices (no destroying another
#     app's stream or client, PW_PERM_X); nothing on sources, capture
#     streams and video nodes (not listed; a sink's monitor still is, as
#     part of the sink, and block-record-stream refuses recording it).
#     Without the fragment WirePlumber's default for "restricted" (rx)
#     applies: still no recording, which the quirk refuses in
#     pipewire-pulse.
{ pkgs }:
let
  # The socket, relative to $XDG_RUNTIME_DIR. launcher/src/run/sockets.rs
  # (PLAYBACK_ONLY_SOCKET) uses the same path.
  runtimeSubdir = "flatnix-pulse-playback";
  unitName = "flatnix-pulse-playback";

  # One rule that every client matches: a client can make at most one of
  # the two alternatives fail, by setting application.name to its value.
  pulseOverrides = ''

    # --- flatnix: playback-only server (modules/audio-playback.nix) ---
    context.exec = [ ]
    pulse.cmd = [ ]
    pulse.properties = {
        server.address = [ "unix:native" ]
        server.dbus-name = ""
        pulse.allow-module-loading = false
    }
    pulse.properties.rules = [ ]
    stream.rules = [ ]
    pulse.rules = [
        {
            matches = [
                { application.name = "!flatnix-playback-only-a" }
                { application.name = "!flatnix-playback-only-b" }
            ]
            actions = {
                update-props = {
                    pipewire.client.access = "restricted"
                    flatnix.audio = "playback-only"
                    media.category = null
                    remote.name = null
                    remote.intention = null
                }
                quirks = [ block-record-stream block-sink-volume block-source-volume ]
            }
        }
    ]
  '';

  # The package's own pipewire-pulse.conf, then the sections above: a
  # top-level key that appears again in the same file replaces the earlier
  # value.
  pulseConf =
    pipewire:
    pkgs.runCommand "flatnix-pulse-playback.conf"
      {
        overrides = pkgs.writeText "flatnix-pulse-playback-overrides.conf" pulseOverrides;
      }
      ''
        cat ${pipewire}/share/pipewire/pipewire-pulse.conf "$overrides" > $out
      '';

  # services.pipewire.wireplumber.extraConfig.<name>
  wireplumberConfig = {
    "access.permission-managers" = [
      {
        name = "flatnix-playback-only";
        default_permissions = "rx";
        rules = [
          {
            # other clients (WirePlumber, other apps) and the app's own:
            # visible, but not to be destroyed
            matches = [ { "pipewire.protocol" = "protocol-native"; } ];
            actions.set-permissions = "r";
          }
          {
            matches = [
              { "media.class" = "Stream/Output/Audio"; }
              { "media.class" = "Audio/Device"; }
            ];
            actions.set-permissions = "r";
          }
          {
            matches = [
              { "media.class" = "~^Audio/Source.*"; }
              { "media.class" = "~^Stream/Input/.*"; }
              { "media.class" = "~^Video/.*"; }
            ];
            actions.set-permissions = "-";
          }
        ];
      }
    ];
    "access.rules" = [
      {
        matches = [
          # flatnix.audio alone: pipewire-pulse sets it on every client of
          # this server after the client's own properties. "access" is not
          # matched: a client could change what WirePlumber derives it from
          # (pipewire.sec.flatpak), never this property
          { "flatnix.audio" = "playback-only"; }
        ];
        actions.update-props = {
          access = "flatnix-playback-only";
          permission_manager_name = "flatnix-playback-only";
        };
      }
    ];
  };
in
{
  inherit
    runtimeSubdir
    unitName
    pulseConf
    wireplumberConfig
    ;
  wireplumberFragment = "90-flatnix-playback-only";
  execStart = pipewire: "${pipewire}/bin/pipewire-pulse -c ${pulseConf pipewire}";
}
