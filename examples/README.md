# Examples

Small configurations to copy from. Each file says what it shows and,
where there is one, what it costs, and most show the `flatnix info` or report output they gave.
flatnix's CI evaluates every one of them (the `examples` and
`template-home-manager` checks), so they keep working with the current
options.

| File | What it shows |
|---|---|
| [`nixos/configuration.nix`](nixos/configuration.nix) | The NixOS module: two GUI apps, a terminal and a terminal program. Each app gets its own Flathub permissions, and the terminal stays unsandboxed. One of the apps keeps Flathub's whole-file-system grant. |
| [`narrowing/configuration.nix`](narrowing/configuration.nix) | A per-app override that takes such a grant away and gives back one folder, with what that breaks. |
| [`home-manager/home.nix`](home-manager/home.nix) | Home Manager: `home.packages`, and an `xdg.desktopEntries` entry of your own that runs in the app's sandbox. |
| [`flake/flake.nix`](flake/flake.nix) | Where the input and the modules go in a flake: a NixOS system and a standalone Home Manager configuration. |
| [`cli-sandbox/configuration.nix`](cli-sandbox/configuration.nix) | A sandbox for a command-line tool such as a coding agent: one project directory, a private home, none of your other files. Also a shell-only sandbox for `flatnix-shell`. |
| [`demo-vm/configuration.nix`](demo-vm/configuration.nix) | Not one to copy: the system that `nix run github:WitteShadovv/flatnix#demo-vm` boots, a throwaway VM with sway, a strict app, an app with Flathub's whole-host grant and a fake secret to compare them with. Its comment says what it takes (KVM, RAM, store space, the binary cache). |

To start a new configuration instead:

```sh
nix flake init -t github:WitteShadovv/flatnix                 # NixOS, bootable as a VM
nix flake init -t github:WitteShadovv/flatnix#home-manager    # standalone Home Manager
```

## Trying one

The NixOS files are modules. Copy the one you want next to your
`configuration.nix`, for example as `flatnix-apps.nix`, and add
`./flatnix-apps.nix` to `imports`, in a configuration that also imports
`flatnix.nixosModules.default` ([`flake/flake.nix`](flake/flake.nix) shows
where that goes). If your configuration is a flake in a git repository,
`git add` the new file: a flake does not see untracked files.

[`home-manager/home.nix`](home-manager/home.nix) is a Home Manager module:
add it to `imports` in your Home Manager configuration. With Home Manager
as a NixOS module, flatnix's NixOS module is all it needs; standalone, the
configuration also imports `flatnix.homeManagerModules.default`.
[`flake/flake.nix`](flake/flake.nix) is not copied whole: merge its parts
(1) to (3) into your own `flake.nix`.

Before you switch, build the report in your flake's directory (`<host>` is
the name under `nixosConfigurations`):

```sh
cat "$(nix build --no-link --print-out-paths .#nixosConfigurations.<host>.config.system.build.flatnixReport)/report.txt"
```

After `sudo nixos-rebuild switch --flake .#<host>`, `flatnix report` prints the same report, and
`flatnix info <appId> --show-permissions` what one app gets. The commands
here need flakes enabled (`nix-command flakes` in `experimental-features`);
for a configuration without flakes, see
[Without flakes](../docs/configuration.md#without-flakes).

## The outputs in the comments

The `flatnix info` and report output in the comments is real output, not
written by hand. It comes from wrappers built from these files with
flatnix's locked nixpkgs and its Flathub database snapshot of 2026-12-21,
and was printed by the `flatnix` command those systems install. With
another nixpkgs, or after Flathub changes an app's entry, your output can
differ. The report always shows what your own build does.

The apps were picked because nixpkgs and Flathub both have them, not as
recommendations. CI checks that each example evaluates without warnings or failed
assertions and that the apps it names reach flatnix's wrapper builder. It
does not build or start them, so the outputs in the comments are not
re-checked. The VM tests under [`../tests/vm`](../tests/vm) start apps for
flatnix itself.

More: [configuration](../docs/configuration.md) for every option,
[the first hour](../docs/first-hour.md) from installing to undoing,
[CLI sandboxes](../docs/cli-sandbox.md) for the threat model of the CLI
example.
