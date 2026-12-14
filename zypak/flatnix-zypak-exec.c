// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix's entry into zypak (docs/spawn.md 6.2).
//
// zypak must be started on the Chromium/Electron ELF binary itself: its host
// preload clears LD_PRELOAD when the process starts, and nixpkgs starts
// Chromium and Electron through shell wrappers that may also overwrite
// LD_PRELOAD (element-desktop sets it to libsqlcipher). So flatnix does not
// put zypak-wrapper in front of the wrapper script. Instead:
//
//   flatnix-zypak-launch <command> [args...]
//       (the profile's command.wrapper) execs <command> with this library
//       added to LD_PRELOAD, or, if <command> already is a Chromium binary,
//       goes straight to zypak-helper;
//
//   libflatnix-zypak-exec.so
//       (loaded into the wrapper scripts) interposes execve/execv/execvp/
//       execvpe. An exec of a Chromium binary becomes
//           zypak-helper host - <binary> <args...>
//       with the caller's LD_PRELOAD moved to ZYPAK_LD_PRELOAD (zypak puts
//       it in front of its own libraries), this library dropped, and
//       ZYPAK_SANDBOX_FILENAME taken from CHROME_DEVEL_SANDBOX (nixpkgs'
//       wrappers set it; chromium's helper is __chromium-suid-sandbox). Any
//       other exec keeps this library in LD_PRELOAD, so the next wrapper in
//       the chain (element-desktop -> electron -> electron-unwrapped) is
//       covered as well.
//
// A "Chromium binary" is an ELF executable that sits next to icudtl.dat and
// resources.pak or chrome_100_percent.pak (Chromium's and Electron's data
// files), other than the crashpad handler and the sandbox helper. If the
// detection misses a binary, nothing is weakened: Chromium then finds no
// usable sandbox and aborts (flatnix adds no --no-sandbox in zypak mode).
//
// These are names of Chromium's own runtime files, the same in every
// Chromium-based app, a deliberate exception to flatnix's "generic signals,
// never names" rule (docs/spawn.md 6.5): the builder recognises the engine
// by the strings its code reads (engine.py), but at exec time this hook
// decides from the file system alone, in every exec of every wrapper, and
// scanning a 200 MiB binary there would be neither fast nor simple. No app,
// vendor or helper name is used.
//
// This code runs inside the app's flatnix sandbox only, with the app's own
// privileges; it is not a security boundary.

#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifndef FLATNIX_ZYPAK_BIN
#error "FLATNIX_ZYPAK_BIN must be defined"
#endif
#ifndef FLATNIX_ZYPAK_LIB
#error "FLATNIX_ZYPAK_LIB must be defined"
#endif
#ifndef FLATNIX_ZYPAK_HOOK
#error "FLATNIX_ZYPAK_HOOK must be defined"
#endif

extern char **environ;

typedef int (*execve_fn) (const char *, char *const[], char *const[]);

static int
debug_enabled (void)
{
  const char *d = getenv ("FLATNIX_ZYPAK_DEBUG");
  return d != NULL && d[0] != '\0' && strcmp (d, "0") != 0;
}

static void
dbg (const char *what, const char *path)
{
  if (debug_enabled ())
    {
      dprintf (2, "flatnix-zypak: %s %s\n", what, path);
    }
}

static int
exists_at (int dfd, const char *name)
{
  return faccessat (dfd, name, F_OK, 0) == 0;
}

// Is `path` a Chromium/Electron main binary?
static int
is_chromium_binary (const char *path)
{
  char real[PATH_MAX];
  if (realpath (path, real) == NULL)
    {
      return 0;
    }
  char *slash = strrchr (real, '/');
  if (slash == NULL || slash == real)
    {
      return 0;
    }
  const char *base = slash + 1;
  if (strcmp (base, "chrome_crashpad_handler") == 0 || strcmp (base, "crashpad_handler") == 0
      || strstr (base, "sandbox") != NULL)
    {
      return 0;
    }
  int fd = open (real, O_RDONLY | O_CLOEXEC);
  if (fd < 0)
    {
      return 0;
    }
  unsigned char magic[4];
  ssize_t n = read (fd, magic, sizeof magic);
  close (fd);
  if (n != 4 || memcmp (magic, "\177ELF", 4) != 0)
    {
      return 0;
    }
  *slash = '\0';
  int dfd = open (real, O_PATH | O_DIRECTORY | O_CLOEXEC);
  if (dfd < 0)
    {
      return 0;
    }
  int hit = exists_at (dfd, "icudtl.dat")
            && (exists_at (dfd, "resources.pak") || exists_at (dfd, "chrome_100_percent.pak"));
  close (dfd);
  return hit;
}

static size_t
count (char *const v[])
{
  size_t n = 0;
  while (v != NULL && v[n] != NULL)
    {
      n++;
    }
  return n;
}

static int
has_name (const char *entry, const char *name)
{
  size_t l = strlen (name);
  return strncmp (entry, name, l) == 0 && entry[l] == '=';
}

