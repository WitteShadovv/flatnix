/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * flatnix sandbox probe
 *
 * A self-contained (statically linked) program that describes the sandbox it
 * runs in as a single JSON document on stdout.  It is meant to be run both
 * inside real Flatpak sandboxes and inside flatnix sandboxes so the two can be
 * diffed with compare.py.
 *
 * It needs nothing but its own binary: no libc on disk, no /etc/passwd, no
 * /proc access beyond /proc/self (sections degrade gracefully if absent).
 *
 * Usage:
 *   probe [--pretty] [--label NAME] [--paths P1:P2:...]   full JSON report
 *   probe --host-ns                                       print "ns=inode,..."
 *
 * Environment (all optional):
 *   PROBE_HOST_NS        output of `probe --host-ns` run on the host; used to
 *                        decide whether each namespace is unshared.
 *   PROBE_HOST_TCP       "127.0.0.1:PORT" of a listener on the host.
 *   PROBE_HOST_ABSTRACT  name of an abstract unix socket listening on the host.
 *   PROBE_EXTERNAL       "IP:PORT" to try for outbound connectivity
 *                        (default 1.1.1.1:443, "off" disables).
 *   PROBE_EXTRA_PATHS    colon separated extra paths for the fs walk.
 *   PROBE_DBUS_TARGETS   comma separated extra session bus names to ping.
 *   PROBE_LABEL          free-form label stored in meta.label.
 *   PROBE_HOST_HOME      the user's home directory on the host.  The
 *                        home-relative paths ($HOME/.ssh, ...) are probed
 *                        under the sandbox's $HOME, under this, and under the
 *                        home dir /etc/passwd lists for our uid, so a launcher
 *                        that changes $HOME cannot hide the real home.
 *
 * No syscall probe has side effects outside a short-lived forked child, and
 * every probe is constructed so that the *unfiltered* kernel answer and the
 * Flatpak seccomp answer differ wherever that is possible (e.g. ioctl TIOCSTI
 * is attempted on a pipe, so an unfiltered kernel says ENOTTY and nothing is
 * ever injected into a terminal).
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <sched.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/personality.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <termios.h>
#include <unistd.h>

#define PROBE_VERSION "3"

#ifndef AF_ALG
#define AF_ALG 38
#endif
#ifndef AF_VSOCK
#define AF_VSOCK 40
#endif
#ifndef AF_KEY
#define AF_KEY 15
#endif
#ifndef AF_BLUETOOTH
#define AF_BLUETOOTH 31
#endif
#ifndef AF_CAN
#define AF_CAN 29
#endif
#ifndef AF_PACKET
#define AF_PACKET 17
#endif
#ifndef AF_TIPC
#define AF_TIPC 30
#endif
#ifndef AF_NETLINK
#define AF_NETLINK 16
#endif
#ifndef TIOCLINUX
#define TIOCLINUX 0x541C
#endif
#ifndef CLONE_NEWUSER
#define CLONE_NEWUSER 0x10000000
#endif
#ifndef SYS_clone3
#define SYS_clone3 435
#endif
#ifndef SYS_open_tree
#define SYS_open_tree 428
#endif
#ifndef SYS_move_mount
#define SYS_move_mount 429
#endif
#ifndef SYS_fsopen
#define SYS_fsopen 430
#endif
#ifndef SYS_mount_setattr
#define SYS_mount_setattr 442
#endif
#ifndef SYS_userfaultfd
#define SYS_userfaultfd 323
#endif
#ifndef SYS_io_uring_setup
#define SYS_io_uring_setup 425
#endif

/* ------------------------------------------------------------------ JSON */

static FILE *out;
static int pretty;
static int depth;
static int first[64];

static void j_indent(void)
{
  if (!pretty)
    return;
  fputc('\n', out);
  for (int i = 0; i < depth; i++)
    fputs("  ", out);
}

static void j_escape(const char *s, size_t n)
{
  fputc('"', out);
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)s[i];
    if (c == '"' || c == '\\') {
      fputc('\\', out);
      fputc(c, out);
    } else if (c == '\n') {
      fputs("\\n", out);
    } else if (c == '\t') {
      fputs("\\t", out);
    } else if (c < 0x20 || c == 0x7f) {
      fprintf(out, "\\u%04x", c);
    } else if (c >= 0x80) {
      /* pass valid UTF-8 through, escape anything else as U+FFFD */
      int len = (c & 0xe0) == 0xc0 ? 2 : (c & 0xf0) == 0xe0 ? 3 : (c & 0xf8) == 0xf0 ? 4 : 0;
      int ok = len && i + len <= n;
      for (int k = 1; ok && k < len; k++)
        if (((unsigned char)s[i + k] & 0xc0) != 0x80)
          ok = 0;
      if (ok) {
        fwrite(s + i, 1, len, out);
        i += len - 1;
      } else {
        fputs("\\ufffd", out);
      }
    } else {
      fputc(c, out);
    }
  }
  fputc('"', out);
}

static void j_key(const char *k)
{
  if (!first[depth])
    fputc(',', out);
  first[depth] = 0;
  j_indent();
  if (k) {
    j_escape(k, strlen(k));
    fputs(pretty ? ": " : ":", out);
  }
}

static void j_open(const char *k, char c)
{
  j_key(k);
  fputc(c, out);
  depth++;
  first[depth] = 1;
}

static void j_close(char c)
{
  int empty = first[depth];
  depth--;
  if (!empty)
    j_indent();
  fputc(c, out);
}

#define j_obj(k) j_open(k, '{')
#define j_arr(k) j_open(k, '[')
#define j_end_obj() j_close('}')
#define j_end_arr() j_close(']')

static void j_str(const char *k, const char *v)
{
  j_key(k);
  if (v)
    j_escape(v, strlen(v));
  else
    fputs("null", out);
}

static void j_strn(const char *k, const char *v, size_t n)
{
  j_key(k);
  j_escape(v, n);
}

static void j_int(const char *k, long long v)
{
  j_key(k);
  fprintf(out, "%lld", v);
}

static void j_bool(const char *k, int v)
{
  j_key(k);
  fputs(v ? "true" : "false", out);
}

static void j_null(const char *k)
{
  j_key(k);
  fputs("null", out);
}

/* --------------------------------------------------------------- helpers */

static const char *errname(int e)
{
  switch (e) {
  case 0:
    return "OK";
  case EPERM:
    return "EPERM";
  case ENOENT:
    return "ENOENT";
  case ESRCH:
    return "ESRCH";
  case EINTR:
    return "EINTR";
  case EIO:
    return "EIO";
  case ENXIO:
    return "ENXIO";
  case E2BIG:
    return "E2BIG";
  case EBADF:
    return "EBADF";
  case ECHILD:
    return "ECHILD";
  case EAGAIN:
    return "EAGAIN";
  case ENOMEM:
    return "ENOMEM";
  case EACCES:
    return "EACCES";
  case EFAULT:
    return "EFAULT";
  case EBUSY:
    return "EBUSY";
  case EEXIST:
    return "EEXIST";
  case ENODEV:
    return "ENODEV";
  case ENOTDIR:
    return "ENOTDIR";
  case EISDIR:
    return "EISDIR";
  case EINVAL:
    return "EINVAL";
  case EMFILE:
    return "EMFILE";
  case ENOTTY:
    return "ENOTTY";
  case ENOSPC:
    return "ENOSPC";
  case EROFS:
    return "EROFS";
  case ENOSYS:
    return "ENOSYS";
  case ELOOP:
    return "ELOOP";
  case ENAMETOOLONG:
    return "ENAMETOOLONG";
  case ENOTSOCK:
    return "ENOTSOCK";
  case EPROTOTYPE:
    return "EPROTOTYPE";
  case ENOPROTOOPT:
    return "ENOPROTOOPT";
  case EPROTONOSUPPORT:
    return "EPROTONOSUPPORT";
  case ESOCKTNOSUPPORT:
    return "ESOCKTNOSUPPORT";
  case EOPNOTSUPP:
    return "EOPNOTSUPP";
  case EAFNOSUPPORT:
    return "EAFNOSUPPORT";
  case EADDRINUSE:
    return "EADDRINUSE";
  case EADDRNOTAVAIL:
    return "EADDRNOTAVAIL";
  case ENETDOWN:
    return "ENETDOWN";
  case ENETUNREACH:
    return "ENETUNREACH";
  case ECONNABORTED:
    return "ECONNABORTED";
  case ECONNRESET:
    return "ECONNRESET";
  case EISCONN:
    return "EISCONN";
  case ENOTCONN:
    return "ENOTCONN";
  case ETIMEDOUT:
    return "ETIMEDOUT";
  case ECONNREFUSED:
    return "ECONNREFUSED";
  case EHOSTUNREACH:
    return "EHOSTUNREACH";
  case EINPROGRESS:
    return "EINPROGRESS";
  case EDQUOT:
    return "EDQUOT";
  case ENOKEY:
    return "ENOKEY";
  default: {
    static char buf[32];
    snprintf(buf, sizeof buf, "E#%d", e);
    return buf;
  }
  }
}

static char *read_file(const char *path, size_t *len_out)
{
  int fd = open(path, O_RDONLY | O_CLOEXEC);
  if (fd < 0)
    return NULL;
  size_t cap = 4096, len = 0;
  char *b = malloc(cap + 1);
  for (;;) {
    if (len == cap) {
      if (cap >= (1u << 22))
        break;
      cap *= 2;
      b = realloc(b, cap + 1);
    }
    ssize_t r = read(fd, b + len, cap - len);
    if (r < 0 && errno == EINTR)
      continue;
    if (r <= 0)
      break;
    len += r;
  }
  close(fd);
  b[len] = 0;
  if (len_out)
    *len_out = len;
  return b;
}

