/*
 * flatnix-seccomp-gen: emit Flatpak's sandbox seccomp filter as a BPF blob
 * suitable for `bwrap --seccomp FD`.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Derived from Flatpak (https://github.com/flatpak/flatpak), which is
 * LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
 * by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
 *
 * This is a faithful port of setup_seccomp() from Flatpak:
 *
 *   upstream:  https://github.com/flatpak/flatpak
 *   file:      common/flatpak-run.c  (setup_seccomp, ~line 1988)
 *   commit:    7f83d9ed987b3bc00aeff005cca4ff7df09f635a  (2026-12-03)
 *   helper:    common/flatpak-syscalls-private.h copied verbatim from the
 *              same commit (fallback __NR_* numbers for new syscalls).
 *
 * Copyright (C) 2014-2026 Red Hat, Inc. and Flatpak contributors
 * (original code, LGPL-2.1-or-later); port for flatnix.
 *
 * Everything that determines the generated BPF -- the syscall blocklist,
 * argument filters, errno values, order of rule insertion, architecture
 * handling, and the socket family allowlist -- is kept identical to the
 * upstream function. Only the GLib/GError plumbing was replaced with plain
 * C and the FlatpakBwrap fd hand-off was replaced by writing to a file/stdout.
 *
 * When updating, diff upstream's setup_seccomp() against the pinned commit
 * above and port the changes here; see ../README.md for the mapping table.
 *
 * Usage:
 *   flatnix-seccomp-gen [--devel] [--multiarch] [--bluetooth] [--canbus]
 *                       [--arch ARCH] [--personality-linux32]
 *                       [--no-native-arch] [--output FILE] [--pfc]
 *
 * Additions that are NOT in upstream (all off by default, so default output
 * is byte-identical to Flatpak's):
 *   --no-native-arch  drops the generating machine's arch from the filter
 *                     after the target arch was added, so a filter generated
 *                     on the build machine during cross-compilation matches
 *                     the one the target machine would generate itself.
 *   unknown --arch    values are rejected (upstream silently falls back to a
 *                     native-only filter).
 *   --userns          leaves out exactly the blocklist rules for unshare,
 *                     mount, umount, umount2, pivot_root, chroot and
 *                     clone(CLONE_NEWUSER), so that a nested bubblewrap can
 *                     start (flatnix cli sandboxes with allowUserNamespaces).
 *                     setns, clone3, the new mount API, TIOCSTI/TIOCLINUX
 *                     and the socket families stay blocked. Adds rules
 *                     that refuse netfilter configuration:
 *                     socket(AF_NETLINK, *, NETLINK_NETFILTER) with
 *                     EAFNOSUPPORT, and setsockopt() of the x_tables
 *                     replace and add-counters options (SOL_IP, SOL_IPV6)
 *                     with EPERM. Not with a 32-bit arch in the filter
 *                     (multiarch: i386 or arm), like the socket family
 *                     rules. Refuses io_uring_setup, io_uring_enter and
 *                     io_uring_register with ENOSYS (multiarch included),
 *                     because seccomp does not see the requests submitted
 *                     through an io_uring ring.
 *   --nsnomount       leaves out only the rules for unshare, chroot and
 *                     clone(CLONE_NEWUSER): the app can create namespaces
 *                     and chroot, as a browser's own sandbox does, but
 *                     mount, umount, umount2 and pivot_root stay blocked
 *                     with everything --userns keeps, and the same
 *                     netfilter and io_uring rules (GUI apps with
 *                     apps.<name>.allowUserNamespaces). Excludes --userns.
 *   --no-io-uring     writes a different, flatnix-only filter instead of
 *                     Flatpak's: default ALLOW, and io_uring_setup,
 *                     io_uring_enter and io_uring_register return ENOSYS.
 *                     The launcher stacks it on top of one of the filters
 *                     above (bwrap --add-seccomp-fd) for
 *                     hardening.ioUring = "deny". It always covers the
 *                     multiarch compat arch, and other arches are left to
 *                     the filter below it (bad-arch action ALLOW).
 */

#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <getopt.h>
#include <limits.h>
#include <sched.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <sys/ioctl.h>
#include <sys/personality.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <linux/netlink.h>

#include "flatpak-syscalls-private.h"

#include <seccomp.h>

#ifndef TIOCLINUX
#define TIOCLINUX 0x541C
#endif

#define N_ELEMENTS(a) (sizeof (a) / sizeof ((a)[0]))