static const char *
env_get (char *const envp[], const char *name)
{
  for (size_t i = 0; envp != NULL && envp[i] != NULL; i++)
    {
      if (has_name (envp[i], name))
        {
          return envp[i] + strlen (name) + 1;
        }
    }
  return NULL;
}

// `list` (':'- or ' '-separated) without the hook library. Returns a new
// string (possibly empty).
static char *
without_hook (const char *list)
{
  size_t cap = strlen (list) + 1;
  char *out = calloc (cap, 1);
  if (out == NULL)
    {
      return NULL;
    }
  const char *p = list;
  while (*p != '\0')
    {
      while (*p == ':' || *p == ' ')
        {
          p++;
        }
      const char *e = p;
      while (*e != '\0' && *e != ':' && *e != ' ')
        {
          e++;
        }
      size_t l = (size_t)(e - p);
      if (l > 0 && !(l == strlen (FLATNIX_ZYPAK_HOOK) && strncmp (p, FLATNIX_ZYPAK_HOOK, l) == 0))
        {
          if (out[0] != '\0')
            {
              strcat (out, ":");
            }
          strncat (out, p, l);
        }
      p = e;
    }
  return out;
}

static int
list_has_hook (const char *list)
{
  size_t hl = strlen (FLATNIX_ZYPAK_HOOK);
  const char *p = list;
  while (*p != '\0')
    {
      while (*p == ':' || *p == ' ')
        {
          p++;
        }
      const char *e = p;
      while (*e != '\0' && *e != ':' && *e != ' ')
        {
          e++;
        }
      if ((size_t)(e - p) == hl && strncmp (p, FLATNIX_ZYPAK_HOOK, hl) == 0)
        {
          return 1;
        }
      p = e;
    }
  return 0;
}

static char *
concat3 (const char *a, const char *b, const char *c)
{
  size_t n = strlen (a) + strlen (b) + strlen (c) + 1;
  char *s = malloc (n);
  if (s != NULL)
    {
      snprintf (s, n, "%s%s%s", a, b, c);
    }
  return s;
}

// The environment for an exec that is not a Chromium binary: the hook stays
// in LD_PRELOAD.
static char **
env_keep_hook (char *const envp[])
{
  size_t n = count (envp);
  char **out = calloc (n + 2, sizeof (char *));
  if (out == NULL)
    {
      return NULL;
    }
  size_t j = 0;
  int seen = 0;
  for (size_t i = 0; i < n; i++)
    {
      if (has_name (envp[i], "LD_PRELOAD"))
        {
          if (seen)
            {
              continue;
            }
          seen = 1;
          const char *v = envp[i] + strlen ("LD_PRELOAD=");
          if (list_has_hook (v))
            {
              out[j++] = envp[i];
            }
          else
            {
              out[j++] = concat3 ("LD_PRELOAD=", v[0] != '\0' ? v : FLATNIX_ZYPAK_HOOK,
                                  v[0] != '\0' ? ":" FLATNIX_ZYPAK_HOOK : "");
            }
          continue;
        }
      out[j++] = envp[i];
    }
  if (!seen)
    {
      out[j++] = "LD_PRELOAD=" FLATNIX_ZYPAK_HOOK;
    }
  out[j] = NULL;
  return out;
}

// The environment for zypak-helper: no LD_PRELOAD (zypak-helper sets its
// own), the previous one (without the hook) as ZYPAK_LD_PRELOAD, and
// ZYPAK_BIN/ZYPAK_LIB.
static char **
env_for_zypak (char *const envp[])
{
  size_t n = count (envp);
  char **out = calloc (n + 5, sizeof (char *));
  if (out == NULL)
    {
      return NULL;
    }
  size_t j = 0;
  const char *pre = env_get (envp, "LD_PRELOAD");
  const char *zpre = env_get (envp, "ZYPAK_LD_PRELOAD");
  for (size_t i = 0; i < n; i++)
    {
      if (has_name (envp[i], "LD_PRELOAD") || has_name (envp[i], "ZYPAK_BIN")
          || has_name (envp[i], "ZYPAK_LIB") || has_name (envp[i], "ZYPAK_LD_PRELOAD"))
        {
          continue;
        }
      out[j++] = envp[i];
    }
  char *keep = without_hook (pre != NULL ? pre : "");
  char *zkeep = without_hook (zpre != NULL ? zpre : "");
  if (keep == NULL || zkeep == NULL)
    {
      free (out);
      return NULL;
    }
  // an existing ZYPAK_LD_PRELOAD first, then the wrapper's LD_PRELOAD
  if (zkeep[0] != '\0' && keep[0] != '\0')
    {
      char *both = concat3 (zkeep, ":", keep);
      out[j++] = both != NULL ? concat3 ("ZYPAK_LD_PRELOAD=", both, "") : NULL;
      free (both);
    }
  else if (zkeep[0] != '\0' || keep[0] != '\0')
    {
      out[j++] = concat3 ("ZYPAK_LD_PRELOAD=", zkeep[0] != '\0' ? zkeep : keep, "");
    }
  free (keep);
  free (zkeep);
  if (j > 0 && out[j - 1] == NULL)
    {
      free (out);
      return NULL;
    }
  // nixpkgs' wrappers name the setuid helper in CHROME_DEVEL_SANDBOX
  // (chromium: __chromium-suid-sandbox); zypak must fake that name.
  const char *devel = env_get (envp, "CHROME_DEVEL_SANDBOX");
  if (env_get (envp, "ZYPAK_SANDBOX_FILENAME") == NULL && devel != NULL && devel[0] != '\0')
    {
      const char *b = strrchr (devel, '/');
      b = b != NULL ? b + 1 : devel;
      if (b[0] != '\0')
        {
          out[j++] = concat3 ("ZYPAK_SANDBOX_FILENAME=", b, "");
          if (out[j - 1] == NULL)
            {
              free (out);
              return NULL;
            }
        }
    }
  out[j++] = "ZYPAK_BIN=" FLATNIX_ZYPAK_BIN;
  out[j++] = "ZYPAK_LIB=" FLATNIX_ZYPAK_LIB;
  out[j] = NULL;
  return out;
}

