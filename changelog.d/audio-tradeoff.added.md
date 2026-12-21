- Docs: security trade-off 6.7 says that audio is not isolated: an app
  with the PulseAudio socket, which most media apps get from their Flathub
  profile, can play, record every source including microphones, and see
  and, by claiming to be a sound manager, control other apps' streams, as
  under Flatpak. It recommends `apps.<name>.permissions = [
  "--nosocket=pulseaudio" ]` for apps that need no audio.
  `docs/roadmap-v2.md` §6.18 and `TODO.md` list the options for isolation
  (a filtering proxy, a WirePlumber access policy, a portal for the
  microphone); none is built.
- Tests: `vm-sockets` records from a virtual microphone and lists another
  app's stream from an app whose Flathub-style profile grants
  `sockets=pulseaudio`, and checks that `--nosocket=pulseaudio` in
  `apps.<name>.permissions` removes the socket. The VM tests share a
  `mkTestDb` helper for test database entries.
