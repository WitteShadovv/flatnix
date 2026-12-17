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
# and the path is not ordinary project content that tools are expected to
# edit.
#
# Each path is made read-only inside the sandbox when it exists at launch. A
# missing one is not created or masked (that would leave a mount point in
# the user's project on the host), so the tool can create it (§4.3). Only
# paths at the project root are covered, not repositories below it (§5.4).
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
  # direnv: runs .envrc on `cd` (once allowed, or at once under a
  # whitelisted prefix); .direnv holds environments that direnv extensions
  # load from cache without a new `direnv allow`, and the bin directories
  # that `layout` puts on PATH.
  ".envrc"
  ".direnv"
]
