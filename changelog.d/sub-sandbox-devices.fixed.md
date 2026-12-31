- A helper sandbox that an app such as a Chromium browser starts below its own
  gets `/dev/ntsync` if the host has it. It also gets the machine ID of a host
  that has it only in `/var/lib/dbus/machine-id`. With `devices=all` it
  starts on a host where `/dev/shm` is a link to `/run/shm`. (spawn.md 5.2)
  Every app with `devices=all` can now write to `/dev/shm` on such a host.
