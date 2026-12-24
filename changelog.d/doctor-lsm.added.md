- `flatnix doctor` has a `Linux security modules` item: SELinux's mode, the
  SELinux context it runs in, and AppArmor's state, read only from kernel
  interfaces. It warns when SELinux is enforcing and the login is confined
  (`staff_t`, `user_t`), where the policy may refuse steps of bwrap's
  sandbox. A failed start with status 1 under such a login names SELinux and
  `sudo ausearch -m avc -c bwrap` when nothing else matched
  ([docs/troubleshooting.md](docs/troubleshooting.md#selinux-and-apparmor)).