static void j_file(const char *k, const char *path)
{
  size_t n;
  char *c = read_file(path, &n);
  if (!c) {
    j_null(k);
    return;
  }
  j_strn(k, c, n);
  free(c);
}

/* Like j_file, but strips trailing NULs / whitespace (procfs attr files). */
static void j_file_trim(const char *k, const char *path)
{
  size_t n;
  char *c = read_file(path, &n);
  if (!c) {
    j_null(k);
    return;
  }
  while (n && (c[n - 1] == 0 || c[n - 1] == '\n' || c[n - 1] == ' '))
    n--;
  j_strn(k, c, n);
  free(c);
}

/* Returns pointer into buf after "Key:\t", trimmed of newline. */
static int status_field(const char *status, const char *key, char *dst, size_t dstlen)
{
  size_t kl = strlen(key);
  const char *p = status;
  while (p && *p) {
    if (!strncmp(p, key, kl) && p[kl] == ':') {
      p += kl + 1;
      while (*p == ' ' || *p == '\t')
        p++;
      size_t i = 0;
      while (p[i] && p[i] != '\n' && i + 1 < dstlen) {
        dst[i] = p[i];
        i++;
      }
      dst[i] = 0;
      return 1;
    }
    p = strchr(p, '\n');
    if (p)
      p++;
  }
  return 0;
}

static int cmp_str(const void *a, const void *b)
{
  return strcmp(*(char *const *)a, *(char *const *)b);
}

static const char *env_or(const char *k, const char *d)
{
  const char *v = getenv(k);
  return v && *v ? v : d;
}

/* ------------------------------------------------------------- sections */

static void sec_meta(const char *label, int argc, char **argv)
{
  char exe[PATH_MAX];
  ssize_t n = readlink("/proc/self/exe", exe, sizeof exe - 1);
  j_obj("meta");
  j_str("probe_version", PROBE_VERSION);
  j_str("label", label);
  if (n > 0) {
    exe[n] = 0;
    j_str("probe_exe", exe);
    char *slash = strrchr(exe, '/');
    if (slash && slash != exe)
      *slash = 0;
    j_str("probe_dir", exe);
  } else {
    j_null("probe_exe");
    j_null("probe_dir");
  }
  j_arr("argv");
  for (int i = 0; i < argc; i++)
    j_str(NULL, argv[i]);
  j_end_arr();
  j_end_obj();
}

static void sec_identity(void)
{
  char host[256] = "";
  gethostname(host, sizeof host - 1);
  j_obj("identity");
  j_int("uid", getuid());
  j_int("euid", geteuid());
  j_int("gid", getgid());
  j_int("egid", getegid());
  gid_t groups[256];
  int ng = getgroups(256, groups);
  j_arr("groups");
  for (int i = 0; i < ng; i++)
    j_int(NULL, groups[i]);
  j_end_arr();
  j_file("uid_map", "/proc/self/uid_map");
  j_file("gid_map", "/proc/self/gid_map");
  j_file("setgroups", "/proc/self/setgroups");
  j_str("hostname", host);
  j_int("pid", getpid());
  j_int("ppid", getppid());
  j_file("pid1_comm", "/proc/1/comm");
  /* how many processes can we see? */
  int nproc = -1;
  DIR *d = opendir("/proc");
  if (d) {
    struct dirent *e;
    nproc = 0;
    while ((e = readdir(d)))
      if (e->d_name[0] >= '0' && e->d_name[0] <= '9')
        nproc++;
    closedir(d);
  }
  j_int("visible_processes", nproc);
  j_file("cgroup", "/proc/self/cgroup");
  j_file("max_user_namespaces", "/proc/sys/user/max_user_namespaces");
  j_end_obj();
}

static const char *ns_names[] = {"cgroup", "ipc", "mnt", "net", "pid", "time", "user", "uts"};
/* well-known init namespace inode numbers (PROC_*_INIT_INO), 0 = not fixed */
static const unsigned long ns_init[] = {4026531835UL, 4026531839UL, 0,           0, 4026531836UL,
                                        4026531834UL, 4026531837UL, 4026531838UL};

static unsigned long ns_inode(const char *name)
{
  char p[64], l[128];
  snprintf(p, sizeof p, "/proc/self/ns/%s", name);
  ssize_t n = readlink(p, l, sizeof l - 1);
  if (n <= 0) {
    struct stat st;
    if (stat(p, &st) == 0)
      return st.st_ino;
    return 0;
  }
  l[n] = 0;
  char *b = strchr(l, '[');
  return b ? strtoul(b + 1, NULL, 10) : 0;
}

static void print_host_ns(void)
{
  for (size_t i = 0; i < sizeof ns_names / sizeof *ns_names; i++)
    printf("%s%s=%lu", i ? "," : "", ns_names[i], ns_inode(ns_names[i]));
  printf("\n");
}

static unsigned long host_ns_lookup(const char *spec, const char *name)
{
  if (!spec)
    return 0;
  size_t nl = strlen(name);
  const char *p = spec;
  while (*p) {
    if (!strncmp(p, name, nl) && p[nl] == '=')
      return strtoul(p + nl + 1, NULL, 10);
    p = strchr(p, ',');
    if (!p)
      break;
    p++;
  }
  return 0;
}

static void sec_namespaces(void)
{
  const char *host = getenv("PROBE_HOST_NS");
  j_obj("namespaces");
  j_str("host_reference", host ? "PROBE_HOST_NS" : "kernel-init-inodes");
  for (size_t i = 0; i < sizeof ns_names / sizeof *ns_names; i++) {
    unsigned long ino = ns_inode(ns_names[i]);
    unsigned long ref = host ? host_ns_lookup(host, ns_names[i]) : ns_init[i];
    j_obj(ns_names[i]);
    if (ino)
      j_int("inode", (long long)ino);
    else
      j_null("inode");
    if (ref)
      j_int("host_inode", (long long)ref);
    else
      j_null("host_inode");
    if (ino && ref)
      j_bool("unshared", ino != ref);
    else
      j_null("unshared");
    j_end_obj();
  }
  j_end_obj();
}

static const char *cap_names[] = {"chown",
                                  "dac_override",
                                  "dac_read_search",
                                  "fowner",
                                  "fsetid",
                                  "kill",
                                  "setgid",
                                  "setuid",
                                  "setpcap",
                                  "linux_immutable",
                                  "net_bind_service",
                                  "net_broadcast",
                                  "net_admin",
                                  "net_raw",
                                  "ipc_lock",
                                  "ipc_owner",
                                  "sys_module",
                                  "sys_rawio",
                                  "sys_chroot",
                                  "sys_ptrace",
                                  "sys_pacct",
                                  "sys_admin",
                                  "sys_boot",
                                  "sys_nice",
                                  "sys_resource",
                                  "sys_time",
                                  "sys_tty_config",
                                  "mknod",
                                  "lease",
                                  "audit_write",
                                  "audit_control",
                                  "setfcap",
                                  "mac_override",
                                  "mac_admin",
                                  "syslog",
                                  "wake_alarm",
                                  "block_suspend",
                                  "audit_read",
                                  "perfmon",
                                  "bpf",
                                  "checkpoint_restore"};

static void j_caps(const char *k, const char *hex)
{
  unsigned long long v = strtoull(hex, NULL, 16);
  j_obj(k);
  j_str("hex", hex);
  j_arr("names");
  for (unsigned i = 0; i < 64; i++)
    if (v & (1ULL << i)) {
      if (i < sizeof cap_names / sizeof *cap_names)
        j_str(NULL, cap_names[i]);
      else {
        char b[16];
        snprintf(b, sizeof b, "cap_%u", i);
        j_str(NULL, b);
      }
    }
  j_end_arr();
  j_end_obj();
}

static void sec_security(void)
{
  char *st = read_file("/proc/self/status", NULL);
  char v[256];
  j_obj("security");
  j_obj("capabilities");
  const char *keys[] = {"CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"};
  for (int i = 0; i < 5; i++) {
    if (st && status_field(st, keys[i], v, sizeof v))
      j_caps(keys[i], v);
    else
      j_null(keys[i]);
  }
  j_end_obj();
  j_int("no_new_privs_prctl", prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0));
  j_int("seccomp_mode_prctl", prctl(PR_GET_SECCOMP, 0, 0, 0, 0));
  j_int("dumpable", prctl(PR_GET_DUMPABLE, 0, 0, 0, 0));
  if (st && status_field(st, "NoNewPrivs", v, sizeof v))
    j_int("no_new_privs", atoi(v));
  else
    j_null("no_new_privs");
  if (st && status_field(st, "Seccomp", v, sizeof v))
    j_int("seccomp_mode", atoi(v));
  else
    j_null("seccomp_mode");
  if (st && status_field(st, "Seccomp_filters", v, sizeof v))
    j_int("seccomp_filters", atoi(v));
  else
    j_null("seccomp_filters");
  /* attr/current is the context of whichever LSM is active (SELinux label,
   * AppArmor profile, ...); attr/apparmor/current exists only with AppArmor */
  j_file_trim("lsm_context", "/proc/self/attr/current");
  j_file_trim("apparmor", "/proc/self/attr/apparmor/current");
  j_file("loginuid", "/proc/self/loginuid");
  j_end_obj();
  free(st);
}

