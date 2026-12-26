- The warning about an `apps.<name>` entry of an app that only has a launcher
  no longer says "Keep the name of the entry" if the launcher knows only a name.
  That name can be wrong, and recipe mode refuses such an app. The warning now
  asks for the app as a package
  ([troubleshooting](docs/troubleshooting.md#an-entry-for-a-deferred-app)).
