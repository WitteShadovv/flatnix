# SPDX-License-Identifier: GPL-3.0-or-later
#
# The options of an `apps.<name>` entry, one row each. wrapPackage.nix takes
# from here the entry with nothing set, how two entries become one (`a` from
# the configuration, `b` from the arguments of wrapPackage or mkProfile, or
# the original's and a variant's) and what the builder gets. The builder has
# a table of its own (APP_OPTIONS in mkprofile/flatnix_mkprofile/wrap.py).
# CONTRIBUTING.md, "Adding a per-app option", lists the other places.
{ lib }:
let
  kind = default: merge: {
    inherit default merge;
    isDefault = v: v == default;
  };
  # `b` if it is set
  last = kind null (a: b: if b != null then b else a);
  # on if one of them is on. `!v` refuses a value that is not a boolean
  any = kind false (a: b: a || b) // {
    isDefault = v: !v;
  };
  append = kind [ ] (a: b: a ++ b);
  union = kind [ ] (a: b: lib.unique (a ++ b));
  # name by name, `b` wins
  update = kind { } (a: b: a // b);
  # The builder gets it only when it is set. For every option newer than the
  # first release, so that it changes no wrapper that does not use it.
  whenSet = row: row // { onlyWhenSet = true; };
in
{
  appId = last;
  enable = kind true (a: b: a && b);
  permissions = append;
  replacePermissions = any;
  extraBinds = append;
  environment = update;
  envPassthrough = union;
  # null, here and below: not set. Then the value for all apps counts if there
  # is one, else the default
  spawn = last;
  chromiumSandbox = last;
  hostTheming = last;
  x11 = last;
  landlock = last;
  ioUring = last;
  # opt-in only (architecture.md 6.7)
  dynamicLauncher = any;
  # opt-in only, never set by flatnix (docs/apps.md, "Firefox-based browsers")
  allowUserNamespaces = any;
  # docs/security-tradeoffs.md 4.2
  acknowledgedBroadGrants = whenSet union;
  # docs/security-tradeoffs.md 4.14
  strictness = whenSet last;
  # docs/configuration.md, "Ephemeral runs" and "Resource limits"
  ephemeral = whenSet any;
  limits = whenSet update;
  # docs/configuration.md, "Network control" and "Audio: playback only"
  network = whenSet last;
  audio = whenSet last;
  notifyBlocked = whenSet last;
}
