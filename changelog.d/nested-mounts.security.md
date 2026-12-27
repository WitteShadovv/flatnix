- An app no longer gets another directory of yours when a program replaces a
  directory while the app starts. You are affected if an app has a grant or bind
  inside another writable one, such as `~/Documents` and `~/Documents/work`, or if
  an app may start sub-sandboxes (`apps.<name>.spawn`). The launcher now compares
  such mounts with what it opened before the app runs. If one is not in its place,
  the app does not start and the message says to start it again.
