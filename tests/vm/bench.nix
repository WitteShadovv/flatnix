# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-bench: launch overhead of three wrapped nixpkgs apps from different
# toolkits (GTK 4/libadwaita, GTK 3, Qt 6: gnome-text-editor, evince,
# qalculate-qt) in the headless sway session,
# against the same programs unwrapped (docs/performance.md; scripts/bench
# runs it with a fresh derivation name and reads its bench.json):
#   * time to exec inside the sandbox: `flatnix-run --profile <app's
#     profile> -- bash -c 'echo $EPOCHREALTIME'` (a bash from the app's own
#     closure) against the same bash unwrapped, warm (after one launch) and
#     cold (the launcher's cache under $XDG_RUNTIME_DIR/.flatnix removed and
#     the guest's page cache dropped before each run); with FLATNIX_DEBUG=1,
#     whose timestamps split the launcher's part (to the D-Bus proxy start
#     and to the exec of bwrap) from bwrap's;
#   * time to the first window (sway's `window` event `new`), wrapped and
#     unwrapped;
#   * memory of what a running wrapped app adds: the launcher (it stays as
#     the sandbox's supervisor), xdg-dbus-proxy and the bwrap processes
#     (VmRSS and PSS), sampled while the window is up;
#   * a screenshot of the wrapped GNOME Text Editor with the file chooser of
#     the host's portal (xdg-desktop-portal-gtk) open, in the test output.
# The numbers are logged and written to bench.json in the test output. The
# checks are loose bounds, to catch a launch that got far slower or a
# supervisor that got far bigger, not to benchmark CI runners.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  # Each `bin` is the program the app's package puts in the system profile.
  apps = [
    {
      name = "gnome-text-editor";
      toolkit = "GTK 4 (libadwaita)";
      bin = "gnome-text-editor";
    }
    {
      name = "evince";
      toolkit = "GTK 3";
      bin = "evince";
    }
    {
      name = "qalculate-qt";
      toolkit = "Qt 6";
      bin = "qalculate-qt";
    }
  ];
