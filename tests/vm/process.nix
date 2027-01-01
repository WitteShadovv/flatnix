# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-process: process, signal and terminal handling of flatnix-run
# (architecture.md 6.12). No compositor is needed; the test app (proc.py) is
# a terminal program with a desktop entry, wrapped with the strict profile.
#   * exit status: the app's exit code, and 128+N when the app dies of
#     signal N, are the launcher's exit status (as with `flatpak run`);
#   * SIGTERM, SIGHUP and SIGINT sent to the launcher's pid reach the app
#     (its handler runs), the launcher exits with the app's status, and no
#     process of the sandbox outlives the launcher;
#   * `timeout N <app>` terminates the app (consumer report: the app kept
#     running after timeout);
#   * a terminal app started from a non-job-control shell on a pty is in
#     the terminal's foreground process group: it reads stdin without being
#     stopped (SIGTTIN), and the shell gets the terminal back afterwards;
#   * in `app | pager` the pager reads the terminal while the app runs;
#   * an app that ignores SIGINT (^C in a TUI) keeps the launcher and the
#     terminal until it exits;
#   * job control: a stop of the sandbox's process group stops the launcher,
#     SIGCONT to the launcher resumes the sandbox;
#   * process groups: an app that runs kill(-1, SIGTERM), kill(0, SIGTERM)
#     and killpg(own group, SIGKILL) kills only the sandbox (the pid
#     namespace and the Landlock signal scope each keep all three in; the
#     sandbox's own process group, checked under job control, also keeps
#     kill(0) and killpg in): the launcher (its
#     cleanup removes the instance record) and the `sh -c` that started it
#     survive and get the app's death status (137), and a host process in
#     the launcher's own process group lives on. Without the pid namespace
#     or without the signal scope the check still passes. Without both,
#     kill(-1) kills the `sh -c` and the host process and it fails;
#   * the D-Bus proxy dies under a running app (SIGKILL; it ignores the
#     termination signals): the app and the launcher keep running, the
#     launcher reports it on stderr and in the journal, no bus socket the
#     app can find answers any more (it never reaches the host's bus), and
#     the proxy's stale sockets are removed (architecture.md 6.7, 6.12);
#   * stress: 20 concurrent instances of the app and 20 rapid restarts
#     leave no proxy, proxy socket, instance record or (after the next
#     launch's garbage collection) instance directory behind;
#   * resource limits (apps.<name>.limits): the instance's scope carries
#     MemoryMax, CPUQuota, IOWeight and TasksMax, and its cgroup the
#     matching memory.max, cpu.max and pids.max (not io.weight: the user
#     manager has no io controller delegated by default, so only the
#     property is checked);
#   * ephemeral runs (flatnix-run --ephemeral <appId>): the app starts with
#     an empty data directory that is not the real one, nothing it wrote is
#     left in ~/.var/app/<appId> or in the runtime directory after it
#     exits, and an ephemeral launch next to a normal instance of the same
#     app (and the other way round) is refused with 125.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  # run-on-pty CMD: run CMD under `sh -c` (no job control) as the session
  # leader of a new pty; stdin gets "hello" after 3 s and stays open
  # for a minute.
  onPty = pkgs.writeShellScript "vmtest-on-pty" ''
    # (the feeder is not waited for; its stray `sleep` carries no test mark)
    exec ${pkgs.coreutils}/bin/timeout 40 ${pkgs.util-linux}/bin/script -q -e -c "$1" /dev/null \
      < <(exec 2>/dev/null; sleep 3; printf 'hello\n'; exec sleep 60)
  '';
  # Unwrapped python on the host side of the pty (terminal checks).
  fgCheck = pkgs.writeShellScript "vmtest-fg-check" ''
    exec ${pkgs.python3}/bin/python3 -I -c 'import os; print("SHELLFG", os.tcgetpgrp(0) == os.getpgrp())'
  '';