/* Mirror of the FlatpakRunFlags bits that setup_seccomp() looks at. */
enum
{
  RUN_FLAG_DEVEL = 1 << 0,
  RUN_FLAG_MULTIARCH = 1 << 1,
  RUN_FLAG_BLUETOOTH = 1 << 2,
  RUN_FLAG_CANBUS = 1 << 3,
  /* flatnix-only (not a Flatpak flag): leave out the rules that block
   * creating user and mount namespaces, for cli sandboxes with
   * allowUserNamespaces (docs/cli-sandbox.md 5.10). */
  FLATNIX_FLAG_USERNS = 1 << 16,
  /* flatnix-only: like FLATNIX_FLAG_USERNS, but the mount syscalls stay
   * blocked (GUI apps with apps.<name>.allowUserNamespaces: namespaces
   * and chroot for the app's own sandbox, no mounts). Both flatnix-only
   * flags also refuse netfilter configuration (end of setup_seccomp()). */
  FLATNIX_FLAG_NSNOMOUNT = 1 << 17,
  /* flatnix-only: the stacked io_uring filter, not a Flatpak filter at all
   * (none of the rules above, see the header comment). */
  FLATNIX_FLAG_NO_IO_URING = 1 << 18,
};

/* Default --arch: Flatpak passes the app's arch, which for normal apps is
 * the userspace arch Flatpak was built for (flatpak_get_arch()). */
#if defined(__x86_64__)
#define DEFAULT_ARCH "x86_64"
#elif defined(__i386__)
#define DEFAULT_ARCH "i386"
#elif defined(__aarch64__)
#define DEFAULT_ARCH "aarch64"
#elif defined(__arm__)
#define DEFAULT_ARCH "arm"
#else
#define DEFAULT_ARCH NULL
#endif

static const uint32_t seccomp_x86_64_extra_arches[] = {
  SCMP_ARCH_X86,
  0,
};

#ifdef SCMP_ARCH_AARCH64
static const uint32_t seccomp_aarch64_extra_arches[] = { SCMP_ARCH_ARM, 0 };
#endif

static int verbose = 0;

/* Port of flatpak_seccomp_strerror() */
static const char *
seccomp_strerror (int negative_errno)
{
  if (negative_errno >= 0)
    return "Non-negative error value from libseccomp?";
  if (negative_errno <= INT_MIN)
    return "Out of range error value from libseccomp?";

  switch (negative_errno)
    {
    case -EDOM:
      return "Architecture specific failure";

    case -EFAULT:
      return "Internal libseccomp failure (unknown syscall?)";

    case -ECANCELED:
      return "System failure beyond the control of libseccomp";
    }

  return strerror (-negative_errno);
}

static int fail (const char *fmt, ...) __attribute__ ((format (printf, 1, 2)));

static int
fail (const char *fmt, ...)
{
  va_list ap;
  fputs ("flatnix-seccomp-gen: ", stderr);
  va_start (ap, fmt);
  vfprintf (stderr, fmt, ap);
  va_end (ap);
  fputc ('\n', stderr);
  return 0;
}

static inline void
cleanup_seccomp (void *p)
{
  scmp_filter_ctx *pp = (scmp_filter_ctx *)p;

  if (*pp)
    seccomp_release (*pp);
}

/* libseccomp's PFC exporter writes through stdio and ignores write errors,
 * so render it into a memfd first and copy it out with checked writes.
 * (Debug output only; not part of the upstream port.) */
static int
export_pfc_checked (scmp_filter_ctx seccomp, int out_fd)
{
  char buf[65536];
  ssize_t n;
  int r;
  int mfd = memfd_create ("flatnix-seccomp-pfc", MFD_CLOEXEC);

  if (mfd < 0)
    return fail ("memfd_create: %s", strerror (errno));

  r = seccomp_export_pfc (seccomp, mfd);
  if (r != 0)
    {
      close (mfd);
      return fail ("Failed to export pfc: %s", seccomp_strerror (r));
    }

  if (lseek (mfd, 0, SEEK_SET) < 0)
    {
      close (mfd);
      return fail ("lseek: %s", strerror (errno));
    }

  while ((n = read (mfd, buf, sizeof buf)) != 0)
    {
      char *p = buf;

      if (n < 0)
        {
          if (errno == EINTR)
            continue;
          close (mfd);
          return fail ("read: %s", strerror (errno));
        }
      while (n > 0)
        {
          ssize_t w = write (out_fd, p, n);
          if (w < 0)
            {
              if (errno == EINTR)
                continue;
              close (mfd);
              return fail ("Failed to write pfc: %s", strerror (errno));
            }
          p += w;
          n -= w;
        }
    }

  close (mfd);
  return 1;
}