in
{
  name = "flatnix-bench";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix.enable = true;
      environment.systemPackages = [
        pkgs.gnome-text-editor
        pkgs.evince
        pkgs.qalculate-qt
        pkgs.grim
        pkgs.wtype
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        benchprobe = "${./benchprobe.py}";
      }
      // common.nodeCfg nodes
    )
    + ''
      import statistics
      import time

      APPS = json.loads(r"""${builtins.toJSON apps}""")
      SW = "/run/current-system/sw/bin"
      SWAYMSG = "${pkgs.sway}/bin/swaymsg"
      GRIM = "${pkgs.grim}/bin/grim"
      WTYPE = "${pkgs.wtype}/bin/wtype"
      PROBE = f"{CFG['python']} -I {CFG['benchprobe']}"
      WARM, COLD, WINDOWS = 10, 3, 3


      def ms(us):
          return round(us / 1000, 1)


      def summary(xs):
          xs = sorted(xs)
          return {"median": round(statistics.median(xs), 1), "min": xs[0], "max": xs[-1], "n": len(xs)}


      def launcher_mark(runs, key, what):
          """The launcher's debug timestamp `key` of every run (benchprobe's
          launcher_marks); fails if a run lacks it, as when the launcher's
          debug format changed (tests/vm/test_benchprobe.py)."""
          missing = [x for x in runs if key not in x["launcher_ms"]]
          check(not missing, f"{what}: no '{key}' mark in the launcher's debug output: {missing[:1]}")
          return [x["launcher_ms"][key] for x in runs]


      def cold_caches():
          sh(f"rm -rf {RUNTIME}/.flatnix/cache && sync && echo 3 > /proc/sys/vm/drop_caches")


      def exec_run(cmd):
          res = json.loads(alice(f"{PROBE} exec -- {cmd}").strip().splitlines()[-1])
          check(res["rc"] == 0 and res["exec_us"] is not None, f"`{cmd}` failed: {res}")
          return res


      def views():
          acc, stack = [], [json.loads(alice(f"{SWAYMSG} -t get_tree -r"))]
          while stack:
              n = stack.pop()
              if n.get("pid") and n.get("type") in ("con", "floating_con"):
                  acc.append(n)
              stack.extend(n.get("nodes", []) + n.get("floating_nodes", []))
          return acc


      def views_reach(pred, timeout):
          end = time.monotonic() + timeout
          while not pred(len(views())):
              if time.monotonic() >= end:
                  return False
              machine.sleep(1)  # sleep-ok: the poll interval of views_reach
          return True


      def mem(pids):
          """Summed VmRSS and PSS (KiB) of the processes that still exist."""
          rss = pss = 0
          for p in pids:
              st, status = machine.execute(f"cat /proc/{p}/status")
              st2, roll = machine.execute(f"cat /proc/{p}/smaps_rollup")
              if st != 0 or st2 != 0:
                  continue
              r = re.search(r"^VmRSS:\s+(\d+) kB", status, re.M)
              q = re.search(r"^Pss:\s+(\d+) kB", roll, re.M)
              if r is None or q is None:
                  continue  # a kernel thread or a process that is exiting
              rss += int(r.group(1))
              pss += int(q.group(1))
          return {"rss_kib": rss, "pss_kib": pss, "n": len(pids)}


      def window_run(cmd, label, sample=None):
          """Start `cmd` through benchprobe.py window, wait for its window,
          call sample(pid) while it is up, stop it; the time to the window."""
          out = f"/tmp/bench-{label}.json"
          hold = f"/tmp/bench-{label}.hold"
          sh(f"rm -f {out} {out}.done {hold}")
          check(views() == [], f"windows left over before {label}: {[v.get('app_id') for v in views()]}")
          sh(f"{as_alice(f'{PROBE} window --out {out} --hold {hold} -- {cmd}')} >/tmp/bench-{label}.probe 2>&1 &")
          try:
              machine.wait_until_succeeds(f"test -s {out}", timeout=150)
          except Exception as e:
              logs = machine.execute(f"cat /tmp/bench-{label}.probe {out}.log")[1]
              raise AssertionError(f"{label}: no window: {e}\n{logs[-4000:]}") from e
          res = read_json(out)
          extra = sample(res["pid"]) if sample else None
          sh(f"touch {hold}")
          machine.wait_until_succeeds(f"test -e {out}.done", timeout=60)
          app_log = machine.execute(f"head -c 1500 {out}.log")[1].strip()
          machine.log(f"{label}: first window after {res['window_ms']} ms; output: {app_log or '(none)'}")
          return res["window_ms"], extra


      def overhead(launcher_pid):
          # sleep-ok: a measurement of the settled app (memory after start-up), not a wait for an event
          machine.sleep(3)
          comm = sh(f"cat /proc/{launcher_pid}/comm").strip()
          proxies = sh(f"pgrep -u {UID} -x xdg-dbus-proxy || true").split()
          bwraps = sh(f"pgrep -u {UID} -x bwrap || true").split()
          return {
              "launcher_comm": comm,
              "launcher": mem([launcher_pid]),
              "xdg-dbus-proxy": mem(proxies),
              "bwrap": mem(bwraps),
          }


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          results = {
              "vm": {
                  "cores": int(sh("nproc").strip()),
                  "memory_mib": int(sh("awk '/MemTotal/ {print int($2/1024)}' /proc/meminfo").strip()),
                  "kernel": sh("uname -r").strip(),
              },
              "apps": {},
          }

          for app in APPS:
              name = app["name"]
              run, prof_path, orig = wrapper_script(f"{SW}/{app['bin']}")
              prof = read_json(prof_path)
              closure = sh(f"cat {prof['storeClosure']}").split()
              # a bash from the app's own closure (its wrapper scripts' shell)
              bash = sh(
                  f"for p in {' '.join(closure)}; do [ -x $p/bin/bash ] && echo $p/bin/bash && break; done; true"
              ).strip()
              check(bash != "", f"{name}: no bash in the app's closure")
              inner = f"{bash} -c 'echo $EPOCHREALTIME'"
              wrapped = f"env FLATNIX_DEBUG=1 {run} --profile {prof_path} -- {inner}"
              r = {"toolkit": app["toolkit"], "appId": prof["appId"], "closure_paths": len(closure)}

              with subtest(f"{name}: time to exec inside the sandbox"):
                  exec_run(wrapped)  # fills the launcher's cache
                  warm = [exec_run(wrapped) for _ in range(WARM)]
                  plain = [exec_run(inner)["exec_us"] for _ in range(WARM)]
                  cold, plain_cold = [], []
                  for _ in range(COLD):
                      cold_caches()
                      cold.append(exec_run(wrapped))
                      cold_caches()
                      plain_cold.append(exec_run(inner)["exec_us"])
                  r["exec_ms"] = {
                      "warm": summary([ms(x["exec_us"]) for x in warm]),
                      "cold": summary([ms(x["exec_us"]) for x in cold]),
                      "unwrapped_warm": summary([ms(x) for x in plain]),
                      "unwrapped_cold": summary([ms(x) for x in plain_cold]),
                      "launcher_to_proxy_warm": summary(launcher_mark(warm, "proxy", name)),
                      "launcher_to_bwrap_warm": summary(launcher_mark(warm, "exec", name)),
                      "launcher_to_bwrap_cold": summary(launcher_mark(cold, "exec", name)),
                  }
                  machine.log(f"{name}: {json.dumps(r['exec_ms'])}")
                  check(r["exec_ms"]["warm"]["median"] < 5000, f"{name}: warm launch {r['exec_ms']['warm']}")

              with subtest(f"{name}: time to the first window, and the launcher's memory"):
                  win, win_plain, mems = [], [], []
                  for i in range(WINDOWS):
                      # alternate the order, so that neither side always
                      # starts right after the other one stopped
                      if i % 2:
                          win_plain.append(window_run(orig, f"{name}-u{i}")[0])
                      t, m = window_run(f"{SW}/{app['bin']}", f"{name}-w{i}", overhead)
                      win.append(t)
                      mems.append(m)
                      if not i % 2:
                          win_plain.append(window_run(orig, f"{name}-u{i}")[0])
                  r["window_ms"] = {"wrapped": summary(win), "unwrapped": summary(win_plain)}
                  last = mems[-1]
                  r["memory_kib"] = {
                      k: {
                          "rss": round(statistics.median(m[k]["rss_kib"] for m in mems)),
                          "pss": round(statistics.median(m[k]["pss_kib"] for m in mems)),
                          "processes": last[k]["n"],
                      }
                      for k in ("launcher", "xdg-dbus-proxy", "bwrap")
                  }
                  machine.log(f"{name}: windows {json.dumps(r['window_ms'])}; memory {json.dumps(r['memory_kib'])}")
                  check(last["launcher_comm"].startswith("flatnix-run"), f"{name}: pid is {last['launcher_comm']}")
                  check(last["xdg-dbus-proxy"]["n"] >= 1, f"{name}: no xdg-dbus-proxy while the app runs")
                  check(r["memory_kib"]["launcher"]["rss"] < 64 * 1024, f"{name}: launcher {r['memory_kib']['launcher']}")

              results["apps"][name] = r

          sh(f"cat > /tmp/bench.json <<'EOF'\n{json.dumps(results, indent=2)}\nEOF")
          machine.copy_from_machine("/tmp/bench.json")

          with subtest("screenshot: the portal's file chooser over a wrapped app"):

              def chooser(pid):
                  check(len(views()) == 1, "the app's window is not the only one")
                  # headless sway has no keyboard: wtype's virtual keyboard
                  # exists only while it runs, so it first waits for the app
                  # to bind the new keyboard and get the focus (-s, in ms)
                  for _ in range(3):
                      alice(f"{WTYPE} -s 2000 -M ctrl -s 300 o -m ctrl -s 300")
                      if views_reach(lambda n: n >= 2, 20):
                          break
                  else:
                      return None
                  # sleep-ok: the screenshot shows the dialog after it drew its contents (no event for that)
                  machine.sleep(2)
                  # smaller than the output, so that the app shows behind it
                  alice(
                      f"{SWAYMSG} '[app_id=\"xdg-desktop-portal-gtk\"] "
                      "floating enable, resize set 880 540, move position center'"
                  )
                  # sleep-ok: the dialog redraws at its new size before the screenshot (no event for that)
                  machine.sleep(2)
                  ids = sorted(v.get("app_id") or "" for v in views())
                  png = "/tmp/bench-filechooser.png"
                  alice(f"{GRIM} {png}")
                  machine.copy_from_machine(png)
                  alice(f"{WTYPE} -s 1000 -k Escape -s 300")
                  views_reach(lambda n: n <= 1, 20)
                  return ids

              # a few recent text files for the chooser's default view
              recent = f"{HOME}/Documents"
              names = ("meeting-notes.txt", "todo.txt", "packing-list.txt")
              alice(f"mkdir -p {recent} && cd {recent} && touch {' '.join(names)}")
              marks = "".join(
                  f'<bookmark href="file://{recent}/{n}" added="2026-12-0{i + 1}T10:00:00Z" '
                  f'modified="2026-12-0{i + 1}T10:00:00Z" visited="2026-12-0{i + 1}T10:00:00Z">'
                  '<info><metadata owner="http://freedesktop.org"><mime:mime-type type="text/plain"/>'
                  '<bookmark:applications><bookmark:application name="gnome-text-editor" '
                  f"exec=\"&apos;gnome-text-editor %u&apos;\" modified=\"2026-12-0{i + 1}T10:00:00Z\" "
                  'count="1"/></bookmark:applications></metadata></info></bookmark>'
                  for i, n in enumerate(names)
              )
              xbel = (
                  '<?xml version="1.0" encoding="UTF-8"?><xbel version="1.0" '
                  'xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" '
                  f'xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">{marks}</xbel>'
              )
              alice(f"mkdir -p {HOME}/.local/share && cat > {HOME}/.local/share/recently-used.xbel <<'EOF'\n{xbel}\nEOF")

              # Ctrl+O opens the file chooser in both (the second app only
              # if the first one's never shows up)
              shot = None
              for name in ("gnome-text-editor", "evince"):
                  _, ids = window_run(f"{SW}/{name}", f"shot-{name}", chooser)
                  machine.log(f"screenshot: {name}: windows {ids}")
                  if ids:
                      shot = (name, ids)
                      break
              check(shot is not None, "no file chooser appeared")
              assert shot is not None
              check(any("portal" in i for i in shot[1]), f"the file chooser is not the portal's: {shot}")
    '';
}
