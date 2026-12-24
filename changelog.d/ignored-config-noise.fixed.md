- The warning about configuration files a sandboxed app does not read
  names each file once (an app installed both by a `programs.<name>` option
  and in a package list printed its files twice), and leaves out
  placeholder files (`.keep`, `.gitkeep`, as in each Home Manager Firefox
  profile) and native-messaging host manifests (`native-messaging-hosts`,
  `NativeMessagingHosts`), such as those GNOME and Plasma write to
  `/etc/chromium` on every desktop with Chromium. Neither is a setting a
  grant would make the app use
  ([troubleshooting](docs/troubleshooting.md#a-sandboxed-app-ignores-my-configuration)).
