/* SPDX-License-Identifier: GPL-3.0-or-later */
/* flatnix VM test (vm-spawn): a library a Spawn caller names in LD_PRELOAD,
 * LD_AUDIT and GCONV_PATH. Its constructor leaves a canary file in /tmp:
 * /tmp/flatnix-spawn-preload-<pid> when it runs in the host's root (no
 * /.flatpak-info), /tmp/flatnix-spawn-preload-in-<pid> inside a sandbox.
 * The host canary must never appear (the caller's environment reaches
 * only the payload); the in-sandbox one shows that the payload loaded it,
 * so the test can fire. la_version makes it a valid audit module too. */
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>

unsigned int
la_version (unsigned int version)
{
  return version;
}

__attribute__ ((constructor)) static void
vmtest_spawn_preload (void)
{
  char path[64];
  int in_sandbox = access ("/.flatpak-info", F_OK) == 0;
  int fd;

  snprintf (path, sizeof path, "/tmp/flatnix-spawn-preload-%s%ld", in_sandbox ? "in-" : "",
            (long)getpid ());
  fd = open (path, O_WRONLY | O_CREAT | O_CLOEXEC, 0644);
  if (fd >= 0)
    close (fd);
}