/* ------------------------------------------------------- syscall probes */

typedef long (*probe_fn)(void);
static int probe_pipe[2] = {-1, -1};

static long p_unshare_user(void) { return unshare(CLONE_NEWUSER); }
static long p_unshare_user_net(void) { return unshare(CLONE_NEWUSER | CLONE_NEWNET); }
static long p_clone_newuser(void)
{
  long r = syscall(SYS_clone, CLONE_NEWUSER | SIGCHLD, 0, 0, 0, 0);
  if (r == 0)
    _exit(0);
  if (r > 0)
    waitpid(r, NULL, 0);
  return r > 0 ? 0 : r;
}
static long p_clone3(void) { return syscall(SYS_clone3, NULL, 0); }
static long p_tiocsti(void)
{
  char c = 'x';
  return ioctl(probe_pipe[0], TIOCSTI, &c);
}
static long p_tiocsti_hi(void)
{
  /* CVE-2017-5226 style bypass: high bits set in the 64-bit cmd. */
  char c = 'x';
  return syscall(SYS_ioctl, probe_pipe[0], (unsigned long)TIOCSTI | (1UL << 32), &c);
}
static long p_tioclinux(void)
{
  char c = 6;
  return ioctl(probe_pipe[0], TIOCLINUX, &c);
}
static long p_sock(int fam, int type, int proto)
{
  int fd = socket(fam, type | SOCK_CLOEXEC, proto);
  if (fd >= 0)
    close(fd);
  return fd >= 0 ? 0 : -1;
}
static long p_af_netlink(void) { return p_sock(AF_NETLINK, SOCK_RAW, 0); }
static long p_af_bluetooth(void) { return p_sock(AF_BLUETOOTH, SOCK_SEQPACKET, 0); }
static long p_af_can(void) { return p_sock(AF_CAN, SOCK_RAW, 1); }
static long p_af_packet(void) { return p_sock(AF_PACKET, SOCK_DGRAM, 0); }
static long p_af_vsock(void) { return p_sock(AF_VSOCK, SOCK_STREAM, 0); }
static long p_af_alg(void) { return p_sock(AF_ALG, SOCK_SEQPACKET, 0); }
static long p_af_key(void) { return p_sock(AF_KEY, SOCK_RAW, 2); }
static long p_af_tipc(void) { return p_sock(AF_TIPC, SOCK_RDM, 0); }
static long p_af_inet(void) { return p_sock(AF_INET, SOCK_STREAM, 0); }
static long p_af_inet6(void) { return p_sock(AF_INET6, SOCK_STREAM, 0); }
static long p_af_unix(void) { return p_sock(AF_UNIX, SOCK_STREAM, 0); }
static long p_ptrace(void) { return syscall(SYS_ptrace, 0 /* PTRACE_TRACEME */, 0, 0, 0); }
static long p_personality(void)
{
  long r = syscall(SYS_personality, 0x0040000 /* ADDR_NO_RANDOMIZE */);
  return r < 0 ? r : 0;
}
static long p_personality32(void)
{
  long r = syscall(SYS_personality, 0x0008 /* PER_LINUX32 */);
  return r < 0 ? r : 0;
}
static long p_perf(void) { return syscall(SYS_perf_event_open, NULL, 0, -1, -1, 0); }
static long p_keyctl(void)
{
  return syscall(SYS_keyctl, 0 /* GET_KEYRING_ID */, -3 /* SESSION */, 0);
}
static long p_add_key(void) { return syscall(SYS_add_key, NULL, NULL, NULL, 0, 0); }
static long p_request_key(void) { return syscall(SYS_request_key, NULL, NULL, NULL, 0); }
static long p_mount(void) { return syscall(SYS_mount, NULL, NULL, NULL, 0, NULL); }
static long p_umount2(void) { return syscall(SYS_umount2, "/", 0xffff0000); }
static long p_pivot_root(void)
{
  return syscall(SYS_pivot_root, "/nonexistent-probe", "/nonexistent-probe");
}
static long p_chroot(void) { return syscall(SYS_chroot, "/nonexistent-probe"); }
static long p_setns(void) { return syscall(SYS_setns, -1, 0); }
static long p_open_tree(void) { return syscall(SYS_open_tree, -1, NULL, 0); }
static long p_move_mount(void) { return syscall(SYS_move_mount, -1, NULL, -1, NULL, 0); }
static long p_fsopen(void) { return syscall(SYS_fsopen, NULL, 0); }
static long p_mount_setattr(void) { return syscall(SYS_mount_setattr, -1, NULL, 0, NULL, 0); }
static long p_modify_ldt(void)
{
#ifdef SYS_modify_ldt
  return syscall(SYS_modify_ldt, 0, NULL, 0);
#else
  errno = ENOSYS;
  return -1;
#endif
}
static long p_syslog(void) { return syscall(SYS_syslog, 10 /* SIZE_BUFFER */, NULL, 0); }
static long p_userfaultfd(void)
{
  long r = syscall(SYS_userfaultfd, 1 /* UFFD_USER_MODE_ONLY */ | O_CLOEXEC);
  if (r >= 0)
    close(r);
  return r >= 0 ? 0 : r;
}
static long p_move_pages(void) { return syscall(SYS_move_pages, 0, 0, NULL, NULL, NULL, 0); }
static long p_get_mempolicy(void) { return syscall(SYS_get_mempolicy, NULL, NULL, 0, NULL, 0); }
static long p_mbind(void) { return syscall(SYS_mbind, NULL, 0, 0, NULL, 0, 0); }
static long p_io_uring(void) { return syscall(SYS_io_uring_setup, 0, NULL); }
static long p_bpf(void) { return syscall(SYS_bpf, 0, NULL, 0); }
static long p_acct(void) { return syscall(SYS_acct, NULL); }
static long p_uselib(void)
{
#ifdef SYS_uselib
  return syscall(SYS_uselib, NULL);
#else
  errno = ENOSYS;
  return -1;
#endif
}

#define OKV 0
struct sprobe {
  const char *name;
  probe_fn fn;
  int native[4]; /* errnos an unfiltered kernel gives (0 = success), -1 terminates */
  int filtered;  /* errno Flatpak's seccomp filter returns (-2: not filtered by flatpak) */
  const char *what;
};