static int
export_filter (scmp_filter_ctx seccomp, int out_fd, int pfc)
{
  int r;

  if (pfc)
    return export_pfc_checked (seccomp, out_fd);

  r = seccomp_export_bpf (seccomp, out_fd);
  if (r != 0)
    return fail ("Failed to export bpf: %s", seccomp_strerror (r));

  return 1;
}

/* flatnix --no-io-uring: the rules of the stacked filter. io_uring runs
 * operations (opening files, creating sockets, ...) that seccomp cannot
 * see, so argument rules of the filter below it do not apply to them.
 * ENOSYS looks like a kernel built without io_uring, which libraries
 * handle best. */
static int
add_no_io_uring_rules (scmp_filter_ctx seccomp)
{
  static const int io_uring_syscalls[] = {
    SCMP_SYS (io_uring_setup),
    SCMP_SYS (io_uring_enter),
    SCMP_SYS (io_uring_register),
  };
  size_t i;
  int r;

  for (i = 0; i < N_ELEMENTS (io_uring_syscalls); i++)
    {
      r = seccomp_rule_add (seccomp, SCMP_ACT_ERRNO (ENOSYS), io_uring_syscalls[i], 0);
      /* Unlike Flatpak's blocklist, an unknown syscall (EFAULT, see
       * setup_seccomp()) is an error here: these three rules are the whole
       * filter, and without them it would allow everything while the
       * launcher reports io_uring as denied. */
      if (r < 0)
        return fail ("Failed to block syscall %d: %s", io_uring_syscalls[i], seccomp_strerror (r));
    }
  return 1;
}

