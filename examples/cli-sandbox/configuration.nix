# SPDX-License-Identifier: MIT-0
#
# Sandboxes for command-line tools: a tool that acts on its own (a coding
# agent, say) sees one project directory and a private home, and nothing
# else of yours.
#
# A NixOS module (flatnix's module imported, as in ../nixos/configuration.nix);
# `security.flatnix.cli` works the same in Home Manager. CLI sandboxes are
# opt-in and work whether or not `security.flatnix.enable` is set.
#
# What it shows:
# - `cli.agent`: the programs of a package become sandboxed wrappers on PATH.
#   Run in a project directory, the tool sees that directory read-write at
#   its real path, its own home ~/.var/cli/agent (where it keeps its
#   configuration and login), the network, and the extra programs listed;
#   no other file of your home, no session bus, display, sound, GPU, SSH
#   agent or Nix daemon. After a rebuild, `cd ~/src/project && opencode` starts
#   it sandboxed. Your home directory, `/`, `/tmp` and system directories
#   are refused as a project (exit status 125): run it in a project;
# - `cli.dev`: a sandbox without a package, for `flatnix-shell`:
#     flatnix-shell -s dev ~/src/project
#   opens a shell in it (a lightweight dev container).
#
# Limits (docs/cli-sandbox.md, "What the tool can still do"):
# - the project is writable, and programs on your host may run what the tool
#   writes there by themselves: version-control hooks and configuration, a
#   `.envrc` that direnv loads. flatnix makes the well-known files at the
#   project root read-only (`protectHostExecuted`), and in repositories one
#   level below it while there are at most 32 of them; no list covers
#   everything, and deeper repositories are not covered;
# - with `network = true` the tool can reach anything on the network, the
#   services listening on your own loopback (127.0.0.1) included, and, where
#   Landlock is not used (kernels before 6.12), the host's abstract Unix
#   sockets, an X server's among them. It can send whatever it can read:
#   the project and its own home with its login.
#   `networkMode = "no-loopback"` takes the loopback away (a private network
#   namespace through pasta, which flatnix brings);
# - the grant `allowNixDaemon` (not set here) lets the tool build and
#   download through the host's Nix daemon: a way out to the network even
#   without `network`, and the whole /nix/store in view.
#
# The package is an example: use the tool you want to confine. Apart from the
# `protectHostExecuted` list, flatnix knows nothing about any tool;
# everything comes from the options below.
#
# `flatnix report` lists each sandbox with its grants (this example, with the
# nixpkgs it was checked with):
#
#   === cli sandboxes (security.flatnix.cli) ===
#   org.flatnix.cli.agent  opencode-2.5.0  network, home ~/.var/cli/agent
#   org.flatnix.cli.dev  (shell only)  home ~/.var/cli/dev
{ pkgs, ... }:
{
  security.flatnix.cli = {
    agent = {
      package = pkgs.opencode; # any package with programs in bin/
      network = true;
      # what the tool may run inside the sandbox
      extraPackages = [
        pkgs.git
        pkgs.ripgrep
      ];
      # host variables passed in by name: replace the placeholder with the
      # one your tool reads its API key from (a key passed in is the tool's
      # to send anywhere)
      envPassthrough = [ "EXAMPLE_API_KEY" ];
    };

    # No package, no grants: a shell with the project, a private home and a
    # loopback of its own only. `allowNixDaemon = true;` would let it run
    # `nix develop` and `nix build`; the module then warns, for the reasons
    # under "Limits" above.
    dev = { };
  };
}
