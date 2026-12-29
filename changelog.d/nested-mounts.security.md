- If a directory that you share with an app lies inside another shared one, the
  launcher compares it with what it opened before the app runs. It does the same
  for `extraBinds` with `mode = "dev"`. Up to 0.4.0 another program that can write
  to the outer directory, such as a second sandboxed app, could replace a directory
  while the app started. The app could then get a different directory of yours. Now
  the app does not start in that case, and the message says to start it again. You
  are affected if one of these is true:
  - An app has a grant or bind inside another one, such as `~/Documents` and
    `~/Documents/work`. It does not matter whether they are read-only.
  - An app has an `extraBinds` entry with `mode = "dev"` whose source is not in
    `/dev`.
  - An app may start sub-sandboxes (`apps.<name>.spawn`). Chromium and Electron
    apps in zypak mode may do that by default.
- An app with `apps.<name>.network = "no-loopback"` or `"no-lan"` never runs if the
  launcher is killed before it has connected the network.
