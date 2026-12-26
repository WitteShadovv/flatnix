- An app now starts if one of its persistent directories is a link in your home and
  a grant leads through the link. An example is `--persist=.config` with
  `--filesystem=~/.config/foo` when `~/.config` is a link.
