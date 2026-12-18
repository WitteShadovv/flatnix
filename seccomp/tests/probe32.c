// SPDX-License-Identifier: GPL-3.0-or-later
//
// i386 syscall probe for the flatnix seccomp filter tests (run.sh): the
// probes of probe.py whose result a multiarch filter must decide for the
// i386 ABI as well, made through `int $0x80`. Freestanding (no C library):
// built with -m32 -static -nostdlib and run on an x86_64 kernel with IA-32
// emulation, under each *multiarch*.bpf.
//
// Prints one line per probe, "<name> <result>", where result is "ok" or the
// errno name, with the names of probe.py so that run.sh can compare the
// two. Every probe is harmless whether or not it is permitted.

#define NR_exit 1
#define NR_fork 2
#define NR_write 4
#define NR_waitpid 7
#define NR_mount 21
#define NR_ioctl 54
#define NR_umount2 52
#define NR_pivot_root 217
#define NR_exit_group 252
#define NR_unshare 310
#define NR_io_uring_setup 425
#define NR_io_uring_enter 426
#define NR_io_uring_register 427
#define NR_clone3 435

#define CLONE_NEWUSER 0x10000000
#define CLONE_NEWNS 0x00020000
#define TIOCSTI 0x5412
#define TIOCLINUX 0x541C

// built without PIC (probe32.nix), so ebx is free for the first argument
static long
sys (long nr, long a, long b, long c, long d, long e)
{
  long r;
  __asm__ volatile ("int $0x80"
                    : "=a"(r)
                    : "0"(nr), "b"(a), "c"(b), "d"(c), "S"(d), "D"(e)
                    : "memory");
  return r;
}

static long
len (const char *s)
{
  long n = 0;
  while (s[n])
    n++;
  return n;
}

static void
put (const char *s)
{
  sys (NR_write, 1, (long)s, len (s), 0, 0);
}

static const char *
errname (long r)
{
  static char buf[16];
  switch (-r)
    {
    case 1:
      return "EPERM";
    case 2:
      return "ENOENT";
    case 5:
      return "EIO";
    case 9:
      return "EBADF";
    case 12:
      return "ENOMEM";
    case 13:
      return "EACCES";
    case 14:
      return "EFAULT";
    case 16:
      return "EBUSY";
    case 20:
      return "ENOTDIR";
    case 22:
      return "EINVAL";
    case 25:
      return "ENOTTY";
    case 38:
      return "ENOSYS";
    }
  long n = -r, i = sizeof buf - 1;
  buf[i] = 0;
  do
    buf[--i] = '0' + n % 10;
  while ((n /= 10) && i > 1);
  buf[--i] = 'E';
  return buf + i;
}

static void
line (const char *name, const char *res)
{
  put (name);
  put (" ");
  put (res);
  put ("\n");
}

static void
report (const char *name, long r)
{
  line (name, r < 0 && r > -4096 ? errname (r) : "ok");
}

// In a child: a new user and mount namespace first, where the process holds
// the capabilities mount, umount2 and pivot_root check; with NULL paths they
// fail with EFAULT when the filter lets them through (probe.py in_new_ns).
static void
in_new_ns (const char *name, long nr)
{
  long pid = sys (NR_fork, 0, 0, 0, 0, 0);
  if (pid == 0)
    {
      long r = sys (NR_unshare, CLONE_NEWUSER | CLONE_NEWNS, 0, 0, 0, 0);
      if (r < 0)
        {
          put (name);
          put (" unshare_");
          put (errname (r));
          put ("\n");
        }
      else
        {
          report (name, sys (nr, 0, 0, 0, 0, 0));
        }
      sys (NR_exit, 0, 0, 0, 0, 0);
    }
  if (pid < 0)
    {
      line (name, "EXC:fork");
      return;
    }
  sys (NR_waitpid, pid, 0, 0, 0, 0);
}

// unshare(CLONE_NEWUSER) in a child, so that this process stays where it is.
static void
unshare_newuser (void)
{
  long pid = sys (NR_fork, 0, 0, 0, 0, 0);
  if (pid == 0)
    {
      report ("unshare_NEWUSER", sys (NR_unshare, CLONE_NEWUSER, 0, 0, 0, 0));
      sys (NR_exit, 0, 0, 0, 0, 0);
    }
  sys (NR_waitpid, pid, 0, 0, 0, 0);
}

void
_start (void)
{
  in_new_ns ("ns_mount", NR_mount);
  in_new_ns ("ns_umount2", NR_umount2);
  in_new_ns ("ns_pivot_root", NR_pivot_root);
  unshare_newuser ();
  report ("clone3", sys (NR_clone3, 0, 0, 0, 0, 0));
  // on fd -1: EBADF when the filter lets the request through, its EPERM
  // otherwise (conclusive, unlike a terminal, where the kernel itself may
  // refuse TIOCSTI)
  report ("ioctl_TIOCSTI", sys (NR_ioctl, -1, TIOCSTI, 0, 0, 0));
  report ("ioctl_TIOCLINUX", sys (NR_ioctl, -1, TIOCLINUX, 0, 0, 0));
  // NULL parameters and fd -1, so no ring is ever set up: the kernel's own
  // error when permitted, ENOSYS from the flatnix-only userns variants and
  // under the stacked no-io-uring.bpf
  report ("io_uring_setup", sys (NR_io_uring_setup, 1, 0, 0, 0, 0));
  report ("io_uring_enter", sys (NR_io_uring_enter, -1, 0, 0, 0, 0));
  report ("io_uring_register", sys (NR_io_uring_register, -1, 0, 0, 0, 0));
  sys (NR_exit_group, 0, 0, 0, 0, 0);
  for (;;)
    ;
}
