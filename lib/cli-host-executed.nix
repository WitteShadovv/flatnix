# SPDX-License-Identifier: GPL-3.0-or-later
#
# The default of `protectHostExecuted` (security.flatnix.cli.<name> and
# lib.wrapCli; docs/cli-sandbox.md §2, §5.4): project-relative paths that
# common host programs run or obey by themselves, without the user asking,
# so that a tool that writes them gets code run outside its sandbox.
#
# This list is the one exception to the rule that flatnix encodes no knowledge
# of particular tools (§2). It is allowed because these are security-critical
# conventions of programs that run on the host, which the sandbox exists to
# protect, not configuration of the sandboxed tool. Keep it short: an entry
# belongs here only if a widespread host program executes code from that path
# on its own (from a shell prompt, on `cd`, or on any command in the project),
# and the path is that program's own configuration, not the content that the
# sandboxed tool is there to work on. For a coding agent "on its own" means at
# its start or while it works, without a question or after one question for
# the whole folder. A file whose commands the agent shows and asks about again
# when they change stays out (docs/cli-sandbox.md, "Project files of coding
# agents", has the sources).
#
# Each path is made read-only inside the sandbox when it exists at launch, at
# the project root and in up to 32 directories directly below it (§5.4). A
# missing one is not created or masked (that would leave a mount point in
# the user's project on the host), so the tool can create it (§4.3); when
# one appears while the tool runs, the launcher reports it after the
# sandbox has exited.
#
# Not on the list: Mercurial. `hg init` creates no `.hg/hgrc`, and hg also
# reads `.hg/hgrc-not-shared` and follows `.hg/sharedpath`, all files the
# tool can add; a read-only hgrc would protect almost nothing (§9.3).
[
  # git: the repository configuration (core.fsmonitor, core.pager,
  # core.sshCommand, core.hooksPath, aliases, filter and diff drivers) is
  # obeyed by every git command, including the one a prompt runs on `cd`;
  # config.worktree too, with extensions.worktreeConfig. Hooks run on
  # commit, merge, checkout and push. When `.git` is a file (a linked
  # worktree or a submodule), the file itself is made read-only.
  ".git/config"
  ".git/config.worktree"
  ".git/hooks"
  # A main repository has no commondir; git takes its configuration and
  # hooks from the directory a commondir names. Read-only when present (a
  # linked worktree's git directory has one), reported when it appears.
  ".git/commondir"
  # direnv: runs .envrc on `cd` (once allowed, or at once under a
  # whitelisted prefix); .direnv holds environments that direnv extensions
  # load from cache without a new `direnv allow`, and the bin directories
  # that `layout` puts on PATH.
  ".envrc"
  ".direnv"

  # Coding agents, started on the host in the same project. A sandboxed agent
  # that adds a hook here runs it outside with the next session there.
  #
  # Claude Code: `hooks`, `env` and helper commands (apiKeyHelper, statusLine)
  # in the settings run after one trust question for the folder, or for a
  # directory above it, and without any under `claude -p`. Copilot CLI reads
  # the hooks of both files too. The local file has the same hooks. Claude
  # Code also saves permissions there, which let the next session on the host
  # run commands without asking, so it is on the list although saving one
  # fails inside (security-tradeoffs.md 8.1 shows how to drop it).
  # .claude/hooks holds the scripts that the settings name.
  ".claude/settings.json"
  ".claude/settings.local.json"
  ".claude/hooks"
  # A folder in .claude/skills can be a plugin, whose hooks run when a session
  # starts. Skills, subagents and commands also bring hooks and approve
  # commands of their own, and the agent picks them by itself.
  ".claude/skills"
  ".claude/agents"
  ".claude/commands"
  # The servers that Claude Code's desktop app starts to check a change. The
  # rest of .claude stays writable: plans, memory and rules hold no commands,
  # and the checkouts in .claude/worktrees are too deep for this list.
  ".claude/launch.json"
  # MCP servers are commands. `claude -p` and Copilot CLI in a trusted folder
  # start them without a question.
  ".mcp.json"
  # Codex: MCP servers in config.toml start in a trusted project. It asks
  # again when the definition of a hook changes, which does not hold the
  # script it names. The whole directory, which Codex's own sandbox can keep
  # read-only too.
  ".codex"
  # Gemini CLI: MCP servers and tools.discoveryCommand in settings.json, and
  # hook scripts, after at most one trust question for the folder.
  ".gemini"
  # Grok Build, the documentation of which now also describes Cursor. Its
  # desktop app runs project hooks in a trusted workspace, and the trust
  # question is off by default. The commands in worktrees.json run in each new
  # worktree. The app asks about an MCP server, but the terminal program also
  # starts those of .cursor/mcp.json, after one question for the folder. .grok
  # has the terminal program's own MCP servers, hooks and plugins.
  ".cursor/hooks.json"
  ".cursor/hooks"
  ".cursor/mcp.json"
  ".cursor/worktrees.json"
  ".grok"
  # Copilot CLI: hooks (files here, and in copilot/settings.json), MCP and
  # language servers, and custom agents with hooks and servers of their own,
  # after one trust question for the folder.
  ".github/hooks"
  ".github/copilot"
  ".github/mcp.json"
  ".github/lsp.json"
  ".github/agents"
  # opencode: starts the MCP servers of its configuration and loads the
  # plugins in .opencode, without a question.
  "opencode.json"
  "opencode.jsonc"
  ".opencode"
]
