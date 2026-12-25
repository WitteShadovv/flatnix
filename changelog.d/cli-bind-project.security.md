- The paths of `protectHostExecuted` and `projectReadOnly` now stay read-only
  wherever a CLI sandbox shows the project. In 0.1.0 to 0.3.5 a read-write
  `binds` entry or `--filesystem` grant that held the project made them writable.
  An example is `~/src` for a tool started in `~/src/proj`. The tool could then
  change the git hooks that git runs on the host. Check the hooks of projects you
  used this way.
- The `readOnly` paths of a CLI bind stay read-only next to flatnix's override
  directory. In 0.3.0 to 0.3.5 a bind of `~/.local` left its `readOnly` paths
  below `share` writable.
- flatnix refuses your home directory and the app data in `~/.var` as the source
  of a bind and as a CLI project. It now does so also when `$HOME` is another
  directory. 0.1.0 to 0.3.5 checked only `$HOME`.
