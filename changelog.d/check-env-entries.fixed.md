- `flatnix check` and `flatnix doctor` no longer report a desktop entry of your
  own whose `Exec` sets variables with `env` before the sandboxed program. If
  an entry in `~/.local/share` does start an app without the sandbox,
  `flatnix doctor` names that file in its advice.