static execve_fn
real_execve (void)
{
#ifdef FLATNIX_ZYPAK_LAUNCH
  return execve;
#else
  static execve_fn fn;
  if (fn == NULL)
    {
      fn = (execve_fn)dlsym (RTLD_NEXT, "execve");
    }
  return fn;
#endif
}

static int
do_exec (const char *path, char *const argv[], char *const envp[])
{
  execve_fn ex = real_execve ();
  if (ex == NULL)
    {
      errno = ENOSYS;
      return -1;
    }
  if (is_chromium_binary (path))
    {
      size_t n = count (argv);
      char **nargv = calloc (n + 5, sizeof (char *));
      char **nenv = env_for_zypak (envp);
      if (nargv == NULL || nenv == NULL)
        {
          errno = ENOMEM;
          return -1;
        }
      nargv[0] = FLATNIX_ZYPAK_BIN "/zypak-helper";
      nargv[1] = "host";
      nargv[2] = "-";
      nargv[3] = (char *)path;
      for (size_t i = 1; i < n; i++)
        {
          nargv[3 + i] = argv[i];
        }
      nargv[3 + (n > 0 ? n : 1)] = NULL;
      dbg ("zypak-helper host -", path);
      int r = ex (nargv[0], nargv, nenv);
      int saved = errno;
      free (nargv);
      free (nenv);
      errno = saved;
      return r;
    }
  char **nenv = env_keep_hook (envp);
  if (nenv == NULL)
    {
      errno = ENOMEM;
      return -1;
    }
  dbg ("exec", path);
  int r = ex (path, argv, nenv);
  int saved = errno;
  free (nenv);
  errno = saved;
  return r;
}

static int
do_execvpe (const char *file, char *const argv[], char *const envp[])
{
  if (file == NULL || file[0] == '\0')
    {
      errno = ENOENT;
      return -1;
    }
  if (strchr (file, '/') != NULL)
    {
      return do_exec (file, argv, envp);
    }
  const char *path = getenv ("PATH");
  if (path == NULL)
    {
      path = "/bin:/usr/bin";
    }
  int last = ENOENT;
  const char *p = path;
  for (;;)
    {
      const char *e = strchrnul (p, ':');
      size_t dl = (size_t)(e - p);
      char cand[PATH_MAX];
      if (dl + 1 + strlen (file) + 1 <= sizeof cand)
        {
          if (dl == 0)
            {
              snprintf (cand, sizeof cand, "%s", file);
            }
          else
            {
              snprintf (cand, sizeof cand, "%.*s/%s", (int)dl, p, file);
            }
          do_exec (cand, argv, envp);
          if (errno != ENOENT && errno != ENOTDIR)
            {
              last = errno;
              if (errno != EACCES)
                {
                  return -1;
                }
            }
        }
      if (*e == '\0')
        {
          break;
        }
      p = e + 1;
    }
  errno = last;
  return -1;
}

#ifdef FLATNIX_ZYPAK_LAUNCH

int
main (int argc, char **argv)
{
  if (argc < 2)
    {
      dprintf (2, "usage: flatnix-zypak-launch <command> [args...]\n");
      return 125;
    }
  do_execvpe (argv[1], argv + 1, environ);
  dprintf (2, "flatnix-zypak-launch: exec %s: %s\n", argv[1], strerror (errno));
  return errno == ENOENT ? 127 : 126;
}

#else

__attribute__ ((visibility ("default"))) int
execve (const char *path, char *const argv[], char *const envp[])
{
  return do_exec (path, argv, envp);
}

__attribute__ ((visibility ("default"))) int
execv (const char *path, char *const argv[])
{
  return do_exec (path, argv, environ);
}

__attribute__ ((visibility ("default"))) int
execvpe (const char *file, char *const argv[], char *const envp[])
{
  return do_execvpe (file, argv, envp);
}

__attribute__ ((visibility ("default"))) int
execvp (const char *file, char *const argv[])
{
  return do_execvpe (file, argv, environ);
}

#endif
