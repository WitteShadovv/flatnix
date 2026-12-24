<!--
Into `development` (CONTRIBUTING.md, Branches). A vulnerability? Do not
describe it here: see SECURITY.md.
-->

## What and why

<!-- What changes, why, and what a user notices. Link the issue it fixes. -->

## How it was tested

<!-- The unit or VM tests that show it works (`just test <name>`,
`just test-group <group>`), and what you ran by hand. For a bug, how that
test failed before the fix. -->

## Checklist

- [ ] Changelog: a fragment `changelog.d/<name>.<type>.md` for a change a
      user would notice (`CHANGELOG.md` itself is not edited,
      CONTRIBUTING.md, Changelog), or: not needed, because ...
- [ ] Tests: a unit test, or a VM test for anything that needs a real
      session (D-Bus, portals, Wayland, signals). `just check-changed` passes
- [ ] Documentation: the README, `docs/` and the option descriptions say
      what the code now does
- [ ] Security trade-off: a change to what a sandbox can reach, or a new
      choice for the owner, has an entry in
      `docs/security-tradeoffs/<NN>-<section>.md` (what, risk, default, who
      is affected, how to decide, recommended, evidence) and its line in the
      contents and the "At a glance" table of `docs/security-tradeoffs.md`,
      or this change has none
- [ ] New files have a licence: an SPDX header, or an annotation in
      `REUSE.toml`
