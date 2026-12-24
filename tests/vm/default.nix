# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix NixOS VM tests (pkgs.testers.runNixOSTest). Returns an attrset of
# tests, meant to be merged into `checks.<system>` by tests/default.nix:
#
#   // import ./vm { inherit pkgs self packages; }
#
# Arguments:
#   pkgs               nixpkgs for the test system (x86_64-linux / aarch64-linux)
#   self               the flatnix flake (for nixosModules.flatnix and packages)
#   packages           self.packages.<system> (only `probe` is used)
#   flatnixModule      module under test; default self.nixosModules.flatnix.
#                      ./stub-module.nix lets the tests evaluate (and run the
#                      session preconditions) before modules/ exists.
#   preconditionsOnly  stop each testScript after the session set-up checks
#                      (sway, portals, host services); for harness debugging
#                      and for running against the stub module.
#   home-manager       the Home Manager flake (the flake's checks-only input);
#                      null leaves out the vm-home-manager-* tests.
#   flatnixHomeModule  Home Manager module under test (standalone test);
#                      default self.homeManagerModules.flatnix.
#
# See README.md for how to run them.
{
  pkgs,
  self ? null,
  packages ? self.packages.${pkgs.stdenv.hostPlatform.system},
  flatnixModule ? self.nixosModules.flatnix,
  preconditionsOnly ? false,
  home-manager ? null,
  flatnixHomeModule ? self.homeManagerModules.flatnix,
  ...
}:

let
  common = import ./common.nix {
    inherit pkgs;
    inherit (packages) probe;
  };
  mk =
    file: args:
    pkgs.testers.runNixOSTest (
      { ... }:
      {
        imports = [
          (import file (
            {
              inherit
                pkgs
                flatnixModule
                common
                preconditionsOnly
                ;
            }
            // args
          ))
        ];
        # The probe report and the checker run with absolute store paths taken
        # from CFG; nothing in the test needs the network.
        globalTimeout = 1800;
      }
    );
  # evaluated once for both of its names (nixos-basic below)
  vm-sandbox = mk ./sandbox.nix { dbusImplementation = "broker"; };
