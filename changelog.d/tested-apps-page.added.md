- `docs/tested-apps.md`: Flathub's 100 most installed apps with a plain
  verdict each (starts, starts with warnings, known issue, not sandboxed by
  default, fails without flatnix too, not tested) and what each warning
  means. `scripts/app-matrix tested-apps` (`just tested-apps`) renders it
  from `tests/apps/expected.json`. `just hygiene` fails when it is out of
  date.
- `docs/faq.md`: questions on the project's status, what the sandbox
  protects against, Flathub's permissions on nixpkgs builds, broad grants,
  the microphone, permission changes, and common problems.
- `docs/comparison.md`: a plain-nixpkgs baseline, a threat model table, a
  maintenance cost table, and "where the others are stronger" moved up.