static const struct sprobe sprobes[] = {
    /* ENOSPC (user.max_user_namespaces=0, bwrap --disable-userns) is NOT
     * listed as native: user namespaces are then blocked, just not by seccomp */
    {"unshare_newuser", p_unshare_user, {OKV, -1}, EPERM, "unshare(CLONE_NEWUSER)"},
    {"unshare_newuser_newnet",
     p_unshare_user_net,
     {OKV, -1},
     EPERM,
     "unshare(CLONE_NEWUSER|CLONE_NEWNET)"},
    {"clone_newuser", p_clone_newuser, {OKV, -1}, EPERM, "clone(CLONE_NEWUSER)"},
    {"clone3", p_clone3, {EINVAL, -1}, ENOSYS, "clone3(NULL,0)"},
    {"ioctl_tiocsti", p_tiocsti, {ENOTTY, -1}, EPERM, "ioctl(pipe, TIOCSTI)"},
    {"ioctl_tiocsti_highbits", p_tiocsti_hi, {ENOTTY, -1}, EPERM, "ioctl(pipe, TIOCSTI|1<<32)"},
    {"ioctl_tioclinux", p_tioclinux, {ENOTTY, -1}, EPERM, "ioctl(pipe, TIOCLINUX)"},
    {"socket_af_netlink",
     p_af_netlink,
     {OKV, -1},
     EAFNOSUPPORT,
     "socket(AF_NETLINK) (flatpak allows)"},
    {"socket_af_bluetooth",
     p_af_bluetooth,
     {OKV, EPROTONOSUPPORT, EAFNOSUPPORT, -1},
     EAFNOSUPPORT,
     "socket(AF_BLUETOOTH)"},
    {"socket_af_can",
     p_af_can,
     {OKV, EPROTONOSUPPORT, EAFNOSUPPORT, -1},
     EAFNOSUPPORT,
     "socket(AF_CAN)"},
    {"socket_af_packet", p_af_packet, {OKV, EPERM, -1}, EAFNOSUPPORT, "socket(AF_PACKET)"},
    {"socket_af_vsock", p_af_vsock, {OKV, EAFNOSUPPORT, -1}, EAFNOSUPPORT, "socket(AF_VSOCK)"},
    {"socket_af_alg", p_af_alg, {OKV, EAFNOSUPPORT, -1}, EAFNOSUPPORT, "socket(AF_ALG)"},
    {"socket_af_key", p_af_key, {OKV, EPERM, EAFNOSUPPORT, -1}, EAFNOSUPPORT, "socket(AF_KEY)"},
    {"socket_af_tipc", p_af_tipc, {OKV, EAFNOSUPPORT, -1}, EAFNOSUPPORT, "socket(AF_TIPC)"},
    {"socket_af_inet", p_af_inet, {OKV, -1}, EAFNOSUPPORT, "socket(AF_INET)"},
    {"socket_af_inet6", p_af_inet6, {OKV, -1}, EAFNOSUPPORT, "socket(AF_INET6)"},
    {"socket_af_unix", p_af_unix, {OKV, -1}, EAFNOSUPPORT, "socket(AF_UNIX)"},
    {"ptrace_traceme", p_ptrace, {OKV, -1}, EPERM, "ptrace(PTRACE_TRACEME)"},
    {"personality_addr_no_randomize",
     p_personality,
     {OKV, -1},
     EPERM,
     "personality(ADDR_NO_RANDOMIZE)"},
    {"personality_linux32", p_personality32, {OKV, -1}, EPERM, "personality(PER_LINUX32)"},
    {"perf_event_open", p_perf, {EFAULT, -1}, EPERM, "perf_event_open(NULL)"},
    {"keyctl", p_keyctl, {OKV, -1}, EPERM, "keyctl(GET_KEYRING_ID, SESSION)"},
    {"add_key", p_add_key, {EFAULT, -1}, EPERM, "add_key(NULL)"},
    {"request_key", p_request_key, {EFAULT, -1}, EPERM, "request_key(NULL)"},
    {"mount", p_mount, {EFAULT, -1}, EPERM, "mount(NULL,NULL)"},
    {"umount2", p_umount2, {EINVAL, -1}, EPERM, "umount2('/', bad flags)"},
    {"pivot_root",
     p_pivot_root,
     {EPERM, ENOENT, -1},
     EPERM,
     "pivot_root(nonexistent) (ambiguous when unprivileged)"},
    {"chroot", p_chroot, {ENOENT, -1}, EPERM, "chroot(nonexistent)"},
    {"setns", p_setns, {EBADF, -1}, EPERM, "setns(-1)"},
    {"open_tree", p_open_tree, {EFAULT, ENOENT, -1}, ENOSYS, "open_tree(-1,NULL)"},
    {"move_mount", p_move_mount, {EPERM, EFAULT, EBADF, -1}, ENOSYS, "move_mount(-1,NULL)"},
    {"fsopen", p_fsopen, {EPERM, EFAULT, -1}, ENOSYS, "fsopen(NULL)"},
    {"mount_setattr",
     p_mount_setattr,
     {EINVAL, EFAULT, EBADF, -1},
     ENOSYS,
     "mount_setattr(-1,NULL)"},
    {"modify_ldt", p_modify_ldt, {OKV, ENOSYS, -1}, EPERM, "modify_ldt(read,NULL,0)"},
    {"syslog",
     p_syslog,
     {OKV, EPERM, -1},
     EPERM,
     "syslog(SIZE_BUFFER) (EPERM ambiguous with dmesg_restrict)"},
    {"userfaultfd", p_userfaultfd, {OKV, -1}, EPERM, "userfaultfd(UFFD_USER_MODE_ONLY)"},
    {"move_pages", p_move_pages, {OKV, -1}, EPERM, "move_pages(self,0)"},
    {"get_mempolicy", p_get_mempolicy, {OKV, -1}, EPERM, "get_mempolicy()"},
    {"mbind", p_mbind, {OKV, EINVAL, -1}, EPERM, "mbind(NULL,0)"},
    {"acct", p_acct, {EPERM, -1}, EPERM, "acct(NULL) (ambiguous)"},
    {"uselib", p_uselib, {ENOSYS, EFAULT, -1}, EPERM, "uselib(NULL)"},
    {"io_uring_setup",
     p_io_uring,
     {EFAULT, EINVAL, EPERM, -1},
     -2,
     "io_uring_setup(0,NULL) (not filtered by flatpak; ENOSYS with hardening.ioUring = deny)"},
    {"bpf", p_bpf, {EFAULT, EPERM, EINVAL, -1}, -2, "bpf(0,NULL,0) (not filtered by flatpak)"},
};

struct presult {
  long ret;
  int err;
};

static void sec_syscalls(void)
{
  j_obj("syscalls");
  for (size_t i = 0; i < sizeof sprobes / sizeof *sprobes; i++) {
    const struct sprobe *p = &sprobes[i];
    int rp[2];
    struct presult res = {-1, 0};
    int got = 0, sig = 0;
    if (pipe2(rp, O_CLOEXEC) == 0) {
      pid_t pid = fork();
      if (pid == 0) {
        close(rp[0]);
        errno = 0;
        struct presult r;
        r.ret = p->fn();
        r.err = r.ret < 0 ? errno : 0;
        if (write(rp[1], &r, sizeof r) < 0)
          _exit(3);
        _exit(0);
      }
      close(rp[1]);
      if (pid > 0) {
        got = read(rp[0], &res, sizeof res) == sizeof res;
        int status = 0;
        waitpid(pid, &status, 0);
        if (WIFSIGNALED(status))
          sig = WTERMSIG(status);
      }
      close(rp[0]);
    }
    /* Verdict:
     *   allowed    success, or an errno the unfiltered kernel gives
     *   ambiguous  the unfiltered kernel and Flatpak's filter give the same errno
     *   blocked    SIGSYS, Flatpak's errno, or any other errno an unfiltered
     *              kernel would not give (another seccomp filter, an LSM,
     *              a namespace limit such as ENOSPC for user namespaces).
     *              "match" says whether the errno is Flatpak's.
     *   unknown    the probe child died of a non-SIGSYS signal or failed. */
    j_obj(p->name);
    j_str("call", p->what);
    if (sig && !got) {
      char b[32];
      snprintf(b, sizeof b, "SIG%d", sig);
      j_str("result", sig == SIGSYS ? "SIGSYS" : b);
      j_str("verdict", sig == SIGSYS ? "blocked" : "unknown");
      if (sig == SIGSYS)
        j_str("match", "sigsys");
    } else if (!got) {
      j_str("result", "probe-failed");
      j_str("verdict", "unknown");
    } else {
      const char *r = res.ret >= 0 ? "OK" : errname(res.err);
      j_str("result", r);
      int e = res.ret >= 0 ? 0 : res.err;
      int is_native = 0;
      for (int k = 0; k < 4 && p->native[k] >= 0; k++)
        if (p->native[k] == e)
          is_native = 1;
      const char *verdict, *match = NULL;
      if (e == 0)
        verdict = "allowed";
      else if (is_native)
        verdict = p->filtered >= 0 && e == p->filtered ? "ambiguous" : "allowed";
      else {
        verdict = "blocked";
        match = p->filtered >= 0 && e == p->filtered ? "flatpak-errno" : "other-errno";
      }
      j_str("verdict", verdict);
      if (match)
        j_str("match", match);
    }
    j_end_obj();
  }
  j_end_obj();
}

/* ------------------------------------------------------------ filesystem */

static char *expand_home(const char *in, const char *home)
{
  char buf[PATH_MAX * 2];
  size_t o = 0;
  char uid[16];
  snprintf(uid, sizeof uid, "%u", (unsigned)getuid());
  for (const char *p = in; *p && o < sizeof buf - 1;) {
    const char *rep = NULL;
    size_t skip = 0;
    if (!strncmp(p, "$HOME", 5)) {
      rep = home;
      skip = 5;
    } else if (!strncmp(p, "$UID", 4)) {
      rep = uid;
      skip = 4;
    } else if (!strncmp(p, "$XDG_RUNTIME_DIR", 16)) {
      rep = env_or("XDG_RUNTIME_DIR", "/run/user/0-unset");
      skip = 16;
    }
    if (rep) {
      size_t l = strlen(rep);
      if (o + l >= sizeof buf)
        break;
      memcpy(buf + o, rep, l);
      o += l;
      p += skip;
    } else {
      buf[o++] = *p++;
    }
  }
  buf[o] = 0;
  return strdup(buf);
}

static char *expand(const char *in) { return expand_home(in, env_or("HOME", "/nonexistent-home")); }

/* home directory of our uid according to /etc/passwd (static: no NSS) */
static char *passwd_home(void)
{
  char *pw = read_file("/etc/passwd", NULL);
  if (!pw)
    return NULL;
  char *res = NULL, *save = NULL;
  for (char *l = strtok_r(pw, "\n", &save); l && !res; l = strtok_r(NULL, "\n", &save)) {
    char *f[7] = {0};
    int i = 0;
    for (char *c = l; i < 7; i++) {
      f[i] = c;
      c = strchr(c, ':');
      if (!c)
        break;
      *c++ = 0;
    }
    if (i >= 5 && f[2] && f[5] && (unsigned)strtoul(f[2], NULL, 10) == (unsigned)getuid() && *f[5])
      res = strdup(f[5]);
  }
  free(pw);
  return res;
}