in
{
  name = "flatnix-process";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix.enable = true;
      # Generous enough for every other check of this test. With limits
      # every launch here takes the limits path (the scope is always
      # created and its failure is fatal); the default path, without
      # limits, is covered by the other VM tests.
      security.flatnix.apps.flatnix-vmtest-proc.limits = {
        memoryMax = "1G";
        cpuQuota = 150;
        ioWeight = 50;
        tasksMax = 512;
      };
      users.users.${common.user}.packages = [ common.procApp ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        onPty = "${onPty}";
        fgCheck = "${fgCheck}";
      }
      // common.nodeCfg nodes
    )
    + ''
      machine.wait_for_unit("multi-user.target")
      machine.wait_for_unit(f"user@{UID}.service")
      if not CFG["preconditionsOnly"]:
          BIN = f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-proc"
          wrapper_script(BIN)
          failures: list[str] = []

          def soft(cond: bool, msg: str) -> None:
              if not cond:
                  machine.log(f"FAIL: {msg}")
                  failures.append(msg)

          def pat(mark: str) -> str:
              # a pgrep pattern that does not match the shell running pgrep
              return f"{mark[:-1]}[{mark[-1]}]"

          def gone(mark: str, timeout: int = 15) -> bool:
              """True once no process (launcher, bwrap, app) carries `mark`."""
              try:
                  machine.wait_until_succeeds(no_process(f"-f '{pat(mark)}'"), timeout=timeout)
                  return True
              except Exception:
                  machine.log(sh(f"ps -eo pid,ppid,pgid,sid,stat,args | grep -e '{pat(mark)}' || true"))
                  machine.log(sh(f"pkill -KILL -f '{pat(mark)}' || true"))
                  return False

          def start_bg(mark: str, mode: str = "wait") -> int:
              """Start the app from a non-job-control `sh -c` in its own session
              (the launcher is a plain child, like under timeout or a launcher
              script); return the launcher's pid once the app is ready."""
              out = f"/tmp/{mark}"
              alice(f"rm -f {out}.out {out}.rc {out}.sh; setsid -f sh -c "
                    f"'echo $$ >{out}.sh; {BIN} {mode} {mark} >{out}.out 2>&1 </dev/null; echo $? >{out}.rc' </dev/null >/dev/null 2>&1")
              machine.wait_until_succeeds(f"grep -q READY {out}.out", timeout=60)
              return launcher_of(f"{out}.sh")

          def launcher_of(sh_pid_file: str) -> int:
              """The launcher: the only child of the shell whose pid is in the file."""
              return int(sh(f"pgrep -P $(cat {sh_pid_file})").split()[0])

          def finish(mark: str) -> tuple[int, str]:
              machine.wait_until_succeeds(f"test -s /tmp/{mark}.rc", timeout=30)
              return int(sh(f"cat /tmp/{mark}.rc")), sh(f"cat /tmp/{mark}.out")

          with subtest("exit status propagates"):
              out = alice(f"{BIN} exit 7; echo rc=$?")
              soft("rc=7" in out, f"exit 7 -> {out!r}")
              out = alice(f"{BIN} exit 0; echo rc=$?")
              soft("rc=0" in out, f"exit 0 -> {out!r}")
              # bwrap reports an app killed by signal N as 128+N
              out = alice(f"{BIN} raise USR1; echo rc=$?")
              soft("rc=138" in out, f"raise USR1 -> {out!r}")
              # a child the launcher inherits across exec (`cmd & exec app`)
              # is not part of the sandbox: the launcher must not wait for it
              out = alice(f"timeout 15 sh -c 'sleep 30 </dev/null >/dev/null 2>&1 & exec {BIN} exit 3'; echo rc=$?")
              soft("rc=3" in out, f"inherited child: {out!r}")

          for sig, num in (("TERM", 15), ("HUP", 1), ("INT", 2)):
              with subtest(f"SIG{sig} to the launcher pid reaches the app"):
                  mark = f"vmproc-{sig.lower()}"
                  pid = start_bg(mark)
                  sh(f"kill -{sig} {pid}")
                  rc, out = finish(mark)
                  soft(f"GOT SIG{sig}" in out, f"SIG{sig}: the app's handler did not run: {out!r}")
                  # the handler exits 100+N; that status is the launcher's
                  soft(rc == 100 + num, f"SIG{sig}: launcher exit {rc}, want {100 + num}")
                  soft(gone(mark), f"SIG{sig}: sandbox processes outlive the launcher")

          with subtest("timeout terminates the app"):
              mark = "vmproc-timeout"
              # timeout(1) with a limit the test never reaches, started as
              # start_bg starts the launcher; once the app is ready, SIGALRM to
              # timeout is its own expiry (coreutils: it sends SIGTERM to its
              # child and exits 124), whatever the sandbox's start-up time.
              # Output to a file: a leftover app would keep a pipe open.
              out_ = f"/tmp/{mark}"
              alice(f"rm -f {out_}.out {out_}.rc {out_}.sh; setsid -f sh -c "
                    f"'echo $$ >{out_}.sh; timeout 600 {BIN} wait {mark} >{out_}.out 2>&1 </dev/null; echo $? >{out_}.rc' "
                    "</dev/null >/dev/null 2>&1")
              machine.wait_until_succeeds(f"grep -q READY {out_}.out", timeout=60)
              tpid = launcher_of(f"{out_}.sh")
              soft(sh(f"ps -o comm= -p {tpid}").strip() == "timeout", f"timeout: pid {tpid} is not timeout(1)")
              sh(f"kill -ALRM {tpid}")
              rc, out = finish(mark)
              soft("READY" in out, f"timeout: app did not start: {out!r}")
              soft("GOT SIGTERM" in out, f"timeout: SIGTERM did not reach the app: {out!r}")
              soft(rc == 124, f"timeout: exit {rc}, want 124: {out!r}")
              soft(gone(mark), "timeout: the app outlives `timeout`")

          with subtest("a terminal app keeps its controlling terminal"):
              rc = alice(f"{CFG['onPty']} \"{BIN} tty; echo rc=\\$?; {CFG['fgCheck']}\" >/tmp/vmproc-tty.out 2>&1 </dev/null; echo script-rc=$?")
              out = sh("cat /tmp/vmproc-tty.out") + rc
              machine.log(out)
              m = re.search(r"TTY (\{.*\})", out)
              soft(m is not None, f"tty: no report: {out!r}")
              if m is not None:
                  rep = json.loads(m.group(1))
                  soft(rep["isatty"], f"tty: stdin is not a terminal: {rep}")
                  # (tcgetpgrp/getpgrp are 0 inside the pid namespace, so "fg"
                  # proves nothing; reading stdin without SIGTTIN does)
              soft("READ:hello" in out, f"tty: the app could not read the terminal: {out!r}")
              soft(re.search(r"(?m)^rc=0", out.replace("\r", "")) is not None, f"tty: {out!r}")
              soft("SHELLFG True" in out, f"tty: the shell did not get the terminal back: {out!r}")
              soft("script-rc=0" in out, f"tty: {out!r}")
              soft(gone("proc.py tty"), "tty: leftover processes")

          with subtest("a pager after the app keeps the terminal"):
              # the pager opens the terminal once the app runs: by then the
              # launcher has given the terminal away or left it alone
              mark = "vmproc-pager"
              alice(f"rm -f /tmp/{mark}.out; setsid -f {CFG['onPty']} "
                    f"\"{BIN} wait {mark} | {{ read r; read x </dev/tty; echo PAGER:\\$r:\\$x; }}\" >/tmp/{mark}.out 2>&1 </dev/null")
              try:
                  machine.wait_until_succeeds(f"grep -q PAGER: /tmp/{mark}.out", timeout=60)
              except Exception:
                  pass
              out = sh(f"cat /tmp/{mark}.out")
              soft("PAGER:READY:hello" in out, f"pager: it could not read the terminal: {out!r}")
              machine.execute(f"pkill -TERM -f 'proc.py wait {pat(mark)}'")
              soft(gone(mark), "pager: leftover processes")

          with subtest("an app that ignores SIGINT keeps the launcher and the terminal"):
              mark = "vmproc-ignint"
              alice(f"rm -f /tmp/{mark}.out; setsid -f {CFG['onPty']} \"echo \\$\\$ >/tmp/{mark}.sh; {BIN} ignore {mark}; echo rc=\\$?; {CFG['fgCheck']}\" "
                    f">/tmp/{mark}.out 2>&1 </dev/null")
              machine.wait_until_succeeds(f"grep -q READY /tmp/{mark}.out", timeout=60)
              app = sh(f"pgrep -f 'python3.*proc.py ignore {pat(mark)}'").split()[0]
              pgid = sh(f"ps -o pgid= -p {app}").strip()
              launcher = launcher_of(f"/tmp/{mark}.sh")
              # the terminal's foreground group (tpgid) is the sandbox's group
              tpgid = sh(f"ps -o tpgid= -p {app}").strip()
              soft(tpgid == pgid, f"ignint: terminal foreground group {tpgid}, sandbox group {pgid}")
              # what the terminal does on ^C: SIGINT to its foreground group
              sh(f"kill -INT -- -{pgid}")
              # sleep-ok: a process that ignores SIGINT gives no event; one that did not would be gone within 2 s
              sh("sleep 2")
              soft(machine.execute(f"kill -0 {app}")[0] == 0, "ignint: the app died of an ignored SIGINT")
              soft(machine.execute(f"kill -0 {launcher}")[0] == 0, "ignint: the launcher returned while the app runs")
              soft(sh(f"ps -o tpgid= -p {app}").strip() == pgid, "ignint: the sandbox lost the terminal after ^C")
              machine.execute(f"kill -TERM {launcher}")
              machine.wait_until_succeeds(f"grep -q SHELLFG /tmp/{mark}.out", timeout=30)
              out = sh(f"cat /tmp/{mark}.out")
              machine.log(out)
              soft("GOT SIGTERM" in out and "rc=115" in out, f"ignint: {out!r}")
              soft("SHELLFG True" in out, f"ignint: the shell did not get the terminal back: {out!r}")
              soft(gone(mark), "ignint: leftover processes")

          with subtest("job control: stop and continue"):
              mark = "vmproc-stop"
              pid = start_bg(mark)
              app = sh(f"pgrep -f 'python3.*proc.py wait {pat(mark)}'").split()[0]
              pgid = sh(f"ps -o pgid= -p {app}").strip()
              soft(pgid != sh(f"ps -o pgid= -p {pid}").strip(), "the sandbox shares the launcher's process group (CVE-2026-97029)")
              sh(f"kill -TSTP -- -{pgid}")
              try:
                  machine.wait_until_succeeds(f"ps -o stat= -p {pid} | grep -q T", timeout=10)
              except Exception:
                  soft(False, "stop: the launcher did not stop with the sandbox")
              sh(f"kill -CONT {pid}")
              try:
                  machine.wait_until_succeeds(f"ps -o stat= -p {app} | grep -qv T", timeout=10)
              except Exception:
                  soft(False, "stop: SIGCONT to the launcher did not resume the app")
              sh(f"kill -TERM {pid}")
              rc, out = finish(mark)
              soft("GOT SIGTERM" in out and rc == 115, f"stop: {rc} {out!r}")
              soft(gone(mark), "stop: leftover processes")

          with subtest("kill(-1), kill(0) and killpg in the sandbox reach only the sandbox"):
              mark = "vmproc-killgrp"
              out = f"/tmp/{mark}"
              # a sibling in the launcher's process group: `sh -c` has no job
              # control, so the launcher, the shell and the sleeper share it
              alice(f"rm -f {out}.out {out}.rc {out}.sh {out}.sib; setsid -f sh -c "
                    f"'echo $$ >{out}.sh; sleep 3017 </dev/null >/dev/null 2>&1 & echo $! >{out}.sib; "
                    f"{BIN} killgrp {mark} >{out}.out 2>&1 </dev/null; echo $? >{out}.rc' </dev/null >/dev/null 2>&1")
              try:
                  machine.wait_until_succeeds(f"test -s {out}.rc", timeout=60)
                  rc = int(sh(f"cat {out}.rc"))
              except Exception:
                  rc = -1
              txt = sh(f"cat {out}.out || true")
              machine.log(f"killgrp: rc={rc} {txt!r}")
              # the shell ran on after the launcher returned, with the app's
              # status: the app died of SIGKILL (128 + 9)
              soft(rc == 137, f"killgrp: the starting shell did not get the app's status: rc={rc} {txt!r}")
              sib = sh(f"cat {out}.sib").strip()
              soft(machine.execute(f"kill -0 {sib}")[0] == 0, "killgrp: a host process in the launcher's group was killed")
              m = re.search(r"IID (\d+)", txt)
              soft(m is not None, f"killgrp: no instance id: {txt!r}")
              if m is not None:
                  # the launcher's own cleanup ran: it was not killed with the app
                  soft(machine.execute(f"test -e {RUNTIME}/.flatnix/instances/{m.group(1)}.json")[0] != 0,
                       "killgrp: the instance record is left (the launcher died with the app)")
              machine.execute(f"kill {sib}")
              soft(gone(mark), "killgrp: leftover processes")

          def proxies() -> list[int]:
              return [int(p) for p in sh(f"pgrep -u {CFG['user']} -x xdg-dbus-proxy || true").split()]

          def proxy_of(iid: str) -> int | None:
              """The xdg-dbus-proxy of instance `iid` (its /.flatpak-info)."""
              for p in proxies():
                  info = sh(f"cat /proc/{p}/root/.flatpak-info 2>/dev/null || true")
                  if re.search(rf"(?m)^instance-id={iid}$", info):
                      return p
              return None

          def listing(d: str) -> set[str]:
              return set(sh(f"ls -A {d} 2>/dev/null || true").split())

          with subtest("the D-Bus proxy dies under a running app"):
              mark = "vmproc-proxydeath"
              out_ = f"/tmp/{mark}"
              socks0 = listing(f"{RUNTIME}/.dbus-proxy")
              pid = start_bg(mark, "bus")
              txt = sh(f"cat {out_}.out")
              m = re.search(r"IID (\d+)", txt)
              b = re.search(r"BUS (\{.*\})", txt)
              soft(m is not None and b is not None, f"proxydeath: no instance id or bus probe: {txt!r}")
              ppid = proxy_of(m.group(1)) if m is not None else None
              soft(ppid is not None, f"proxydeath: no proxy for the instance (proxies: {proxies()})")
              if b is not None and ppid is not None:
                  before = json.loads(b.group(1))
                  machine.log(f"proxydeath: before: {before}")
                  soft("ok" in before.values(), f"proxydeath: no bus answered through the proxy: {before}")
                  ours = listing(f"{RUNTIME}/.dbus-proxy") - socks0
                  soft(ours != set(), "proxydeath: the proxy has no sockets")
                  sh(f"kill -KILL {ppid}")
                  try:
                      machine.wait_until_succeeds(f"grep -q 'D-Bus proxy exited' {out_}.out", timeout=30)
                  except Exception:
                      soft(False, f"proxydeath: no message on stderr: {sh(f'cat {out_}.out')!r}")
                  try:
                      machine.wait_until_succeeds("journalctl -t flatnix-run -o cat | grep -q 'D-Bus proxy exited'", timeout=30)
                  except Exception:
                      soft(False, "proxydeath: no journal line")
                  soft(machine.execute(f"kill -0 {pid}")[0] == 0, "proxydeath: the launcher returned")
                  soft(machine.execute(f"pgrep -f 'python3.*proc.py bus {pat(mark)}'")[0] == 0,
                       "proxydeath: the app was stopped")
                  sh(f"kill -USR1 {pid}")
                  try:
                      machine.wait_until_succeeds(f"test $(grep -c '^BUS ' {out_}.out) -ge 2", timeout=30)
                      after = json.loads(sh(f"grep '^BUS ' {out_}.out | tail -n 1")[4:])
                      machine.log(f"proxydeath: after: {after}")
                      soft(all(v != "ok" for v in after.values()),
                           f"proxydeath: a bus still answers after the proxy died: {after}")
                  except Exception:
                      soft(False, "proxydeath: the app did not probe its buses again")
                  left = ours & listing(f"{RUNTIME}/.dbus-proxy")
                  soft(left == set(), f"proxydeath: stale proxy sockets left: {left}")
              sh(f"kill -TERM {pid}")
              rc, out = finish(mark)
              soft("GOT SIGTERM" in out and rc == 115, f"proxydeath: {rc} {out!r}")
              soft(gone(mark), "proxydeath: leftover processes")

          with subtest("stress: concurrent launches and rapid restarts leak nothing"):
              mark = "vmproc-stress"
              n = 20
              socks0 = listing(f"{RUNTIME}/.dbus-proxy")
              recs0 = listing(f"{RUNTIME}/.flatnix/instances")
              soft(proxies() == [], f"stress: proxies before the test: {proxies()}")
              # a normal exit must not be reported as a dead proxy
              died = "journalctl -t flatnix-run -o cat | grep -c 'D-Bus proxy exited' || true"
              died0 = int(sh(died).strip() or 0)

              def leaks(phase: str) -> None:
                  try:
                      machine.wait_until_succeeds(no_process(f"-u {CFG['user']} -x xdg-dbus-proxy"), timeout=30)
                  except Exception:
                      soft(False, f"stress ({phase}): proxies left: {proxies()}")
                  socks = listing(f"{RUNTIME}/.dbus-proxy") - socks0
                  soft(socks == set(), f"stress ({phase}): proxy sockets left: {socks}")
                  recs = listing(f"{RUNTIME}/.flatnix/instances") - recs0
                  soft(recs == set(), f"stress ({phase}): instance records left: {recs}")
                  soft(gone(mark), f"stress ({phase}): leftover processes")

              alice(f"rm -f /tmp/{mark}-*; for i in $(seq 1 {n}); do setsid -f sh -c "
                    f"\"echo \\$\\$ >/tmp/{mark}-$i.sh; {BIN} wait {mark}-$i >/tmp/{mark}-$i.out 2>&1 </dev/null; "
                    f"echo \\$? >/tmp/{mark}-$i.rc\" </dev/null >/dev/null 2>&1; done")
              try:
                  machine.wait_until_succeeds(f"test $(grep -l READY /tmp/{mark}-*.out | wc -l) -eq {n}", timeout=240)
              except Exception:
                  soft(False, f"stress: not all {n} instances started: {sh(f'tail -n 3 /tmp/{mark}-*.out || true')!r}")
              running = len(proxies())
              soft(running == n, f"stress: {running} proxies for {n} instances")
              for i in range(1, n + 1):
                  machine.execute(f"kill -TERM $(pgrep -P $(cat /tmp/{mark}-{i}.sh))")
              rcs = []
              for i in range(1, n + 1):
                  try:
                      machine.wait_until_succeeds(f"test -s /tmp/{mark}-{i}.rc", timeout=60)
                      rcs.append(int(sh(f"cat /tmp/{mark}-{i}.rc")))
                  except Exception:
                      rcs.append(-1)
              soft(rcs == [115] * n, f"stress: exit codes of the concurrent instances: {rcs}")
              leaks("concurrent")

              soft(machine.execute(f"grep -l 'D-Bus proxy exited' /tmp/{mark}-*.out")[0] != 0,
                   "stress: a normal exit was reported as a dead D-Bus proxy (concurrent)")

              out = alice(f"for i in $(seq 1 {n}); do {BIN} exit 0 2>&1 || echo FAIL $i; done; echo DONE")
              soft("DONE" in out and "FAIL" not in out, f"stress: rapid restarts: {out!r}")
              soft("D-Bus proxy exited" not in out,
                   "stress: a normal exit was reported as a dead D-Bus proxy (restarts)")
              leaks("restarts")
              died1 = int(sh(died).strip() or 0)
              soft(died1 == died0, f"stress: {died1 - died0} journal lines about a dead D-Bus proxy")

              # instance directories go at the next launch's garbage
              # collection (unlocked and older than 3 s, as in Flatpak)
              # sleep-ok: the directories must age past the 3 s threshold; there is no event to wait for
              sh("sleep 4")
              alice(f"{BIN} exit 0")
              dirs = [d for d in listing(f"{RUNTIME}/.flatpak") if d.isdigit()]
              soft(len(dirs) <= 1, f"stress: instance directories left after garbage collection: {sorted(dirs)}")

          RUN, PROFILE, _orig = wrapper_script(BIN)
          APP_ID = json.loads(sh(f"cat {PROFILE}"))["appId"]
          DATA = f"/home/{CFG['user']}/.var/app/{APP_ID}"

          with subtest("resource limits reach the scope"):
              mark = "vmproc-limits"
              pid = start_bg(mark)
              # the launcher's own cgroup names the scope; unit names escape
              # "-" in the app id as \x2d, so it is not matched by app id
              cgline = sh(f"cat /proc/{pid}/cgroup").strip()
              machine.log(f"launcher cgroup: {cgline!r}")
              scope = cgline.rsplit("/", 1)[-1]
              soft(scope.startswith("app-flatnix-") and scope.endswith(".scope"),
                   f"limits: the launcher is not in an app scope: {cgline!r}")
              if scope.endswith(".scope"):
                  props = alice(f"systemctl --user show {shlex.quote(scope)} -p MemoryMax -p CPUQuotaPerSecUSec -p IOWeight -p TasksMax -p ControlGroup")
                  machine.log(props)
                  for want in ("MemoryMax=1073741824", "IOWeight=50", "TasksMax=512"):
                      soft(want in props.split("\n"), f"limits: {want} missing: {props!r}")
                  soft(re.search(r"^CPUQuotaPerSecUSec=1\.5(0*)s$", props, re.M) is not None,
                       f"limits: CPUQuotaPerSecUSec is not 1.5s: {props!r}")
                  cg = re.search(r"^ControlGroup=(\S+)$", props, re.M)
                  if cg is not None:
                      d = f"/sys/fs/cgroup{cg.group(1)}"
                      for f, want in (("memory.max", "1073741824"), ("pids.max", "512"), ("cpu.max", "150000 100000")):
                          st, got = machine.execute(f"cat {shlex.quote(d + '/' + f)}")
                          soft(st == 0 and got.strip() == want, f"limits: {f} is {got.strip()!r}, want {want!r}")
              sh(f"kill -TERM {pid}")
              finish(mark)
              soft(gone(mark), "limits: leftover processes")

          with subtest("an ephemeral run leaves nothing behind"):
              # a file of a normal run, which the ephemeral run must not see
              alice(f"{BIN} write vmproc-persistent")
              soft(machine.execute(f"test -f {DATA}/data/vmproc-persistent")[0] == 0,
                   "ephemeral: the normal run did not write its data directory")
              out = alice(f"{RUN} --ephemeral {APP_ID} write vmproc-ephemeral; echo rc=$?")
              machine.log(f"ephemeral: {out!r}")
              soft("WROTE" in out and "rc=0" in out, f"ephemeral: the run failed: {out!r}")
              seen = re.search(r"^SEEN (.*)$", out, re.M)
              soft(seen is not None and json.loads(seen.group(1)) == [],
                   f"ephemeral: the data directory was not empty: {out!r}")
              iid = re.search(r"IID (\d+)", out)
              soft(iid is not None, f"ephemeral: no instance id: {out!r}")
              for sub in ("data", "config", "cache"):
                  soft(machine.execute(f"test -e {DATA}/{sub}/vmproc-ephemeral")[0] != 0,
                       f"ephemeral: {sub}/vmproc-ephemeral reached the real data directory")
              left = sh(f"find {RUNTIME} -xdev -name vmproc-ephemeral 2>/dev/null || true").strip()
              soft(left == "", f"ephemeral: files left in the runtime directory: {left!r}")
              if iid is not None:
                  soft(machine.execute(f"test -e {RUNTIME}/.flatpak/{iid.group(1)}-private/app-data")[0] != 0,
                       "ephemeral: the instance's data directory is left")
              soft(machine.execute(f"test -f {DATA}/data/vmproc-persistent")[0] == 0,
                   "ephemeral: the real data directory lost a file")

          with subtest("ephemeral and normal instances of one app do not mix"):
              mark = "vmproc-mixnormal"
              pid = start_bg(mark)
              st, out = machine.execute(as_alice(f"{RUN} --ephemeral {APP_ID} exit 0 2>&1"))
              soft(st == 125 and "persistent data" in out, f"mix: ephemeral next to a normal instance: {st} {out!r}")
              sh(f"kill -TERM {pid}")
              finish(mark)
              soft(gone(mark), "mix: leftover processes (normal)")
              mark = "vmproc-mixeph"
              out = f"/tmp/{mark}"
              alice(f"rm -f {out}.out {out}.rc {out}.sh; setsid -f sh -c "
                    f"'echo $$ >{out}.sh; {RUN} --ephemeral {APP_ID} wait {mark} >{out}.out 2>&1 </dev/null; echo $? >{out}.rc' </dev/null >/dev/null 2>&1")
              machine.wait_until_succeeds(f"grep -q READY {out}.out", timeout=60)
              epid = launcher_of(f"{out}.sh")
              st, txt = machine.execute(as_alice(f"{BIN} exit 0 2>&1"))
              soft(st == 125 and "ephemeral instance" in txt, f"mix: a normal run next to an ephemeral one: {st} {txt!r}")
              # a second ephemeral instance may run next to the first
              txt = alice(f"{RUN} --ephemeral {APP_ID} exit 0; echo rc=$?")
              soft("rc=0" in txt, f"mix: a second ephemeral instance was refused: {txt!r}")
              sh(f"kill -TERM {epid}")
              finish(mark)
              soft(gone(mark), "mix: leftover processes (ephemeral)")

          check(failures == [], "process handling:\n  " + "\n  ".join(failures))
    '';
}
