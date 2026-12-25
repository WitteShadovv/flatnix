- Each wrapper is checked once more after its build, by a small program that
  shares no code with the builder. It warns in the build log about programs,
  desktop entries, systemd units and other launch files that would start
  outside the sandbox without being in the report. Builds do not fail on it
  yet ([docs/security-core.md](docs/security-core.md#310-the-check-of-a-finished-wrapper)).
