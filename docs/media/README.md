# Media

The logo, the social preview, and the demo output the docs show.

| File | What it is |
| --- | --- |
| `logo-light.svg` | Wordmark for light backgrounds. Text is outlined, so no font is needed to view it. |
| `logo-dark.svg` | The same for dark backgrounds. |
| `social-preview.png` | 1280×640 image for the repository's social preview (link cards). |
| `src/` | Sources. Edit these, not the generated files. |
| `render.sh` | `docs/media/render.sh`: regenerates the files above from `src/`. |
| `report-excerpt.txt`, `show-permissions.txt` | Demo output of flatnix's own tools, made by `scripts/media` (`just media`). |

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
