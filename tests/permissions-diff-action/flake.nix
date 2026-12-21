# SPDX-License-Identifier: GPL-3.0-or-later
#
# A configuration repository in miniature for the permissions-diff action's
# workflow (.github/workflows/permissions-diff-action.yml): its "configuration"
# is the manifest in sys.json, which the workflow replaces between two
# commits. No inputs, so nothing is fetched.
{
  outputs = _: {
    sys = builtins.toFile "flatnix-permissions.json" (builtins.readFile ./sys.json);
  };
}