/* Port of setup_seccomp(). Returns 1 on success, 0 on failure. */
static int
setup_seccomp (int out_fd, int pfc, const char *arch, unsigned long allowed_personality,
               unsigned int run_flags, int no_native_arch)
{
  int multiarch = (run_flags & RUN_FLAG_MULTIARCH) != 0;
  int devel = (run_flags & RUN_FLAG_DEVEL) != 0;
  int userns = (run_flags & FLATNIX_FLAG_USERNS) != 0;
  int nsnomount = (run_flags & FLATNIX_FLAG_NSNOMOUNT) != 0;
  int no_io_uring = (run_flags & FLATNIX_FLAG_NO_IO_URING) != 0;

  __attribute__ ((cleanup (cleanup_seccomp))) scmp_filter_ctx seccomp = NULL;

  struct
  {
    int scall;
    int errnum;
    struct scmp_arg_cmp *arg;
  } syscall_blocklist[] = {
    /* Block dmesg */
    { SCMP_SYS (syslog), EPERM },
    /* Useless old syscall */
    { SCMP_SYS (uselib), EPERM },
    /* Don't allow disabling accounting */
    { SCMP_SYS (acct), EPERM },
    /* Don't allow reading current quota use */
    { SCMP_SYS (quotactl), EPERM },

    /* Don't allow access to the kernel keyring */
    { SCMP_SYS (add_key), EPERM },
    { SCMP_SYS (keyctl), EPERM },
    { SCMP_SYS (request_key), EPERM },

    /* Scary VM/NUMA ops */
    { SCMP_SYS (move_pages), EPERM },
    { SCMP_SYS (mbind), EPERM },
    { SCMP_SYS (get_mempolicy), EPERM },
    { SCMP_SYS (set_mempolicy), EPERM },
    { SCMP_SYS (migrate_pages), EPERM },

    /* Don't allow subnamespace setups: */
    { SCMP_SYS (unshare), EPERM },
    { SCMP_SYS (setns), EPERM },
    { SCMP_SYS (mount), EPERM },
    { SCMP_SYS (umount), EPERM },
    { SCMP_SYS (umount2), EPERM },
    { SCMP_SYS (pivot_root), EPERM },
    { SCMP_SYS (chroot), EPERM },
#if defined(__s390__) || defined(__s390x__) || defined(__CRIS__)
    /* Architectures with CONFIG_CLONE_BACKWARDS2: the child stack
     * and flags arguments are reversed so the flags come second */
    { SCMP_SYS (clone), EPERM, &SCMP_A1 (SCMP_CMP_MASKED_EQ, CLONE_NEWUSER, CLONE_NEWUSER) },
#else
    /* Normally the flags come first */
    { SCMP_SYS (clone), EPERM, &SCMP_A0 (SCMP_CMP_MASKED_EQ, CLONE_NEWUSER, CLONE_NEWUSER) },
#endif

    /* Don't allow faking input to the controlling tty (CVE-2017-5226) */
    { SCMP_SYS (ioctl), EPERM, &SCMP_A1 (SCMP_CMP_MASKED_EQ, 0xFFFFFFFFu, (int)TIOCSTI) },
    /* In the unlikely event that the controlling tty is a Linux virtual
     * console (/dev/tty2 or similar), copy/paste operations have an effect
     * similar to TIOCSTI (CVE-2023-28100) */
    { SCMP_SYS (ioctl), EPERM, &SCMP_A1 (SCMP_CMP_MASKED_EQ, 0xFFFFFFFFu, (int)TIOCLINUX) },

    /* seccomp can't look into clone3()'s struct clone_args to check whether
     * the flags are OK, so we have no choice but to block clone3().
     * Return ENOSYS so user-space will fall back to clone().
     * (CVE-2021-41133; see also https://github.com/moby/moby/commit/9f6b562d) */
    { SCMP_SYS (clone3), ENOSYS },

    /* New mount manipulation APIs can also change our VFS. There's no
     * legitimate reason to do these in the sandbox, so block all of them
     * rather than thinking about which ones might be dangerous.
     * (CVE-2021-41133) */
    { SCMP_SYS (open_tree), ENOSYS },
    { SCMP_SYS (move_mount), ENOSYS },
    { SCMP_SYS (fsopen), ENOSYS },
    { SCMP_SYS (fsconfig), ENOSYS },
    { SCMP_SYS (fsmount), ENOSYS },
    { SCMP_SYS (fspick), ENOSYS },
    { SCMP_SYS (mount_setattr), ENOSYS },
  };

  struct
  {
    int scall;
    int errnum;
    struct scmp_arg_cmp *arg;
  } syscall_nondevel_blocklist[]
      = { /* Profiling operations; we expect these to be done by tools from outside
           * the sandbox.  In particular perf has been the source of many CVEs.
           */
          { SCMP_SYS (perf_event_open), EPERM },
          /* Don't allow you to switch to bsd emulation or whatnot */
          { SCMP_SYS (personality), EPERM, &SCMP_A0 (SCMP_CMP_NE, allowed_personality) },
          { SCMP_SYS (ptrace), EPERM }
        };
  /* Blocklist all but unix, inet, inet6 and netlink */
  struct
  {
    int family;
    unsigned int flags_mask;
  } socket_family_allowlist[] = {
    /* NOTE: Keep in numerical order */
    { AF_UNSPEC, 0 },
    { AF_LOCAL, 0 },
    { AF_INET, 0 },
    { AF_INET6, 0 },
    { AF_NETLINK, 0 },
    { AF_CAN, RUN_FLAG_CANBUS },
    { AF_BLUETOOTH, RUN_FLAG_BLUETOOTH },
  };
  int last_allowed_family;
  int r;
  size_t i;

  seccomp = seccomp_init (SCMP_ACT_ALLOW);
  if (!seccomp)
    return fail ("Initialize seccomp failed");

  /* flatnix --no-io-uring: an arch this filter does not list is decided by
   * the filter it is stacked on, which kills every arch it does not list
   * (x32 included). ALLOW here only keeps the decision with that filter;
   * it is not what protects against other arches. */
  if (no_io_uring)
    {
      r = seccomp_attr_set (seccomp, SCMP_FLTATR_ACT_BADARCH, SCMP_ACT_ALLOW);
      if (r != 0)
        return fail ("Failed to set the bad-arch action: %s", seccomp_strerror (r));
    }

  if (arch != NULL)
    {
      uint32_t arch_id = 0;
      const uint32_t *extra_arches = NULL;

      if (strcmp (arch, "i386") == 0)
        {
          arch_id = SCMP_ARCH_X86;
        }
      else if (strcmp (arch, "x86_64") == 0)
        {
          arch_id = SCMP_ARCH_X86_64;
          extra_arches = seccomp_x86_64_extra_arches;
        }
      else if (strcmp (arch, "arm") == 0)
        {
          arch_id = SCMP_ARCH_ARM;
        }
#ifdef SCMP_ARCH_AARCH64
      else if (strcmp (arch, "aarch64") == 0)
        {
          arch_id = SCMP_ARCH_AARCH64;
          extra_arches = seccomp_aarch64_extra_arches;
        }
#endif

      /* We only really need to handle arches on multiarch systems.
       * If only one arch is supported the default is fine */
      if (arch_id != 0)
        {
          /* This *adds* the target arch, instead of replacing the
             native one. This is not ideal, because we'd like to only
             allow the target arch, but we can't really disallow the
             native arch at this point, because then bubblewrap
             couldn't continue running. */
          r = seccomp_arch_add (seccomp, arch_id);
          if (r < 0 && r != -EEXIST)
            return fail ("Failed to add architecture to seccomp filter: %s", seccomp_strerror (r));

          /* flatnix --no-io-uring: always the compat arch as well, which
           * a multiarch filter below it allows. */
          if ((multiarch || no_io_uring) && extra_arches != NULL)
            {
              for (i = 0; extra_arches[i] != 0; i++)
                {
                  r = seccomp_arch_add (seccomp, extra_arches[i]);
                  if (r < 0 && r != -EEXIST)
                    return fail ("Failed to add multiarch architecture to seccomp filter: %s",
                                 seccomp_strerror (r));
                }
            }

          /* flatnix addition (not upstream): when generating for another
           * arch at build time, drop the build machine's arch so the result
           * matches what the target machine would produce natively. Must
           * happen before any rule is added. */
          if (no_native_arch && arch_id != seccomp_arch_native ())
            {
              r = seccomp_arch_remove (seccomp, SCMP_ARCH_NATIVE);
              if (r < 0)
                return fail ("Failed to remove native architecture from seccomp filter: %s",
                             seccomp_strerror (r));
            }
        }
    }

  if (no_io_uring)
    {
      if (!add_no_io_uring_rules (seccomp))
        return 0;
      return export_filter (seccomp, out_fd, pfc);
    }

  for (i = 0; i < N_ELEMENTS (syscall_blocklist); i++)
    {
      int scall = syscall_blocklist[i].scall;
      int errnum = syscall_blocklist[i].errnum;

      if (!(errnum == EPERM || errnum == ENOSYS))
        return fail ("internal error: bad errno %d", errnum);

      /* flatnix --userns: namespace creation for a nested sandbox */
      if (userns
          && (scall == SCMP_SYS (unshare) || scall == SCMP_SYS (mount) || scall == SCMP_SYS (umount)
              || scall == SCMP_SYS (umount2) || scall == SCMP_SYS (pivot_root)
              || scall == SCMP_SYS (chroot) || scall == SCMP_SYS (clone)))
        continue;

      /* flatnix --nsnomount: namespaces and chroot, no mounts */
      if (nsnomount
          && (scall == SCMP_SYS (unshare) || scall == SCMP_SYS (chroot)
              || scall == SCMP_SYS (clone)))
        continue;

      if (syscall_blocklist[i].arg)
        r = seccomp_rule_add (seccomp, SCMP_ACT_ERRNO (errnum), scall, 1,
                              *syscall_blocklist[i].arg);
      else
        r = seccomp_rule_add (seccomp, SCMP_ACT_ERRNO (errnum), scall, 0);

      /* EFAULT means "internal libseccomp error", but in practice we get
       * this for syscall numbers added via flatpak-syscalls-private.h
       * when trying to filter them on a non-native architecture, because
       * libseccomp cannot map the syscall number to a name and back to a
       * number for the non-native architecture. */
      if (r == -EFAULT)
        {
          if (verbose)
            fprintf (stderr, "Unable to block syscall %d: syscall not known to libseccomp?\n",
                     scall);
        }
      else if (r < 0)
        return fail ("Failed to block syscall %d: %s", scall, seccomp_strerror (r));
    }

  if (!multiarch)
    {
      /* modify_ldt is a historic source of interesting information leaks,
       * so it's disabled as a hardening measure.
       * However, it is required to run old 16-bit applications
       * as well as some Wine patches, so it's allowed in multiarch. */
      int scall = SCMP_SYS (modify_ldt);
      r = seccomp_rule_add (seccomp, SCMP_ACT_ERRNO (EPERM), scall, 0);

      /* See above for the meaning of EFAULT. */
      if (r == -EFAULT)
        {
          if (verbose)
            fprintf (stderr, "Unable to block syscall %d: syscall not known to libseccomp?\n",
                     scall);
        }
      else if (r < 0)
        return fail ("Failed to block syscall %d: %s", scall, seccomp_strerror (r));
    }

  if (!devel)
    {
      for (i = 0; i < N_ELEMENTS (syscall_nondevel_blocklist); i++)
        {
          int scall = syscall_nondevel_blocklist[i].scall;
          int errnum = syscall_nondevel_blocklist[i].errnum;

          if (!(errnum == EPERM || errnum == ENOSYS))
            return fail ("internal error: bad errno %d", errnum);

          if (syscall_nondevel_blocklist[i].arg)
            r = seccomp_rule_add (seccomp, SCMP_ACT_ERRNO (errnum), scall, 1,
                                  *syscall_nondevel_blocklist[i].arg);
          else
            r = seccomp_rule_add (seccomp, SCMP_ACT_ERRNO (errnum), scall, 0);

          /* See above for the meaning of EFAULT. */
          if (r == -EFAULT)
            {
              if (verbose)
                fprintf (stderr, "Unable to block syscall %d: syscall not known to libseccomp?\n",
                         scall);
            }
          else if (r < 0)
            return fail ("Failed to block syscall %d: %s", scall, seccomp_strerror (r));
        }
    }

  /* Socket filtering doesn't work on e.g. i386, so ignore failures here
   * However, we need to user seccomp_rule_add_exact to avoid libseccomp doing
   * something else: https://github.com/seccomp/libseccomp/issues/8 */
  last_allowed_family = -1;
  for (i = 0; i < N_ELEMENTS (socket_family_allowlist); i++)
    {
      int family = socket_family_allowlist[i].family;
      int disallowed;

      if (socket_family_allowlist[i].flags_mask != 0
          && (socket_family_allowlist[i].flags_mask & run_flags)
                 != socket_family_allowlist[i].flags_mask)
        continue;

      for (disallowed = last_allowed_family + 1; disallowed < family; disallowed++)
        {
          /* Blocklist the in-between valid families */
          seccomp_rule_add_exact (seccomp, SCMP_ACT_ERRNO (EAFNOSUPPORT), SCMP_SYS (socket), 1,
                                  SCMP_A0 (SCMP_CMP_EQ, disallowed));
        }
      last_allowed_family = family;
    }
  /* Blocklist the rest */
  seccomp_rule_add_exact (seccomp, SCMP_ACT_ERRNO (EAFNOSUPPORT), SCMP_SYS (socket), 1,
                          SCMP_A0 (SCMP_CMP_GE, last_allowed_family + 1));

  /* flatnix --userns/--nsnomount (not upstream): in a network namespace of
   * its own the process holds CAP_NET_ADMIN, which reaches the kernel's
   * packet filter configuration. Refuse its interfaces: netlink protocol
   * NETLINK_NETFILTER (nf_tables and the other nfnetlink subsystems) and
   * the x_tables replace and add-counters socket options of iptables,
   * ip6tables, arptables and ebtables. Each needs CAP_NET_ADMIN, so a
   * process without a network namespace of its own loses nothing; nested
   * bubblewrap and browser sandboxes configure their namespace through
   * NETLINK_ROUTE only.
   *
   * The arguments are ints: compare the low 32 bits only, as for TIOCSTI,
   * or a raw system call with high bits set would pass. Added like the
   * socket family rules above, with seccomp_rule_add_exact and the result
   * ignored: with a 32-bit arch in the filter (multiarch: i386 or arm)
   * libseccomp cannot express them for socketcall() and leaves them out for
   * every arch.
   *
   * seccomp does not see the requests submitted through an io_uring ring:
   * IORING_OP_SOCKET opens the same netlink socket and IORING_OP_URING_CMD
   * sets the same socket options. Refuse io_uring itself with ENOSYS, as
   * clone3() above, so that callers fall back to plain system calls. These
   * are plain system calls on every arch, so the rules hold with multiarch
   * too, and a failure to add them is an error. */
  if (userns || nsnomount)
    {
      static const int io_uring_syscalls[] = {
        SCMP_SYS (io_uring_setup),
        SCMP_SYS (io_uring_enter),
        SCMP_SYS (io_uring_register),
      };
      static const struct
      {
        int level;
        int optname;
      } xt_set_opts[] = {
        { SOL_IP, 64 },   /* IPT_SO_SET_REPLACE */
        { SOL_IP, 65 },   /* IPT_SO_SET_ADD_COUNTERS */
        { SOL_IP, 96 },   /* ARPT_SO_SET_REPLACE */
        { SOL_IP, 97 },   /* ARPT_SO_SET_ADD_COUNTERS */
        { SOL_IP, 128 },  /* EBT_SO_SET_ENTRIES */
        { SOL_IP, 129 },  /* EBT_SO_SET_COUNTERS */
        { SOL_IPV6, 64 }, /* IP6T_SO_SET_REPLACE */
        { SOL_IPV6, 65 }, /* IP6T_SO_SET_ADD_COUNTERS */
      };

      for (i = 0; i < N_ELEMENTS (io_uring_syscalls); i++)
        {
          r = seccomp_rule_add (seccomp, SCMP_ACT_ERRNO (ENOSYS), io_uring_syscalls[i], 0);
          if (r < 0)
            return fail ("Failed to block syscall %d: %s", io_uring_syscalls[i],
                         seccomp_strerror (r));
        }

      r = seccomp_rule_add_exact (seccomp, SCMP_ACT_ERRNO (EAFNOSUPPORT), SCMP_SYS (socket), 2,
                                  SCMP_A0 (SCMP_CMP_MASKED_EQ, 0xFFFFFFFFu, AF_NETLINK),
                                  SCMP_A2 (SCMP_CMP_MASKED_EQ, 0xFFFFFFFFu, NETLINK_NETFILTER));
      if (r < 0 && verbose)
        fprintf (stderr, "socket(AF_NETLINK, NETLINK_NETFILTER) not filtered: %s\n",
                 seccomp_strerror (r));
      for (i = 0; i < N_ELEMENTS (xt_set_opts); i++)
        {
          r = seccomp_rule_add_exact (
              seccomp, SCMP_ACT_ERRNO (EPERM), SCMP_SYS (setsockopt), 2,
              SCMP_A1 (SCMP_CMP_MASKED_EQ, 0xFFFFFFFFu, xt_set_opts[i].level),
              SCMP_A2 (SCMP_CMP_MASKED_EQ, 0xFFFFFFFFu, xt_set_opts[i].optname));
          if (r < 0 && verbose)
            fprintf (stderr, "setsockopt(%d, %d) not filtered: %s\n", xt_set_opts[i].level,
                     xt_set_opts[i].optname, seccomp_strerror (r));
        }
    }

  return export_filter (seccomp, out_fd, pfc);
}

