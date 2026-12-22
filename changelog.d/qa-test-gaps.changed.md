- **Tests that catch more.** vm-sandbox now fails when its fresh probe
  capture is more permissive than Flatpak's, past the differences
  `parity-allow.json` and the VM host's `parity-allow-vm.json` explain (it
  only logged them before), and checks that `~/.local/share/flatpak` is
  an empty tmpfs. A dry-run test covers the base of every sandbox (its own
  user namespace without nested ones, PID and IPC namespaces, a read-only
  `/.flatpak-info`) and the hiding of Flatpak's user installation; the
  document portal mount and the accessibility bus address are tested
  where the launcher uses them. The app matrix reports a sandbox whose bus
  or Wayland socket it could not check as WARN `sandbox-unverified`
  instead of PASS, an inspection without the host's bus or Wayland socket
  as ERROR, and a unit test shows its checks failing a real process
  outside any sandbox. CI warns while the committed probe references are
  older than `launcher/src` (`tests/probe/launcher_stamp.py`).
