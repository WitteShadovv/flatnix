# Examples

Small configurations to copy from. CI evaluates all of them, so they work with
the current options.

| File | What it shows |
|---|---|
| [`nixos/configuration.nix`](nixos/configuration.nix) | The NixOS module with two GUI apps, a terminal and a terminal program. One of the apps keeps Flathub's grant of the whole file system. |
| [`one-app/configuration.nix`](one-app/configuration.nix) | Only one browser is sandboxed and every other package stays as it is. |
| [`narrowing/configuration.nix`](narrowing/configuration.nix) | Taking such a grant away and giving back one folder, and what that breaks. |
| [`home-manager/home.nix`](home-manager/home.nix) | Home Manager with `home.packages` and an `xdg.desktopEntries` entry of your own that runs in the app's sandbox. |
| [`flake/flake.nix`](flake/flake.nix) | Where the input and the modules go in a flake, for NixOS and for standalone Home Manager. |
| [`cli-sandbox/configuration.nix`](cli-sandbox/configuration.nix) | A sandbox for a command-line tool such as a coding agent, with one project directory and a private home. Also a sandbox for `flatnix-shell`. |
| [`demo-vm/configuration.nix`](demo-vm/configuration.nix) | The demo VM below. Not meant for copying. |

To start a new configuration instead:

```sh
nix flake init -t github:WitteShadovv/flatnix                 # NixOS, bootable as a VM
nix flake init -t github:WitteShadovv/flatnix#home-manager    # standalone Home Manager
```

## Trying one

The NixOS files are modules. Copy the one you want next to your
`configuration.nix`, for example as `flatnix-apps.nix`, and add it to `imports`.
Your configuration also has to import `flatnix.nixosModules.default`, as in
[`flake/flake.nix`](flake/flake.nix). If it is a flake in a git repository, run
`git add` on the new file or Nix won't see it.

[`home-manager/home.nix`](home-manager/home.nix) goes into `imports` of your
Home Manager configuration. Standalone Home Manager also needs
`flatnix.homeManagerModules.default`.

Don't copy [`flake/flake.nix`](flake/flake.nix) whole. Merge its parts (1) to
(3) into your own `flake.nix`.

You can build the report before you switch. `<host>` is your name under
`nixosConfigurations`:

```sh
cat "$(nix build --no-link --print-out-paths .#nixosConfigurations.<host>.config.system.build.flatnixReport)/report.txt"
```

After the switch, `flatnix report` prints it. These commands need flakes. See
[Without flakes](../docs/configuration.md#without-flakes) if you don't use them.

The output in the comments comes from flatnix's locked nixpkgs and
its Flathub database of 2026-12-21, so yours can differ. CI doesn't re-check it
and doesn't start the apps. The VM tests in [`../tests/vm`](../tests/vm) start
apps.

## The demo VM

```sh
nix run github:WitteShadovv/flatnix#demo-vm
```

The VM logs in by itself as `demo` with the password `demo`. It starts sway and
a terminal. The terminal is not sandboxed. GNOME Calculator gets no files from
Flathub and GNOME Text Editor gets the whole host. `~/.ssh/id_ed25519` is a fake
key, so you can compare what each app sees. The
[comment in its configuration](demo-vm/configuration.nix) says what the VM
needs.

These are the commands the terminal lists. Lines that start with `#   ` are
output.

```sh
cat ~/.ssh/id_ed25519        # prints: this terminal is not sandboxed
#   FAKE KEY of the flatnix demo, not a real secret
flatnix info org.gnome.Calculator --file-access ~/.ssh
#   hidden
flatnix info org.gnome.TextEditor --file-access ~/.ssh
#   read-write
# `flatpak` is flatnix's stand-in command (no Flatpak is installed):
# it runs bash in GNOME Calculator's sandbox
flatpak run --user --command=bash org.gnome.Calculator \
  -c 'cat ~/.ssh/id_ed25519; echo "exit status $?"'
#   flatnix-run[org.gnome.Calculator]: warning: first start of org.gnome.Calculator in the sandbox: ...
#   cat: /home/demo/.ssh/id_ed25519: No such file or directory
#   exit status 1
# and in GNOME Text Editor's: its Flathub build is granted the whole host
flatpak run --user --command=bash org.gnome.TextEditor \
  -c 'cat ~/.ssh/id_ed25519; echo "exit status $?"'
#   flatnix-run[org.gnome.TextEditor]: warning: first start of org.gnome.TextEditor in the sandbox: ...
#   FAKE KEY of the flatnix demo, not a real secret
#   exit status 0
# (the first-start line comes once per app: where its settings live)
flatnix info org.gnome.Calculator --show-permissions
#   [Context]
#   shared=ipc;network;
#   sockets=fallback-x11;wayland;
#   devices=dri;
# what flatnix did with each package, and what needs a look
flatnix report | less
#   Summary: sandboxed 2 ...
#   CHECK: not meaningfully sandboxed: host reaches the raw session bus ...
gnome-calculator &           # the sandboxed apps themselves
gnome-text-editor &
```