static void
usage (FILE *f)
{
  fputs ("Usage: flatnix-seccomp-gen [OPTION...]\n"
         "Write Flatpak's sandbox seccomp filter (BPF) for `bwrap --seccomp FD`.\n"
         "\n"
         "  --devel                Allow perf_event_open, ptrace, personality (flatpak --devel)\n"
         "  --multiarch            Allow 32-bit compat arch and modify_ldt (--allow=multiarch)\n"
         "  --bluetooth            Allow AF_BLUETOOTH sockets (--allow=bluetooth)\n"
         "  --canbus               Allow AF_CAN sockets (--allow=canbus)\n"
         "  --userns               flatnix only: allow unshare, mount, umount(2), pivot_root,\n"
         "                         chroot and clone(CLONE_NEWUSER) (nested sandboxes)\n"
         "  --nsnomount            flatnix only: allow unshare, chroot, clone(CLONE_NEWUSER);\n"
         "                         mount, umount(2), pivot_root stay blocked (not with --userns)\n"
         "  --no-io-uring          flatnix only: instead of Flatpak's filter, the filter that is\n"
         "                         stacked on it: io_uring_setup, io_uring_enter and\n"
         "                         io_uring_register return ENOSYS, nothing else (only with\n"
         "                         --arch, --no-native-arch, -o, --pfc, -v)\n"
         "  --arch ARCH            App arch: x86_64, i386, aarch64, arm, or 'none' (default: "
         "compiled-for arch)\n"
         "  --personality-linux32  Allowed personality is PER_LINUX32 instead of PER_LINUX\n"
         "  --no-native-arch       Drop this machine's arch from the filter (cross generation;\n"
         "                         needs --arch other than 'none')\n"
         "  -o, --output FILE      Write to FILE instead of stdout\n"
         "  --pfc                  Write human-readable PFC instead of BPF (debugging)\n"
         "  -v, --verbose          Report syscalls libseccomp could not resolve\n"
         "  -h, --help             Show this help\n",
         f);
}

