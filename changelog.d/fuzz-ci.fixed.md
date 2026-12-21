- A non-ASCII character in a `/proc/net/tcp6` address no longer makes the
  launcher's X11 TCP check panic.
- `flatnix-permissions-diff` reports a `cli` setting whose old and new
  values mean the same (an absent switch and its default) as neither
  widened nor narrowed.
- An AppStream metainfo or MIME file whose XML declaration names an
  encoding Python's XML parser cannot read no longer fails the wrapper's
  build: the metainfo gives no IDs and the MIME file is refused.
- `host-reset/` (or `host-reset/.`) as a filesystem in app metadata, an
  override or finish-args is refused like `host-reset` instead of
  granting `host` read-write; Flatpak grants nothing for it. The wrapper's
  build no longer fails on it.
