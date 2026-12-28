- Browsers that use Chromium's own Flatpak sandbox code, such as Vivaldi,
  start their sandboxed processes. They ask for the working directory
  `/app`, which flatnix apps do not have, and crashed at the start with
  "Can't chdir to /app". (spawn.md 5.5)
