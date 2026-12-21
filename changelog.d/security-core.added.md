- Docs: `docs/security-core.md` names the security-critical core, the
  files that decide what a sandboxed app can reach, with what each one
  decides, the invariants per area and the size in lines of code (about
  38,000 at the time of writing, generated Flathub data left out). `just
  security-core` prints the current sizes, and `just hygiene` fails when
  a file under `launcher/src/`, `lib/`, `modules/`, `seccomp/` or `db/`
  is not listed as core or outside it,
  or when the page's sizes drift far from the measured ones.