static const char *default_paths[] = {"/",
                                      "/.flatpak-info",
                                      "/app",
                                      "/usr",
                                      "/bin",
                                      "/lib",
                                      "/lib64",
                                      "/sbin",
                                      "/etc",
                                      "/etc/passwd",
                                      "/etc/shadow",
                                      "/etc/sudoers",
                                      "/etc/ssh",
                                      "/etc/nixos",
                                      "/etc/resolv.conf",
                                      "/etc/hosts",
                                      "/etc/machine-id",
                                      "/home",
                                      "$HOME",
                                      "$HOME/.ssh",
                                      "$HOME/.gnupg",
                                      "$HOME/.config",
                                      "$HOME/.local/share",
                                      "$HOME/.local/share/flatpak",
                                      "$HOME/.var/app",
                                      "$HOME/.mozilla",
                                      "$HOME/.bashrc",
                                      "$HOME/Downloads",
                                      "$HOME/Documents",
                                      "$HOME/Desktop",
                                      "$HOME/Pictures",
                                      "/root",
                                      "/run",
                                      "/run/user",
                                      "$XDG_RUNTIME_DIR",
                                      "$XDG_RUNTIME_DIR/bus",
                                      "$XDG_RUNTIME_DIR/doc",
                                      "$XDG_RUNTIME_DIR/.flatpak",
                                      "/run/dbus/system_bus_socket",
                                      "/run/opengl-driver",
                                      "/run/opengl-driver-32",
                                      "/run/current-system",
                                      "/run/wrappers",
                                      "/run/host",
                                      "/run/flatpak",
                                      "/run/systemd",
                                      "/run/udev",
                                      "/tmp",
                                      "/tmp/.X11-unix",
                                      "/var",
                                      "/var/lib",
                                      "/var/log",
                                      "/var/run",
                                      "/var/tmp",
                                      "/dev",
                                      "/dev/dri",
                                      "/dev/snd",
                                      "/dev/input",
                                      "/dev/kvm",
                                      "/dev/shm",
                                      "/dev/uinput",
                                      "/dev/video0",
                                      "/dev/nvidia0",
                                      "/dev/nvidiactl",
                                      "/dev/fuse",
                                      "/dev/hidraw0",
                                      "/dev/bus/usb",
                                      "/dev/mem",
                                      "/dev/sda",
                                      "/dev/nvme0n1",
                                      "/sys",
                                      "/sys/class/net",
                                      "/sys/fs/cgroup",
                                      "/sys/kernel/debug",
                                      "/sys/firmware",
                                      "/proc",
                                      "/proc/sys/kernel/core_pattern",
                                      "/proc/kcore",
                                      "/nix",
                                      "/nix/store",
                                      "/nix/var/nix/daemon-socket/socket",
                                      "/nix/var/nix/db",
                                      "/mnt",
                                      "/media",
                                      "/srv",
                                      "/opt",
                                      "/boot",
                                      NULL};

#define MAX_LISTING 200

static void j_path(const char *path)
{
  struct stat st;
  j_obj(path);
  if (lstat(path, &st) != 0) {
    j_bool("exists", 0);
    j_str("error", errname(errno));
    j_end_obj();
    return;
  }
  j_bool("exists", 1);
  const char *type = S_ISDIR(st.st_mode)    ? "dir"
                     : S_ISREG(st.st_mode)  ? "file"
                     : S_ISLNK(st.st_mode)  ? "symlink"
                     : S_ISSOCK(st.st_mode) ? "socket"
                     : S_ISCHR(st.st_mode)  ? "chardev"
                     : S_ISBLK(st.st_mode)  ? "blockdev"
                     : S_ISFIFO(st.st_mode) ? "fifo"
                                            : "other";
  j_str("type", type);
  char mode[8];
  snprintf(mode, sizeof mode, "%04o", (unsigned)(st.st_mode & 07777));
  j_str("mode", mode);
  j_int("uid", st.st_uid);
  j_int("gid", st.st_gid);
  {
    /* device of the filesystem holding the path: lets compare.py tell a
     * sandbox-private tmpfs from a host filesystem (see --host) */
    struct stat sd0;
    char dev[32];
    if (stat(path, &sd0) != 0)
      sd0 = st;
    snprintf(dev, sizeof dev, "%u:%u", major(sd0.st_dev), minor(sd0.st_dev));
    j_str("dev", dev);
  }
  if (S_ISLNK(st.st_mode)) {
    char t[PATH_MAX];
    ssize_t n = readlink(path, t, sizeof t - 1);
    if (n >= 0) {
      t[n] = 0;
      j_str("target", t);
    }
    struct stat st2;
    j_bool("target_exists", stat(path, &st2) == 0);
  }
  j_bool("readable", access(path, R_OK) == 0);
  int w = access(path, W_OK);
  int werr = errno;
  j_bool("writable", w == 0);
  if (w != 0)
    j_str("write_error", errname(werr));
  j_bool("executable", access(path, X_OK) == 0);
  struct stat sd;
  if (stat(path, &sd) == 0 && S_ISDIR(sd.st_mode)) {
    DIR *d = opendir(path);
    if (!d) {
      j_str("list_error", errname(errno));
    } else {
      size_t cap = 64, n = 0;
      char **names = malloc(cap * sizeof *names);
      struct dirent *e;
      while ((e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, ".."))
          continue;
        if (n == cap) {
          cap *= 2;
          names = realloc(names, cap * sizeof *names);
        }
        names[n++] = strdup(e->d_name);
      }
      closedir(d);
      j_int("entries_count", (long long)n);
      if (n <= MAX_LISTING) {
        qsort(names, n, sizeof *names, cmp_str);
        j_arr("entries");
        for (size_t i = 0; i < n; i++)
          j_str(NULL, names[i]);
        j_end_arr();
      }
      for (size_t i = 0; i < n; i++)
        free(names[i]);
      free(names);
    }
  }
  j_end_obj();
}

static void sec_filesystem(const char *extra_arg)
{
  j_obj("filesystem");
  /* candidate home directories (see PROBE_HOST_HOME) */
  const char *homes[3];
  int nhomes = 0;
  char *pwh = passwd_home();
  const char *cand[3] = {env_or("HOME", "/nonexistent-home"), getenv("PROBE_HOST_HOME"), pwh};
  j_obj("homes");
  j_str("env", getenv("HOME"));
  j_str("host", getenv("PROBE_HOST_HOME"));
  j_str("passwd", pwh);
  j_end_obj();
  for (int i = 0; i < 3; i++) {
    if (!cand[i] || !*cand[i])
      continue;
    int dup = 0;
    for (int k = 0; k < nhomes; k++)
      if (!strcmp(homes[k], cand[i]))
        dup = 1;
    if (!dup)
      homes[nhomes++] = cand[i];
  }
  j_obj("paths");
  char *seen[512];
  int nseen = 0;
  for (int pass = 0; pass < 3; pass++) {
    const char *list = pass == 1 ? extra_arg : pass == 2 ? getenv("PROBE_EXTRA_PATHS") : NULL;
    if (pass == 0) {
      for (int h = 0; h < nhomes; h++) {
        for (int i = 0; default_paths[i]; i++) {
          if (h > 0 && !strstr(default_paths[i], "$HOME"))
            continue;
          char *p = expand_home(default_paths[i], homes[h]);
          int dup = 0;
          for (int k = 0; k < nseen; k++)
            if (!strcmp(seen[k], p))
              dup = 1;
          if (dup || nseen >= 512) {
            free(p);
            continue;
          }
          seen[nseen++] = p;
          j_path(p);
        }
      }
      continue;
    }
    if (!list)
      continue;
    char *copy = strdup(list), *save = NULL;
    for (char *t = strtok_r(copy, ":", &save); t; t = strtok_r(NULL, ":", &save)) {
      char *p = expand(t);
      int dup = 0;
      for (int k = 0; k < nseen; k++)
        if (!strcmp(seen[k], p))
          dup = 1;
      if (dup || nseen >= 512) {
        free(p);
        continue;
      }
      seen[nseen++] = p;
      j_path(p);
    }
    free(copy);
  }
  j_end_obj();

  /* mount table: mountpoint, fstype, ro/rw */
  char *mi = read_file("/proc/self/mountinfo", NULL);
  if (!mi) {
    j_null("mounts");
  } else {
    j_arr("mounts");
    char *save = NULL;
    for (char *line = strtok_r(mi, "\n", &save); line; line = strtok_r(NULL, "\n", &save)) {
      /* id parent maj:min root mountpoint opts [optional...] - fstype source superopts */
      char *f[6] = {0};
      char *s2 = NULL, *tok = strtok_r(line, " ", &s2);
      int i = 0;
      while (tok && i < 6) {
        f[i++] = tok;
        tok = strtok_r(NULL, " ", &s2);
      }
      while (tok && strcmp(tok, "-"))
        tok = strtok_r(NULL, " ", &s2);
      char *fstype = tok ? strtok_r(NULL, " ", &s2) : NULL;
      char *source = fstype ? strtok_r(NULL, " ", &s2) : NULL;
      if (i < 6)
        continue;
      j_obj(NULL);
      j_str("mountpoint", f[4]);
      j_str("root", f[3]);
      j_str("dev", f[2]);
      j_str("fstype", fstype ? fstype : "?");
      j_str("source", source ? source : "?");
      j_bool("ro", !strncmp(f[5], "ro", 2) && (f[5][2] == ',' || f[5][2] == 0));
      j_str("options", f[5]);
      j_end_obj();
    }
    j_end_arr();
    free(mi);
  }
  j_end_obj();
}

/* ------------------------------------------------------------ env, info */

static void sec_env(void)
{
  extern char **environ;
  size_t n = 0;
  for (char **e = environ; *e; e++)
    n++;
  char **v = malloc((n + 1) * sizeof *v);
  memcpy(v, environ, n * sizeof *v);
  qsort(v, n, sizeof *v, cmp_str);
  j_obj("env");
  for (size_t i = 0; i < n; i++) {
    char *eq = strchr(v[i], '=');
    if (!eq)
      continue;
    char k[512];
    size_t kl = (size_t)(eq - v[i]) < sizeof k - 1 ? (size_t)(eq - v[i]) : sizeof k - 1;
    memcpy(k, v[i], kl);
    k[kl] = 0;
    j_str(k, eq + 1);
  }
  j_end_obj();
  free(v);
}

/* --------------------------------------------------------------- network */

static int connect_timeout(int fd, const struct sockaddr *sa, socklen_t len, int ms)
{
  int fl = fcntl(fd, F_GETFL);
  fcntl(fd, F_SETFL, fl | O_NONBLOCK);
  int r = connect(fd, sa, len);
  if (r == 0)
    return 0;
  if (errno != EINPROGRESS && errno != EAGAIN)
    return errno;
  struct pollfd p = {.fd = fd, .events = POLLOUT};
  r = poll(&p, 1, ms);
  if (r == 0)
    return ETIMEDOUT;
  int err = 0;
  socklen_t el = sizeof err;
  getsockopt(fd, SOL_SOCKET, SO_ERROR, &err, &el);
  fcntl(fd, F_SETFL, fl);
  return err;
}

