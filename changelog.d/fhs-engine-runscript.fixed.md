- FHS mode: the Chromium/Electron/Gecko engine detection (which selects the
  `chromiumSandbox` handling) and the privileged-Wayland-client signal of
  the desktop-component detection now read the program each launcher's
  runScript runs inside the FHS root, as the X11 detection does, instead
  of the bubblewrap script that never runs in the sandbox. An FHS Electron
  app without a Flathub base app now gets the `chromiumSandbox.electron`
  handling (zypak when Spawn is available) instead of dying at start in
  Chromium's sandbox setup. Like the same programs outside FHS mode, an
  FHS Chromium browser is now passed through under
  `chromiumSandbox.browsers = "unsandboxed-app"`, and an FHS privileged
  Wayland client is a desktop component under
  `desktopComponents = "unsandboxed"`
  ([#183](https://github.com/WitteShadovv/flatnix/issues/183);
  [security-tradeoffs.md 7.4](docs/security-tradeoffs/07-fhs-mode-and-steam.md#74-fhs-packages-engine-and-desktop-component-detection-read-the-program-the-runscript-runs)).