in
{
  inherit vm-sandbox;
  vm-basic = mk ./basic.nix { };
  vm-sandbox-dbus-daemon = mk ./sandbox.nix { dbusImplementation = "dbus"; };
  vm-strict = mk ./strict.nix { };
  vm-process = mk ./process.nix { };
  # wp_security_context_v1 applied by the compositor (privileged globals
  # hidden, window metadata) and launch time; see README.md.
  vm-wayland = mk ./wayland.nix { };
  # GPU: devices=dri, /run/opengl-driver and EGL/Vulkan through the host
  # closure on a virtio-gpu VM; see README.md.
  vm-gpu = mk ./gpu.nix { };
  # pulseaudio/pipewire, X11 (Xwayland) and a11y sockets with real servers.
  vm-sockets = mk ./sockets.nix { };
  # Host theming: GTK themes, gtk-3.0/gtk-4.0 config, cursors (pixels from
  # grim screenshots of sandboxed GTK 3 / libadwaita apps); see README.md.
  vm-theming = mk ./theming.nix { };
  # Host theming for Qt: qt5ct/qt6ct and Kvantum plugins from the host
  # profiles, version check, portal dark mode (PyQt 5/6 pixels).
  vm-theming-qt = mk ./theming-qt.nix { };
  # dconf defaults, locks and the one-time migrate-path copy
  # (security.flatnix.dconf.enable, opt-in); see README.md.
  vm-dconf = mk ./dconf.nix { };
  # architecture.md 4.6 names the VM check `nixos-basic`; the full session
  # test is the one that matches its description: the same derivation,
  # evaluated once.
  nixos-basic = vm-sandbox;
  # Verification items (architecture.md 8, item 1); see README.md.
  vm-dbus-precedence-broker = mk ./precedence.nix { dbusImplementation = "broker"; };
  vm-dbus-precedence-dbus-daemon = mk ./precedence.nix { dbusImplementation = "dbus"; };
  # Session-bus names an app asks for from its sandbox, answered as Flatpak
  # does (a tray item outside the app's grants, the grants that fix it).
  vm-dbus-names = mk ./dbusnames.nix { };
  # Audit mode (FLATNIX_AUDIT=1): the permission lines for what the D-Bus
  # proxy refused, host-escape names withheld, and the lines applied.
  vm-audit = mk ./audit.nix { };
  # Electron apps (architecture.md 8, item 3) and the negative control without the
  # nix-electron rule; both need element-desktop and signal-desktop.
  vm-electron = mk ./electron.nix { };
  vm-electron-inner-sandbox = mk ./electron.nix { innerSandbox = true; };
  # Sandboxes for command-line tools (docs/cli-sandbox.md 8): defaults, and
  # the grants (SSH agent, Nix daemon, user namespaces, ...).
  vm-cli = mk ./cli.nix { part = "base"; };
  vm-cli-grants = mk ./cli.nix { part = "grants"; };

  # X11 policy (docs/wayland-only.md 2) and Landlock IPC scoping (section 3),
  # the latter also on a kernel without Landlock enabled.
  vm-x11-policy = mk ./x11policy.nix { };
  vm-landlock = mk ./landlock.nix { };
  vm-landlock-unavailable = mk ./landlock.nix { withLandlock = false; };
  # Per-app network control (apps.<name>.network): pasta's private
  # namespace without the host's loopback, and without the LAN, on two VMs.
  vm-network = mk ./network.nix { };

  # Paths without other coverage (docs/roadmap-v2.md 6.14): cups, pcsc,
  # per-app-dev-shm and the USB portal with real host services and a QEMU
  # USB device; X11 on a real Xorg server in a display manager's session.
  vm-host-services = mk ./hostservices.nix { };
  vm-xorg = mk ./xorg.nix { };

  # org.freedesktop.portal.Flatpak Spawn: sub-sandboxes, hostile callers,
  # pass-through (docs/spawn.md 10.2). Default: flatnix's own portal (mode
  # A); -intercept: the system Flatpak's portal with
  # spawn.interceptFlatpakPortal (mode B).
  vm-spawn = mk ./spawn.nix { };
  vm-spawn-intercept = mk ./spawn.nix { intercept = true; };
  # Chromium/Electron keep their own sandbox through zypak (docs/spawn.md
  # 10.3), and the negative control with chromiumSandbox = "disabled".
  vm-zypak = mk ./zypak.nix { mode = "zypak"; };
  vm-zypak-off = mk ./zypak.nix { mode = "disabled"; };
  # The `flatpak` shim with the Background (autostart, monitor, kill) and
  # DynamicLauncher portals (docs/architecture.md 6.15): without a system
  # Flatpak (shim on by default) and next to one (opt-in).
  vm-background = mk ./background.nix { };
  vm-background-flatpak = mk ./background.nix { withFlatpak = true; };
  # apps.<name>.allowUserNamespaces: Gecko's own namespaces and chroot in
  # flatnix's sandbox (firefox --headless), with a control run without it.
  vm-userns = mk ./userns.nix { };
  # Other modules and sandboxes: programs.firefox (wrapped, its policies
  # with and without extraBinds), packages that start their own bubblewrap
  # (wrapped, or left alone with enable = false) and a buildFHSEnv sandbox
  # (FHS mode).
  vm-compat = mk ./compat.nix { };
  # flatnix.lib.wrapPackage without the module: imported but disabled, and
  # not imported.
  # `flatnix run` (security.flatnix.imperativeRun): a local flake's
  # package built and run sandboxed with the configuration's settings.
  vm-flatnix-run = mk ./imperative-run.nix { };
  vm-compat-lib-disabled = mk ./compat-lib.nix { withModule = true; };
  vm-compat-lib-none = mk ./compat-lib.nix { withModule = false; };
  # Launch overhead of three wrapped apps against their unwrapped programs
  # (time to exec, time to window, launcher and proxy memory) and the
  # portal file chooser in a screenshot (docs/performance.md, scripts/bench).
  vm-bench = mk ./bench.nix { };
  # The README's demo: a terminal, two sandboxes and an app window, as an
  # animated GIF and a PNG (scripts/media-demo; not a regression test).
  vm-demo = mk ./demo.nix { };
  # README.md's "Try it in a VM": the system of `nix run .#demo-vm` boots
  # into its session, and the README's commands give the output it shows.
  vm-try = mk ./try.nix { };
}
// pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isx86_64 {
  # FHS mode (architecture.md 5.10): buildFHSEnv roots inside the flatnix sandbox,
  # 32-bit programs through the root's ld.so.cache (x86_64 only: multi-arch
  # FHS roots exist only there); see README.md.
  vm-fhs-env = mk ./fhs.nix { };
  # Steam in FHS mode (com.valvesoftware.Steam, Flathub permissions) and
  # pressure-vessel-shaped relaunches through Spawn (docs/spawn.md 10.4).
  # Needs Steam (unfree, from a second nixpkgs instance) and ~3 GiB guest RAM.
  vm-steam-fhs = mk ./steam.nix { };
  # 64-bit libraries of FHS roots (libXtst, as Steam's 64-bit client loads
  # through dlmopen) through the root's ld.so.cache: plain buildFHSEnv and
  # flatnix FHS mode, synthetic roots and Steam's.
  vm-fhs-libs = mk ./fhs-libs.nix { };
}
// pkgs.lib.optionalAttrs (home-manager != null) {
  # Home Manager as a NixOS module (useUserPackages) and standalone.
  vm-home-manager-nixos = mk ./home-manager.nix {
    inherit home-manager flatnixHomeModule;
    mode = "nixos";
  };
  vm-home-manager-standalone = mk ./home-manager.nix {
    inherit home-manager flatnixHomeModule;
    mode = "standalone";
  };
}
