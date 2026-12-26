- Apps with a nested persistent directory such as `.java/.userPrefs` keep
  their data there. Before, it was lost on exit if your home had no `.java`.
- A nested persistent directory such as `.config/foo` now keeps its data if
  `~/.config` is a link and the app has no access to where it leads. Before, the
  app wrote to a directory that was gone after it exited.
