- `flatnix-permissions-diff`, the activation notice and the
  permissions-diff GitHub Action now report an app whose sandbox
  disappears while its package stays installed (it was excluded, an
  update made flatnix pass it through unwrapped, or flatnix stopped
  wrapping it) as `SANDBOX REMOVED` (`unsandboxed` in `--json`), listed
  first and counted as a widening: `--exit-code` exits 1 and
  `fail-on-widen` fails the job. Before, it was only "removed", like an
  uninstalled app. The permissions manifest lists the installed packages
  that have no sandbox (`unsandboxed`) and each app's `pname`. Only the
  newer manifest needs the list: compared with a new manifest written by
  an older flatnix, a removal stays "removed".