int
main (int argc, char **argv)
{
  enum
  {
    OPT_DEVEL = 256,
    OPT_MULTIARCH,
    OPT_BLUETOOTH,
    OPT_CANBUS,
    OPT_ARCH,
    OPT_LINUX32,
    OPT_PFC,
    OPT_NO_NATIVE,
    OPT_USERNS,
    OPT_NSNOMOUNT,
    OPT_NO_IO_URING
  };
  static const struct option longopts[] = {
    { "devel", no_argument, NULL, OPT_DEVEL },
    { "multiarch", no_argument, NULL, OPT_MULTIARCH },
    { "bluetooth", no_argument, NULL, OPT_BLUETOOTH },
    { "canbus", no_argument, NULL, OPT_CANBUS },
    { "userns", no_argument, NULL, OPT_USERNS },
    { "nsnomount", no_argument, NULL, OPT_NSNOMOUNT },
    { "no-io-uring", no_argument, NULL, OPT_NO_IO_URING },
    { "arch", required_argument, NULL, OPT_ARCH },
    { "personality-linux32", no_argument, NULL, OPT_LINUX32 },
    { "no-native-arch", no_argument, NULL, OPT_NO_NATIVE },
    { "output", required_argument, NULL, 'o' },
    { "pfc", no_argument, NULL, OPT_PFC },
    { "verbose", no_argument, NULL, 'v' },
    { "help", no_argument, NULL, 'h' },
    { NULL, 0, NULL, 0 },
  };
  unsigned int flags = 0;
  const char *arch = DEFAULT_ARCH;
  const char *output = NULL;
  unsigned long pers = PER_LINUX;
  int pfc = 0;
  int no_native_arch = 0;
  int out_fd = STDOUT_FILENO;
  int c;

  while ((c = getopt_long (argc, argv, "o:vh", longopts, NULL)) != -1)
    {
      switch (c)
        {
        case OPT_DEVEL:
          flags |= RUN_FLAG_DEVEL;
          break;
        case OPT_MULTIARCH:
          flags |= RUN_FLAG_MULTIARCH;
          break;
        case OPT_BLUETOOTH:
          flags |= RUN_FLAG_BLUETOOTH;
          break;
        case OPT_CANBUS:
          flags |= RUN_FLAG_CANBUS;
          break;
        case OPT_USERNS:
          flags |= FLATNIX_FLAG_USERNS;
          break;
        case OPT_NSNOMOUNT:
          flags |= FLATNIX_FLAG_NSNOMOUNT;
          break;
        case OPT_NO_IO_URING:
          flags |= FLATNIX_FLAG_NO_IO_URING;
          break;
        case OPT_ARCH:
          if (strcmp (optarg, "none") == 0)
            arch = NULL;
          else if (strcmp (optarg, "x86_64") == 0 || strcmp (optarg, "i386") == 0
                   || strcmp (optarg, "aarch64") == 0 || strcmp (optarg, "arm") == 0)
            arch = optarg;
          else
            {
              fprintf (stderr,
                       "flatnix-seccomp-gen: unknown --arch '%s' (expected x86_64, i386, aarch64, "
                       "arm or none)\n",
                       optarg);
              return 2;
            }
          break;
        case OPT_NO_NATIVE:
          no_native_arch = 1;
          break;
        case OPT_LINUX32:
          pers = PER_LINUX32;
          break;
        case OPT_PFC:
          pfc = 1;
          break;
        case 'o':
          output = optarg;
          break;
        case 'v':
          verbose = 1;
          break;
        case 'h':
          usage (stdout);
          return 0;
        default:
          usage (stderr);
          return 2;
        }
    }
  if (optind != argc)
    {
      usage (stderr);
      return 2;
    }
  if ((flags & FLATNIX_FLAG_USERNS) && (flags & FLATNIX_FLAG_NSNOMOUNT))
    {
      fputs ("flatnix-seccomp-gen: --userns and --nsnomount exclude each other\n", stderr);
      return 2;
    }
  if ((flags & FLATNIX_FLAG_NO_IO_URING)
      && ((flags & ~(unsigned int)FLATNIX_FLAG_NO_IO_URING) != 0 || pers != PER_LINUX))
    {
      fputs ("flatnix-seccomp-gen: --no-io-uring writes the stacked filter; it takes no filter "
             "flags (--devel, --multiarch, --bluetooth, --canbus, --userns, --nsnomount, "
             "--personality-linux32)\n",
             stderr);
      return 2;
    }
  if (no_native_arch && arch == NULL)
    {
      fputs ("flatnix-seccomp-gen: --no-native-arch requires --arch x86_64|i386|aarch64|arm\n",
             stderr);
      return 2;
    }

  if (output != NULL && strcmp (output, "-") != 0)
    {
      out_fd = open (output, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
      if (out_fd < 0)
        {
          fprintf (stderr, "flatnix-seccomp-gen: %s: %s\n", output, strerror (errno));
          return 1;
        }
    }
  else if (!pfc && isatty (STDOUT_FILENO))
    {
      fputs ("flatnix-seccomp-gen: refusing to write binary BPF to a terminal (use -o FILE)\n",
             stderr);
      return 1;
    }

  if (!setup_seccomp (out_fd, pfc, arch, pers, flags, no_native_arch))
    return 1;

  if (out_fd != STDOUT_FILENO && close (out_fd) != 0)
    {
      fprintf (stderr, "flatnix-seccomp-gen: %s: %s\n", output, strerror (errno));
      return 1;
    }

  return 0;
}
