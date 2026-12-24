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
| `demo.mp4` | The demo video (about 80 s, 1280×912): five scenes with title cards, captions and red marks. Made by `just demo`; see [The demo](#the-demo). |
| `demo.webp` | The same as an animated WebP, which the README shows. |
| `demo.png` | Its poster: scene 2, the sandboxed GNOME Calculator after a calculation, with its marks. |
| `demo.txt` | The terminal's text in the demo: each command and its output. |
| `report-excerpt.txt`, `show-permissions.txt` | Demo output of flatnix's own tools, made by `scripts/media` (`just media`). |

## The demo

`demo.mp4` and `demo.webp` show one story in five scenes, for someone who
has not used flatnix: what goes wrong without a sandbox, what flatnix
changes, why, where it stops, and how to close that gap. Each scene opens
with a title card; during the scene a caption band above the screen says
what is happening and why it matters, and red marks point at the lines
and windows the caption is about.

### Storyboard

Captions here are short forms; the exact text is `STORY` in
[`scripts/media-demo-render`](../../scripts/media-demo-render), and the
commands are in [`tests/vm/demo.nix`](../../tests/vm/demo.nix).

| # | Scene | What the screen shows | What the caption says | Marked |
| --- | --- | --- | --- | --- |
| – | Title | "flatnix: Flathub's sandbox for the apps you install from nixpkgs" | – | – |
| 1 | The problem | `cat ~/.ssh/id_ed25519` in the terminal prints a test file that stands in for an SSH key. GNOME Text Editor as nixpkgs ships it (its store path, not flatnix's wrapper) opens it. | Apps from nixpkgs run as you and can read every file you can; this one runs unsandboxed. | the printed line; the store path; the editor's window |
| 2 | With flatnix | A shell inside GNOME Calculator's sandbox (`flatpak run --command=bash`, flatnix's `flatpak` command) reads the same file: "No such file or directory". Calculator itself opens, sandboxed, and `12×7=` typed into it gives 84. | The file isn't there inside the sandbox; the app still works. | `--command=bash`; the error; Calculator's window |
| 3 | Why it can't see the file | `flatnix info org.gnome.Calculator --show-permissions`, then `--file-access ~/.ssh`: `hidden`. | IPC and network, a window, the GPU; no `filesystems=` line. ~/.ssh is hidden. | the `[Context]` block; `hidden` |
| 4 | Honest limits | The same read inside GNOME Text Editor's sandbox prints the file: its Flathub permissions grant `host`. `flatnix report` flags it and suggests `--nofilesystem=host`. | A sandbox is only as tight as Flathub's permissions, and flatnix says so. | the printed line; the `CHECK`; the suggested fix |
| 5 | Fix it | `cat fix.nix`: `security.flatnix.apps.gnome-text-editor.permissions = [ "--nofilesystem=host" ];`. A switch to the system built with it, whose output lists `- filesystems=host` (narrowed). The read inside Text Editor's sandbox fails. | One line of Nix narrows one app. | the line; the removed grant; the error |
| – | Next | How to try it in a VM; `security.flatnix.enable = true;`; a footnote on what is real and what is added | – | – |

### What is real and what is added

Every frame of the screen is a screenshot of the VM. The renderer adds
the title cards, the caption band, the red marks (and a darker screen
around them), a zoom per scene (scene 3's text is shown larger), and it
replays the typing of each short command (longer ones appear at once):
the screenshot is taken once the command is printed, before it runs, and
the renderer uncovers that line from left to right. Commands then run at
once; pauses are the renderer's.

Things to know when watching it:

- The key is a one-line test file, not a key, in the home directory of
  the VM's test user `alice`.
- `flatpak run --user --command=bash <app>` is flatnix's `flatpak` shim
  (no Flatpak is installed): it starts bash with the profile the app's own
  launcher uses ([The `flatpak` shim](../desktop-integration.md#the-flatpak-shim)).
  The `|| true` keeps bash's own status 0, so that the launcher does not
  add its advice for apps that fail to start; `cat`'s own error stays.
- Both apps are started once before the recording, so that the
  launcher's one-time first-start notice is not in it.
- Scene 1's editor is the nixpkgs package itself, run by its store path;
  on a system with flatnix the `gnome-text-editor` on your PATH is
  wrapped.
- Scene 5 does not run `nixos-rebuild`: the system with the extra line is
  built with the VM (a NixOS specialisation), and the script switches to
  it with its `switch-to-configuration test`, which is the last step of
  `nixos-rebuild switch`.
- The calculation is typed into Calculator's window with `wtype`; the
  test reads the result back from the screenshot the video shows, with
  tesseract (OCR).

### What the test checks

The test that takes the screenshots fails unless what the captions say
holds:

- the terminal is not sandboxed (no `/.flatpak-info`) and its read
  prints the file; the nixpkgs editor's process has no `/.flatpak-info`
  and the host's `/` as its root, and its window's title is the file's
  name;
- a shell started like the demo's reads (`flatpak run --command=bash`)
  is in a sandbox of that app (its `/.flatpak-info` names the app), for
  Calculator and for Text Editor before and after the fix;
- the read in Calculator's sandbox fails with "No such file or
  directory"; every Calculator process has a `/.flatpak-info`; tesseract
  reads `12×7 = 84` in its window in the screenshot;
- Calculator's permissions are `shared=ipc;network;`,
  `sockets=fallback-x11;wayland;` and `devices=dri;`, with no
  `filesystems=` line, and `--file-access ~/.ssh` says `hidden`;
- both apps' permissions come from Flathub (`source=flathub` in the
  report), and Text Editor's `--filesystem=host` is Flathub's grant;
- the read in Text Editor's sandbox prints the file, and the report says
  "not meaningfully sandboxed: host" and "add --nofilesystem=host";
- `fix.nix` is that one line in a module, the switch exits 0, calls Text
  Editor's change "narrowed" and lists `filesystems=host` as removed, and after it the read in
  Text Editor's sandbox fails;
- the demo script printed no errors of its own, and the launcher printed
  no notice.

Not checked: the general statements in the captions and title cards
(that apps from nixpkgs run as you and could read any file (true of every
process that runs as you; the test shows the editor's root is the host's;
that apps get a sandbox from their Flathub permissions, shown here for
two apps), and the end card's instructions.

The renderer fails if a mark's text is not where the terminal said it is
(it checks the rows of each output against the terminal's cursor
position).

### How it is made

[`tests/vm/demo.nix`](../../tests/vm/demo.nix) boots a NixOS VM with
flatnix on, GNOME Calculator, GNOME Text Editor and the foot terminal
(DejaVu Sans Mono, 15 pt), in the headless sway session of the VM tests
(1280×800, software rendering). foot runs a fixed script. For each
command it records the terminal's cursor row (the terminal's answer to a
cursor-position query) and asks for two screenshots, one with the command
printed and one with its output; it also records the terminal's cell size
(its answer to `CSI 16 t`). A loop in the session takes each screenshot
with grim, and sway's window tree with it. The test copies them out.

[`scripts/media-demo-render`](../../scripts/media-demo-render) (Python
and Pillow) then turns them into frames: marks on terminal text are boxes
of cells, computed from the recorded row, the column of the text in the
command's output and the cell size; marks on windows are the window's
rectangle from sway's tree. ffmpeg encodes `demo.mp4` (H.264, 25 fps);
Pillow writes `demo.webp`. Captions use Inter, the terminal on the end
card DejaVu Sans Mono, both from this flake's pinned nixpkgs.

Nothing runs on a real desktop or reads a real home directory. To make
them again (needs KVM; the build takes a while the first time):

```sh
just demo
```

To change only the storyboard (captions, timing, marks) without the VM,
keep the screenshots once and render from them:

```sh
FLATNIX_DEMO_KEEP=/tmp/demo-capture just demo
FLATNIX_DEMO_CAPTURE=/tmp/demo-capture FLATNIX_DEMO_CONTACT=/tmp/contact.png just demo
```

`FLATNIX_DEMO_CONTACT` also writes a contact sheet: the last frame of
every shot, with its caption, for reviewing the story at a glance.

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
