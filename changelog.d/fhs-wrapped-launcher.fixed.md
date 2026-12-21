- FHS mode: a `buildFHSEnv` launcher wrapped again with `wrapProgram`
  (makeWrapper or makeBinaryWrapper, as `appimageTools` packages that set
  or unset variables do, ProtonUp-Qt among them) no longer fails with
  status 127. The wrapper execs `bin/.<name>-wrapped`, a link to the
  package's bubblewrap script, which is not in the sandbox. The profile's
  new `fhs.launcherInits` maps each bubblewrap script to the init script
  its launcher runs instead, and the launcher puts a link to that init at
  the script's path. The link target is already in the closure; nothing
  else is exposed.
