/* SPDX-License-Identifier: GPL-3.0-or-later */
/* flatnix VM test (vm-fhs-env): a 32-bit program without RPATH whose
 * interpreter is /lib/ld-linux.so.2; it finds libc and libz only through
 * the FHS root's ld.so.cache. */
#include <stdio.h>
#include <sys/utsname.h>
#include <unistd.h>
#include <zlib.h>

int
main (void)
{
  struct utsname u;
  if (uname (&u) != 0)
    return 2;
  printf ("{\"ptr\": %u, \"zlib\": \"%s\", \"pid\": %ld, \"machine\": \"%s\"}\n",
          (unsigned)sizeof (void *), zlibVersion (), (long)getpid (), u.machine);
  return 0;
}
