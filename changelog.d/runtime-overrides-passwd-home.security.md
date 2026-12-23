- `runtimeOverrides`: the user's override directory is now
  `~/.local/share/flatnix/overrides` below the home directory of the user
  database (passwd), whatever `$HOME` and `$XDG_DATA_HOME` say. It used to
  follow the launch's `$XDG_DATA_HOME`. When a terminal set another
  `$XDG_DATA_HOME` than the desktop session (in a shell start-up file, for
  example), a terminal launch masked only its own directory. An app with
  home access could then write a file into the directory that the next
  desktop or portal launch read, and grant itself more. Every launch now
  masks the one directory that is read. Flatpak's user directory is now
  hidden below the passwd home as well as at `$XDG_DATA_HOME/flatpak`. So
  are `~/.var/app` and `~/.var/cli` below the passwd home when `$HOME`
  points elsewhere. Only configurations with `runtimeOverrides = true`
  read override files; the masks apply to every launch.
  **Migration:** if you keep override files under another
  `$XDG_DATA_HOME`, a launch now warns `runtime overrides: not applying
  <file>` and names the directory that is read. Check that you wrote each
  file, since an app may have written it, then move it there
  ([security-tradeoffs.md 4.7](docs/security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)).