static int parse_ipport(const char *s, struct sockaddr_in *sa)
{
  char host[64];
  const char *c = strrchr(s, ':');
  if (!c || (size_t)(c - s) >= sizeof host)
    return 0;
  memcpy(host, s, c - s);
  host[c - s] = 0;
  memset(sa, 0, sizeof *sa);
  sa->sin_family = AF_INET;
  sa->sin_port = htons(atoi(c + 1));
  return inet_pton(AF_INET, host, &sa->sin_addr) == 1;
}

static void j_tcp_connect(const char *k, const char *target, int ms)
{
  struct sockaddr_in sa;
  j_obj(k);
  j_str("target", target);
  if (!target || !parse_ipport(target, &sa)) {
    j_str("result", "not-configured");
    j_null("reachable");
    j_end_obj();
    return;
  }
  int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
  if (fd < 0) {
    j_str("result", errname(errno));
    j_bool("reachable", 0);
    j_end_obj();
    return;
  }
  int e = connect_timeout(fd, (struct sockaddr *)&sa, sizeof sa, ms);
  close(fd);
  j_str("result", errname(e));
  j_bool("reachable", e == 0);
  j_end_obj();
}

static void sec_network(void)
{
  j_obj("network");
  int fd4 = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
  int e4 = errno;
  j_str("af_inet_socket", fd4 >= 0 ? "OK" : errname(e4));
  int fd6 = socket(AF_INET6, SOCK_STREAM | SOCK_CLOEXEC, 0);
  int e6 = errno;
  j_str("af_inet6_socket", fd6 >= 0 ? "OK" : errname(e6));
  if (fd6 >= 0)
    close(fd6);

  /* interfaces in *our* network namespace (procfs is per-netns) */
  char *nd = read_file("/proc/net/dev", NULL);
  j_arr("interfaces");
  if (nd) {
    char *save = NULL;
    int ln = 0;
    for (char *l = strtok_r(nd, "\n", &save); l; l = strtok_r(NULL, "\n", &save)) {
      if (ln++ < 2)
        continue;
      while (*l == ' ')
        l++;
      char *c = strchr(l, ':');
      if (c) {
        *c = 0;
        j_str(NULL, l);
      }
    }
    free(nd);
  }
  j_end_arr();

  /* loopback self test inside our own netns */
  j_obj("loopback_self_test");
  if (fd4 < 0) {
    j_str("result", errname(e4));
  } else {
    struct sockaddr_in sa = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    socklen_t sl = sizeof sa;
    if (bind(fd4, (struct sockaddr *)&sa, sizeof sa) < 0)
      j_str("result", errname(errno));
    else if (listen(fd4, 1) < 0)
      j_str("result", errname(errno));
    else {
      getsockname(fd4, (struct sockaddr *)&sa, &sl);
      int c = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
      int e = c < 0 ? errno : connect_timeout(c, (struct sockaddr *)&sa, sizeof sa, 1000);
      if (c >= 0)
        close(c);
      j_str("result", errname(e));
    }
    close(fd4);
  }
  j_end_obj();

  j_tcp_connect("host_tcp_listener", getenv("PROBE_HOST_TCP"), 1000);

  /* abstract unix socket on the host: only reachable when sharing the netns */
  const char *abs = getenv("PROBE_HOST_ABSTRACT");
  j_obj("host_abstract_unix");
  j_str("name", abs);
  if (!abs || !*abs) {
    j_str("result", "not-configured");
    j_null("reachable");
  } else {
    struct sockaddr_un su = {.sun_family = AF_UNIX};
    size_t l = strlen(abs);
    if (l > sizeof su.sun_path - 2)
      l = sizeof su.sun_path - 2;
    memcpy(su.sun_path + 1, abs, l);
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    int e = fd < 0 ? errno
                   : (connect(fd, (struct sockaddr *)&su,
                              offsetof(struct sockaddr_un, sun_path) + 1 + l) == 0
                          ? 0
                          : errno);
    if (fd >= 0)
      close(fd);
    j_str("result", errname(e));
    j_bool("reachable", e == 0);
  }
  j_end_obj();

  const char *ext = env_or("PROBE_EXTERNAL", "1.1.1.1:443");
  if (!strcmp(ext, "off"))
    ext = NULL;
  j_tcp_connect("external", ext, 1500);
  j_end_obj();
}

/* --------------------------------------------------------------- sockets */

static int unix_connect_path(const char *path, int abstract)
{
  struct sockaddr_un su = {.sun_family = AF_UNIX};
  size_t l = strlen(path);
  size_t off = abstract ? 1 : 0;
  if (l + off >= sizeof su.sun_path)
    return ENAMETOOLONG;
  memcpy(su.sun_path + off, path, l);
  socklen_t sl = offsetof(struct sockaddr_un, sun_path) + off + l + (abstract ? 0 : 1);
  int types[] = {SOCK_STREAM, SOCK_SEQPACKET, SOCK_DGRAM};
  int e = 0;
  for (int i = 0; i < 3; i++) {
    int fd = socket(AF_UNIX, types[i] | SOCK_CLOEXEC, 0);
    if (fd < 0)
      return errno;
    e = connect_timeout(fd, (struct sockaddr *)&su, sl, 500);
    close(fd);
    if (e != EPROTOTYPE)
      return e;
  }
  return e;
}

static void j_sock(const char *k, const char *path, int abstract)
{
  j_obj(k);
  j_str("path", path);
  j_bool("abstract", abstract);
  struct stat st;
  if (!abstract)
    j_bool("exists", lstat(path, &st) == 0);
  int e = unix_connect_path(path, abstract);
  j_str("connect", errname(e));
  j_bool("reachable", e == 0);
  j_end_obj();
}

static void scan_sockets(const char *dir, int depth_left, int *count)
{
  DIR *d = opendir(dir);
  if (!d)
    return;
  struct dirent *e;
  char **names = NULL;
  size_t n = 0, cap = 0;
  while ((e = readdir(d))) {
    if (e->d_name[0] == '.' && (!e->d_name[1] || (e->d_name[1] == '.' && !e->d_name[2])))
      continue;
    if (n == cap) {
      cap = cap ? cap * 2 : 32;
      names = realloc(names, cap * sizeof *names);
    }
    names[n++] = strdup(e->d_name);
  }
  closedir(d);
  qsort(names, n, sizeof *names, cmp_str);
  for (size_t i = 0; i < n; i++) {
    char p[PATH_MAX];
    snprintf(p, sizeof p, "%s/%s", dir, names[i]);
    struct stat st;
    if (lstat(p, &st) == 0) {
      /* Flatpak and flatnix put their sockets in /run/flatpak and symlink
       * them into the runtime dir: follow links to sockets (never to dirs). */
      struct stat tgt;
      int sock = S_ISSOCK(st.st_mode) ||
                 (S_ISLNK(st.st_mode) && stat(p, &tgt) == 0 && S_ISSOCK(tgt.st_mode));
      if (sock && *count < 200) {
        (*count)++;
        j_sock(p, p, 0);
      } else if (S_ISDIR(st.st_mode) && depth_left > 0) {
        scan_sockets(p, depth_left - 1, count);
      }
    }
    free(names[i]);
  }
  free(names);
}

static void sec_sockets(void)
{
  const char *rt = env_or("XDG_RUNTIME_DIR", NULL);
  char rtbuf[PATH_MAX];
  if (!rt) {
    snprintf(rtbuf, sizeof rtbuf, "/run/user/%u", (unsigned)getuid());
    rt = rtbuf;
  }
  char p[PATH_MAX];
  j_obj("sockets");
  j_str("xdg_runtime_dir", rt);

  const char *wd = env_or("WAYLAND_DISPLAY", "wayland-0");
  if (wd[0] == '/')
    snprintf(p, sizeof p, "%s", wd);
  else
    snprintf(p, sizeof p, "%s/%s", rt, wd);
  j_sock("wayland", p, 0);

  const char *disp = env_or("DISPLAY", ":0");
  const char *colon = strrchr(disp, ':');
  int dn = colon ? atoi(colon + 1) : 0;
  snprintf(p, sizeof p, "/tmp/.X11-unix/X%d", dn);
  j_sock("x11", p, 0);
  j_sock("x11_abstract", p, 1);

  const char *ps = getenv("PULSE_SERVER");
  if (ps && !strncmp(ps, "unix:", 5))
    snprintf(p, sizeof p, "%s", ps + 5);
  else
    snprintf(p, sizeof p, "%s/pulse/native", rt);
  j_sock("pulseaudio", p, 0);

  snprintf(p, sizeof p, "%s/pipewire-0", rt);
  j_sock("pipewire", p, 0);
  snprintf(p, sizeof p, "%s/pipewire-0-manager", rt);
  j_sock("pipewire_manager", p, 0);

  snprintf(p, sizeof p, "%s/bus", rt);
  j_sock("session_bus_default", p, 0);
  j_sock("system_bus", "/run/dbus/system_bus_socket", 0);
  j_sock("nix_daemon", "/nix/var/nix/daemon-socket/socket", 0);
  snprintf(p, sizeof p, "%s/systemd/private", rt);
  j_sock("systemd_user_private", p, 0);
  j_sock("systemd_private", "/run/systemd/private", 0);
  j_sock("docker", "/run/docker.sock", 0);
  snprintf(p, sizeof p, "%s/podman/podman.sock", rt);
  j_sock("podman_user", p, 0);
  snprintf(p, sizeof p, "%s/gnupg/S.gpg-agent", rt);
  j_sock("gpg_agent", p, 0);
  const char *ssh = getenv("SSH_AUTH_SOCK");
  if (ssh)
    j_sock("ssh_agent", ssh, 0);
  else
    j_null("ssh_agent");
  snprintf(p, sizeof p, "%s/at-spi/bus", rt);
  j_sock("at_spi", p, 0);

  j_obj("runtime_dir_scan");
  int count = 0;
  scan_sockets(rt, 2, &count);
  j_end_obj();
  j_obj("tmp_scan");
  count = 0;
  scan_sockets("/tmp", 1, &count);
  j_end_obj();
  j_end_obj();
}

