/* SPDX-License-Identifier: GPL-3.0-or-later */
/* flatnix VM test (vm-fhs-libs): a 64-bit program without RPATH whose
 * interpreter is /lib64/ld-linux-x86-64.so.2. It loads the library named
 * by argv[1] with dlopen() and with dlmopen(LM_ID_NEWLM) (as Steam loads
 * steamui.so), so it finds the library only through the FHS root's
 * ld.so.cache (or the loader's default directories). One JSON line:
 * the error of each call or the path the loader picked. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <link.h>
#include <stdio.h>
#include <string.h>

static void
put_str (const char *s)
{
  putchar ('"');
  for (; s != NULL && *s != '\0'; s++)
    {
      if (*s == '"' || *s == '\\')
        printf ("\\%c", *s);
      else if ((unsigned char)*s < 0x20)
        printf ("\\u%04x", (unsigned)(unsigned char)*s);
      else
        putchar (*s);
    }
  putchar ('"');
}

static void
report (const char *key, void *h)
{
  struct link_map *lm = NULL;
  char err[1024] = "";
  if (h == NULL)
    {
      const char *e = dlerror ();
      snprintf (err, sizeof err, "%s", e != NULL ? e : "?");
    }
  else if (dlinfo (h, RTLD_DI_LINKMAP, &lm) != 0)
    lm = NULL;
  printf ("\"%s\": {\"ok\": %s, \"path\": ", key, h != NULL ? "true" : "false");
  put_str (lm != NULL ? lm->l_name : "");
  printf (", \"error\": ");
  put_str (err);
  printf ("}");
}

int
main (int argc, char **argv)
{
  const char *lib = argc > 1 ? argv[1] : "libXtst.so.6";
  void *m = dlmopen (LM_ID_NEWLM, lib, RTLD_NOW);
  printf ("{\"lib\": ");
  put_str (lib);
  printf (", \"ptr\": %u, ", (unsigned)sizeof (void *));
  report ("dlmopen", m);
  printf (", ");
  void *h = dlopen (lib, RTLD_NOW);
  report ("dlopen", h);
  printf ("}\n");
  return (h != NULL && m != NULL) ? 0 : 1;
}
