# Media

The logo, the social preview, and the demo files the README and the docs
show. The demo files are the real output of flatnix, made by a script in
this repository; none is edited by hand.

| File | What it is |
| --- | --- |
| `logo-light.svg` | Wordmark for light backgrounds. Text is outlined, so no font is needed to view it. |
| `logo-dark.svg` | The same for dark backgrounds. |
| `social-preview.png` | 1280×640 image for the repository's social preview (link cards). |
| `src/` | Sources. Edit these, not the generated files. |
| `render.sh` | `docs/media/render.sh`: regenerates the files above from `src/`. |
| `demo.gif` | The README's animation: a terminal runs a few commands, then GNOME Calculator opens sandboxed next to its permissions. Made by `just demo` (`scripts/media-demo`, the `vm-demo` VM test); see [How `demo.gif` is made](#how-demogif-is-made). |
| `demo.png` | A still from `demo.gif`: the reads and the report, before Calculator opens. The same. |
| `demo.txt` | The terminal's text in `demo.gif`. The same. |
| `report-excerpt.txt`, `show-permissions.txt` | Demo output of flatnix's own tools, made by `scripts/media` (`just media`). |

## How `demo.gif` is made

[`tests/vm/demo.nix`](../../tests/vm/demo.nix) boots a NixOS VM with
flatnix on, GNOME Calculator, GNOME Text Editor and the foot terminal, in
the headless sway session of the VM tests (1280×800, software rendering).
It creates `~/.ssh/id_ed25519` for the test user `alice` as a one-line
test file, not a key. foot then runs a fixed script that prints each
command before it runs it; the output is the commands' own:

- `cat ~/.ssh/id_ed25519` in the terminal, which flatnix leaves
  unsandboxed (terminals are built-in excludes);
- the same `cat` inside GNOME Calculator's sandbox and inside GNOME Text
  Editor's (whose Flathub permissions grant the whole host), through
  `flatpak run --user --command=bash`, which flatnix's `flatpak` shim
  serves for flatnix apps with the profile the app's own launcher uses,
  looked up in flatnix's app index (`--user` first, because the shim runs a bare
  `run --command=…` only as a line a portal wrote)
  ([The `flatpak` shim](../desktop-integration.md#the-flatpak-shim));
- the report's lines for GNOME Text Editor;
- on a cleared screen, `gnome-calculator`, whose window sway floats at
  the right, and `flatnix info org.gnome.Calculator --show-permissions`.

Both apps are started once before the recording (`flatpak run --user
--command=true`), so that the launcher's one-time notice about an app's
first start, which says that its settings start empty, is not in it. The
Calculator read ends in `; echo "exit status $?"`, so that bash itself
exits with 0: otherwise the launcher, which cannot tell a command's error
from an app that failed to start, adds its start-failure advice.

grim captures the screen about twice a second, and ffmpeg turns the
frames into a GIF at the screen's size that shows each frame for as long
as it was on screen (about 37 seconds), and takes a still of the screen
before it clears it for Calculator (`demo.png`). The test fails unless what the captions say
holds: the host read prints the file, the read in GNOME Calculator's
sandbox fails with "No such file or directory", the read in Text Editor's
prints it, the report marks Text Editor "not meaningfully sandboxed",
Calculator's window opens, `flatnix info` prints its permissions, and the
launcher printed nothing of its own. `demo.txt` is the terminal's transcript, without its colour codes.

Nothing runs on a real desktop or reads a real home directory. To make
them again (needs KVM; the build takes a while the first time):

```sh
just demo
```

## Regenerate the logo and the preview

```sh
docs/media/render.sh
```

It needs Nix with flakes. It takes `resvg`, `usvg` and the Inter font
from this flake's pinned nixpkgs and ignores the fonts installed on your
machine, so for one `flake.lock` a fresh render should match the
committed files. Nothing checks this automatically.

## Use in Markdown

```html
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/logo-dark.svg">
  <img alt="flatnix" src="docs/media/logo-light.svg" width="270">
</picture>
```

GitHub picks the `<source>` that matches the reader's theme. Viewers that
ignore `<picture>` show the `<img>` fallback, the light logo, whose dark
text is hard to read on a dark page.

The social preview cannot be set through the GitHub API. A maintainer
uploads `social-preview.png` under Settings → General → Social preview.

## Licence and names

The mark and wordmark are original artwork made of plain shapes. They are
under GPL-3.0-or-later, like the rest of the repository (see
[REUSE.toml](../../REUSE.toml)). Their text is outlined from the Inter
font, © The Inter Project Authors, under the SIL Open Font License 1.1
(<https://github.com/rsms/inter>).

The other projects named in the images are named only to say what this one
works with. This project is not affiliated with or endorsed by Flathub,
Flatpak, bubblewrap or the NixOS Foundation.
