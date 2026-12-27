- CLI sandboxes: `protectHostExecuted` now also covers the project files from
  which coding agents run commands. A sandboxed agent could add a hook to
  `.claude/settings.json`, and the next agent started in that project without
  a sandbox ran it on the host. The default list gains the settings, hooks,
  MCP servers and plugins of Claude Code, Codex, Gemini CLI, Grok Build and
  Cursor, Copilot CLI and opencode. They are read-only inside when they exist
  at launch, and reported at exit when they appear. What to know when you
  update:
  - Claude Code can't save an approval ("don't ask again") in an existing
    `.claude/settings.local.json` from inside the sandbox.
  - An agent can't write Claude Code skills, subagents or commands from inside
    the sandbox in a project that already has some. A folder in
    `.claude/skills` can be a plugin with hooks.
  - A symbolic link at one of the paths refuses the launch, as for `.envrc`. A
    linked `.claude/skills` is a common case. The message names the link and
    the entry to drop.
  - An entry with a `protectHostExecuted` list of its own keeps it, and the
    report names the new paths as writable.

  [Files your host runs by itself](docs/cli-sandbox.md#files-your-host-runs-by-itself-protecthostexecuted)
  has the list, the reasons and how to drop an entry.
- CLI sandboxes: the check at exit names the protected paths in a new
  directory, and no longer reports a directory without any of them. Such
  directories do not count towards the limit of 32 either.
