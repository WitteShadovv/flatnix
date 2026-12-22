- Opt-in `apps.<name>.audio = "playback-only"` (NixOS with PipeWire and
  WirePlumber): the app gets the socket of a second, restricted
  `pipewire-pulse` per user in place of the session's, on which it can
  play but not record from any microphone or monitor, see microphones,
  change device volumes, mute, move or end other apps' streams, load
  modules or claim to be a sound manager. It gets no `/dev/snd`, also
  with `devices=all`; Flathub grants of PipeWire's socket are withheld,
  and grants that reach the session's sound server another way are a
  build error. New NixOS option
  `security.flatnix.audio.playbackOnlyServer.enable`, on when an app uses
  the level. Its user unit sees the system and the home directory
  read-only and can use Unix sockets only; the launcher checks its socket
  as the other sound sockets (the user's own socket, never a symlink). Off by default; the full
  socket stays as under Flatpak.
- Docs: `docs/roadmap-v2.md` §6.18 is the audio-isolation design
  (threats, what PipeWire and WirePlumber can enforce, the options), and
  trade-off 6.7 describes what playback-only enforces and leaves open.
- Tests: `vm-sockets` checks that a playback-only app plays and is refused
  recording, control of other streams and devices, module loading and
  `/dev/snd`, also when it claims more access, and that an app without the
  option still records.