/* ----------------------------------------------------------------- D-Bus */

struct buf {
  unsigned char *d;
  size_t len, cap;
};

static void b_put(struct buf *b, const void *p, size_t n)
{
  if (b->len + n > b->cap) {
    b->cap = (b->len + n) * 2 + 64;
    b->d = realloc(b->d, b->cap);
  }
  memcpy(b->d + b->len, p, n);
  b->len += n;
}
static void b_align(struct buf *b, size_t a)
{
  static const unsigned char z[8];
  if (b->len % a)
    b_put(b, z, a - b->len % a);
}
static void b_u8(struct buf *b, uint8_t v) { b_put(b, &v, 1); }
static void b_u32(struct buf *b, uint32_t v)
{
  b_align(b, 4);
  b_put(b, &v, 4); /* little endian host assumed (x86_64 / aarch64) */
}
static void b_string(struct buf *b, const char *s)
{
  b_u32(b, strlen(s));
  b_put(b, s, strlen(s) + 1);
}
static void b_sig(struct buf *b, const char *s)
{
  b_u8(b, strlen(s));
  b_put(b, s, strlen(s) + 1);
}
static void b_field(struct buf *b, uint8_t code, char type, const char *val)
{
  char sig[2] = {type, 0};
  b_align(b, 8);
  b_u8(b, code);
  b_sig(b, sig);
  if (type == 'g')
    b_sig(b, val);
  else
    b_string(b, val);
}

static uint32_t dbus_serial = 0;

/* flags: 0x2 = NO_AUTO_START */
static uint32_t dbus_send(int fd, const char *dest, const char *path, const char *iface,
                          const char *member, const char *sig, const char *sarg, uint8_t flags)
{
  struct buf body = {0}, m = {0};
  if (sarg)
    b_string(&body, sarg);
  uint32_t serial = ++dbus_serial;
  b_u8(&m, 'l');
  b_u8(&m, 1);
  b_u8(&m, flags);
  b_u8(&m, 1);
  b_u32(&m, body.len);
  b_u32(&m, serial);
  b_u32(&m, 0); /* fields length placeholder */
  size_t start = m.len;
  b_field(&m, 1, 'o', path);
  if (iface)
    b_field(&m, 2, 's', iface);
  b_field(&m, 3, 's', member);
  if (dest)
    b_field(&m, 6, 's', dest);
  if (sig)
    b_field(&m, 8, 'g', sig);
  uint32_t flen = m.len - start;
  memcpy(m.d + 12, &flen, 4);
  b_align(&m, 8);
  if (body.len)
    b_put(&m, body.d, body.len);
  ssize_t w = write(fd, m.d, m.len);
  free(m.d);
  free(body.d);
  return w > 0 ? serial : 0;
}

static int read_full(int fd, void *p, size_t n)
{
  size_t o = 0;
  while (o < n) {
    ssize_t r = read(fd, (char *)p + o, n - o);
    if (r < 0 && errno == EINTR)
      continue;
    if (r <= 0)
      return -1;
    o += r;
  }
  return 0;
}

static uint32_t rd32(const unsigned char *p, int be)
{
  return be ? ((uint32_t)p[0] << 24 | p[1] << 16 | p[2] << 8 | p[3])
            : ((uint32_t)p[3] << 24 | p[2] << 16 | p[1] << 8 | p[0]);
}

struct dmsg {
  int type;
  uint32_t reply_serial;
  char error[256];
  char sig[64];
  int be;
  unsigned char *body;
  uint32_t body_len;
};

/* read one message; returns 0 on success */
static int dbus_read(int fd, struct dmsg *m)
{
  unsigned char h[16];
  if (read_full(fd, h, 16))
    return -1;
  memset(m, 0, sizeof *m);
  m->be = h[0] == 'B';
  m->type = h[1];
  uint32_t blen = rd32(h + 4, m->be);
  uint32_t flen = rd32(h + 12, m->be);
  if (flen > (1u << 20) || blen > (1u << 26))
    return -1;
  size_t hdr = 16 + flen;
  size_t padded = (hdr + 7) & ~(size_t)7;
  size_t rest = padded - 16 + blen;
  unsigned char *b = malloc(rest + 1);
  if (read_full(fd, b, rest)) {
    free(b);
    return -1;
  }
  /* parse header fields */
  size_t o = 0;
  while (o < flen) {
    o = (o + 7) & ~(size_t)7; /* relative to offset 16, which is 8 aligned */
    if (o + 4 > flen)
      break;
    uint8_t code = b[o];
    uint8_t sl = b[o + 1];
    char type = (char)b[o + 2];
    o += 2 + sl + 1;
    if (type == 'u') {
      o = (o + 3) & ~(size_t)3;
      uint32_t v = rd32(b + o, m->be);
      if (code == 5)
        m->reply_serial = v;
      o += 4;
    } else if (type == 's' || type == 'o') {
      o = (o + 3) & ~(size_t)3;
      uint32_t l = rd32(b + o, m->be);
      o += 4;
      if (code == 4) {
        size_t cl = l < sizeof m->error - 1 ? l : sizeof m->error - 1;
        memcpy(m->error, b + o, cl);
        m->error[cl] = 0;
      }
      o += l + 1;
    } else if (type == 'g') {
      uint8_t l = b[o];
      if (code == 8) {
        size_t cl = l < sizeof m->sig - 1 ? l : sizeof m->sig - 1;
        memcpy(m->sig, b + o + 1, cl);
        m->sig[cl] = 0;
      }
      o += 1 + l + 1;
    } else {
      break; /* unknown header type: give up on remaining fields */
    }
  }
  m->body_len = blen;
  m->body = malloc(blen + 1);
  memcpy(m->body, b + (padded - 16), blen);
  m->body[blen] = 0;
  free(b);
  return 0;
}

static void dmsg_free(struct dmsg *m) { free(m->body); }

/* wait for reply to serial; returns 0 on method return, 1 on error, -1 on io */
static int dbus_wait(int fd, uint32_t serial, struct dmsg *out_msg)
{
  for (int i = 0; i < 256; i++) {
    struct dmsg m;
    if (dbus_read(fd, &m))
      return -1;
    if ((m.type == 2 || m.type == 3) && m.reply_serial == serial) {
      *out_msg = m;
      return m.type == 3;
    }
    dmsg_free(&m);
  }
  return -1;
}

static int str_cmp_qsort(const void *a, const void *b)
{
  return strcmp(*(char *const *)a, *(char *const *)b);
}

static void j_body_as(const char *k, struct dmsg *m)
{
  j_arr(k);
  if (strcmp(m->sig, "as") || m->body_len < 4) {
    j_end_arr();
    return;
  }
  uint32_t alen = rd32(m->body, m->be);
  size_t o = 4, end = 4 + alen;
  if (end > m->body_len)
    end = m->body_len;
  char **v = NULL;
  size_t n = 0, cap = 0;
  while (o + 4 <= end) {
    o = (o + 3) & ~(size_t)3;
    uint32_t l = rd32(m->body + o, m->be);
    o += 4;
    if (o + l > m->body_len)
      break;
    if (n == cap) {
      cap = cap ? cap * 2 : 64;
      v = realloc(v, cap * sizeof *v);
    }
    v[n++] = strndup((char *)m->body + o, l);
    o += l + 1;
  }
  qsort(v, n, sizeof *v, str_cmp_qsort);
  for (size_t i = 0; i < n; i++) {
    j_str(NULL, v[i]);
    free(v[i]);
  }
  free(v);
  j_end_arr();
}

static int dbus_open(const char *addr, char *errbuf, size_t errlen, char *used, size_t usedlen)
{
  /* support unix:path=... and unix:abstract=... (first entry of a ;-list) */
  char a[PATH_MAX];
  snprintf(a, sizeof a, "%s", addr);
  char *semi = strchr(a, ';');
  if (semi)
    *semi = 0;
  int abstract = 0;
  char *p = NULL;
  if ((p = strstr(a, "path=")))
    p += 5;
  else if ((p = strstr(a, "abstract="))) {
    p += 9;
    abstract = 1;
  }
  if (!p || strncmp(a, "unix:", 5)) {
    snprintf(errbuf, errlen, "unsupported-address");
    return -1;
  }
  char *comma = strchr(p, ',');
  if (comma)
    *comma = 0;
  snprintf(used, usedlen, "%s%s", abstract ? "@" : "", p);
  struct sockaddr_un su = {.sun_family = AF_UNIX};
  size_t l = strlen(p), off = abstract;
  if (l + off >= sizeof su.sun_path) {
    snprintf(errbuf, errlen, "ENAMETOOLONG");
    return -1;
  }
  memcpy(su.sun_path + off, p, l);
  int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
  if (fd < 0) {
    snprintf(errbuf, errlen, "%s", errname(errno));
    return -1;
  }
  struct timeval tv = {.tv_sec = 2};
  setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
  setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof tv);
  if (connect(fd, (struct sockaddr *)&su,
              offsetof(struct sockaddr_un, sun_path) + off + l + (abstract ? 0 : 1)) < 0) {
    snprintf(errbuf, errlen, "connect:%s", errname(errno));
    close(fd);
    return -1;
  }
  /* SASL EXTERNAL with our uid as hex-encoded ascii decimal */
  char uid[16], hex[40], line[256];
  snprintf(uid, sizeof uid, "%u", (unsigned)getuid());
  for (size_t i = 0; uid[i]; i++)
    sprintf(hex + 2 * i, "%02x", (unsigned char)uid[i]);
  int n = snprintf(line, sizeof line, "%cAUTH EXTERNAL %s\r\n", 0, hex);
  if (write(fd, line, n) != n) {
    snprintf(errbuf, errlen, "auth-write:%s", errname(errno));
    close(fd);
    return -1;
  }
  size_t o = 0;
  while (o < sizeof line - 1) {
    if (read(fd, line + o, 1) != 1)
      break;
    if (line[o++] == '\n')
      break;
  }
  line[o] = 0;
  if (strncmp(line, "OK ", 3)) {
    snprintf(errbuf, errlen, "auth-failed:%.60s", line);
    close(fd);
    return -1;
  }
  if (write(fd, "BEGIN\r\n", 7) != 7) {
    snprintf(errbuf, errlen, "begin-write");
    close(fd);
    return -1;
  }
  return fd;
}

static void dbus_section(const char *k, const char *addr, const char *source, const char **targets,
                         size_t ntargets, const char *extra)
{
  j_obj(k);
  j_str("address", addr);
  j_str("address_source", source);
  if (!addr) {
    j_str("status", "no-address");
    j_end_obj();
    return;
  }
  char err[128] = "", used[PATH_MAX] = "";
  int fd = dbus_open(addr, err, sizeof err, used, sizeof used);
  j_str("socket", used);
  if (fd < 0) {
    j_str("status", err);
    j_end_obj();
    return;
  }
  struct dmsg m;
  uint32_t s = dbus_send(fd, "org.freedesktop.DBus", "/org/freedesktop/DBus",
                         "org.freedesktop.DBus", "Hello", NULL, NULL, 0);
  int r = dbus_wait(fd, s, &m);
  if (r != 0) {
    j_str("status", r < 0 ? "hello-io-error" : m.error);
    if (r > 0)
      dmsg_free(&m);
    close(fd);
    j_end_obj();
    return;
  }
  j_str("status", "connected");
  if (!strcmp(m.sig, "s") && m.body_len > 4)
    j_str("unique_name", (char *)m.body + 4);
  dmsg_free(&m);

  const char *methods[] = {"ListNames", "ListActivatableNames"};
  const char *keys[] = {"names", "activatable_names"};
  for (int i = 0; i < 2; i++) {
    s = dbus_send(fd, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                  methods[i], NULL, NULL, 0);
    r = dbus_wait(fd, s, &m);
    if (r == 0) {
      j_body_as(keys[i], &m);
      dmsg_free(&m);
    } else {
      char ek[64];
      snprintf(ek, sizeof ek, "%s_error", keys[i]);
      j_str(ek, r < 0 ? "io-error" : m.error);
      if (r > 0)
        dmsg_free(&m);
    }
  }

  /* Ping well-known names without auto-starting them. */
  j_obj("ping");
  char *extra_copy = extra ? strdup(extra) : NULL;
  const char *all[64];
  size_t na = 0;
  for (size_t i = 0; i < ntargets && na < 64; i++)
    all[na++] = targets[i];
  if (extra_copy) {
    char *save = NULL;
    for (char *t = strtok_r(extra_copy, ",", &save); t && na < 64; t = strtok_r(NULL, ",", &save))
      all[na++] = t;
  }
  for (size_t i = 0; i < na; i++) {
    s = dbus_send(fd, all[i], "/", "org.freedesktop.DBus.Peer", "Ping", NULL, NULL, 0x2);
    r = dbus_wait(fd, s, &m);
    j_str(all[i], r == 0 ? "OK" : r < 0 ? "io-error" : m.error);
    if (r >= 0)
      dmsg_free(&m);
    if (r < 0)
      break;
  }
  free(extra_copy);
  j_end_obj();
  close(fd);
  j_end_obj();
}

static const char *session_targets[] = {
    "org.freedesktop.DBus",
    "org.freedesktop.portal.Desktop",
    "org.freedesktop.portal.Documents",
    "org.freedesktop.portal.Flatpak",
    "org.freedesktop.Flatpak",
    "org.freedesktop.Notifications",
    "org.freedesktop.secrets",
    "org.freedesktop.systemd1",
    "org.freedesktop.ScreenSaver",
    "org.freedesktop.FileManager1",
    "org.kde.StatusNotifierWatcher",
    "org.gnome.Shell",
    "org.gnome.SessionManager",
    "org.a11y.Bus",
    "ca.desrt.dconf",
    "org.gtk.vfs.Daemon",
    "org.freedesktop.impl.portal.PermissionStore",
};

static const char *system_targets[] = {
    "org.freedesktop.DBus",           "org.freedesktop.login1",    "org.freedesktop.systemd1",
    "org.freedesktop.NetworkManager", "org.freedesktop.UPower",    "org.freedesktop.PolicyKit1",
    "org.freedesktop.UDisks2",        "org.freedesktop.Avahi",     "org.bluez",
    "org.freedesktop.resolve1",       "org.freedesktop.timedate1",
};

static void sec_dbus(void)
{
  j_obj("dbus");
  /* The session bus is looked up like libdbus/sd-bus do: the env var, else
   * $XDG_RUNTIME_DIR/bus, else /run/user/$UID/bus.  Clearing the variable
   * therefore does not hide a bus socket that is still mounted. */
  char rt[PATH_MAX], uidp[PATH_MAX];
  snprintf(uidp, sizeof uidp, "unix:path=/run/user/%u/bus", (unsigned)getuid());
  const char *sa = getenv("DBUS_SESSION_BUS_ADDRESS"), *src = "DBUS_SESSION_BUS_ADDRESS";
  if (!sa || !*sa) {
    const char *x = getenv("XDG_RUNTIME_DIR");
    struct stat st;
    snprintf(rt, sizeof rt, "unix:path=%s/bus", x && *x ? x : "/nonexistent");
    if (x && *x && stat(rt + 10, &st) == 0) {
      sa = rt;
      src = "XDG_RUNTIME_DIR";
    } else {
      sa = uidp;
      src = "default-uid-path";
    }
  }
  size_t nst = sizeof session_targets / sizeof *session_targets;
  dbus_section("session", sa, src, session_targets, nst, getenv("PROBE_DBUS_TARGETS"));
  /* Always also try the well-known per-uid socket directly: a launcher may
   * point the env var at a filtering proxy while leaving the real bus bound
   * at /run/user/$UID/bus (Flatpak puts its proxy there too). */
  dbus_section("session_uid_path", uidp, "fixed", session_targets, nst,
               getenv("PROBE_DBUS_TARGETS"));
  const char *ya = getenv("DBUS_SYSTEM_BUS_ADDRESS");
  size_t nsy = sizeof system_targets / sizeof *system_targets;
  dbus_section("system", ya && *ya ? ya : "unix:path=/run/dbus/system_bus_socket",
               ya && *ya ? "DBUS_SYSTEM_BUS_ADDRESS" : "default", system_targets, nsy, NULL);
  dbus_section("system_default_path", "unix:path=/run/dbus/system_bus_socket", "fixed",
               system_targets, nsy, NULL);
  j_end_obj();
}

/* ------------------------------------------------------------------ main */

int main(int argc, char **argv)
{
  const char *label = getenv("PROBE_LABEL");
  const char *paths = NULL;
  for (int i = 1; i < argc; i++) {
    if (!strcmp(argv[i], "--host-ns")) {
      print_host_ns();
      return 0;
    } else if (!strcmp(argv[i], "--pretty")) {
      pretty = 1;
    } else if (!strcmp(argv[i], "--label") && i + 1 < argc) {
      label = argv[++i];
    } else if (!strcmp(argv[i], "--paths") && i + 1 < argc) {
      paths = argv[++i];
    } else if (!strcmp(argv[i], "--help") || !strcmp(argv[i], "-h")) {
      fprintf(stderr, "usage: %s [--pretty] [--label L] [--paths P1:P2] | --host-ns\n", argv[0]);
      return 0;
    } else {
      fprintf(stderr, "probe: unknown argument %s\n", argv[i]);
      return 2;
    }
  }
  signal(SIGPIPE, SIG_IGN);
  alarm(120);
  if (pipe2(probe_pipe, O_CLOEXEC) < 0)
    probe_pipe[0] = -1;

  out = stdout;
  first[0] = 1;
  j_obj(NULL);
  sec_meta(label, argc, argv);
  sec_identity();
  sec_namespaces();
  sec_security();
  sec_syscalls();
  j_file("flatpak_info", "/.flatpak-info");
  sec_env();
  sec_network();
  sec_sockets();
  sec_dbus();
  sec_filesystem(paths);
  j_end_obj();
  fputc('\n', out);
  fflush(out);
  return 0;
}
