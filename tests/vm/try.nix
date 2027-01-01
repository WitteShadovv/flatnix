# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-try: README.md's "Try it in a VM", as `nix run .#demo-vm` boots it
# (examples/demo-vm/configuration.nix, on the template's system).
#   * the commands are examples/demo-vm/commands.txt, which
#     examples/README.md shows verbatim (`just hygiene` checks that: a README-only change
#     skips the VM tests) and the VM's welcome terminal prints;
#   * the session starts by itself: getty logs `demo` in on tty1, sway
#     starts, and its first window is the welcome terminal (foot);
#   * every command of commands.txt runs, in order, with the environment of
#     that terminal's shell, and exits 0; each output line commands.txt
#     shows after it (`#   <line>`, or `#   <prefix> ...`) is in its output,
#     and every line the launcher prints (`flatnix-run[...]`) is one of
#     them, so that examples/README.md shows the launcher's own lines (such as the
#     one-time first-start line);
#   * the two apps started at the end (`gnome-calculator &`) open windows;
#   * `demo` can use sudo with the password the welcome text gives.
# A screenshot of the welcome terminal and one with both apps are in the
# test's output.
#
# Not covered: the `nix run` launcher itself (it opens a QEMU window) and the
# template's VM without the auto-login.
{
  flatnixModule,
  preconditionsOnly ? false,
  ...
}:

let
  commands = builtins.readFile ../../examples/demo-vm/commands.txt;
in
{
  name = "flatnix-try";

  nodes.machine = {
    imports = [
      flatnixModule
      ../../examples/demo-vm/configuration.nix
    ];
    # the template's VM settings are for `build-vm` (vmVariant) only
    virtualisation = {
      memorySize = 4096;
      cores = 2;
    };
  };

  testScript = ''
    import shlex

    COMMANDS = ${builtins.toJSON commands}
    PRECONDITIONS_ONLY = ${if preconditionsOnly then "True" else "False"}

    def parse(text):
        """commands.txt: (command, [expected lines]) in order; `\\` joins lines"""
        steps, cmd = [], None
        for line in text.splitlines():
            if cmd is not None and cmd.endswith("\\"):
                cmd = cmd + "\n" + line
                steps[-1] = (cmd, steps[-1][1])
            elif line.startswith("#   "):
                assert steps, f"output before the first command: {line}"
                steps[-1][1].append(line[4:].strip())
            elif line.startswith("#") or not line.strip():
                cmd = None
            else:
                cmd = line
                steps.append((cmd, []))
        return steps

    def matches(expected, line):
        if expected.endswith(" ..."):
            return line.startswith(expected[:-4])
        return line == expected

    machine.wait_for_unit("multi-user.target")
    machine.wait_until_succeeds("pgrep -u demo -x sway", timeout=180)
    foot = machine.wait_until_succeeds("pgrep -u demo -x foot", timeout=120).split()[0]
    shell = machine.wait_until_succeeds(f"pgrep -P {foot} -x bash", timeout=60).split()[0]

    # the welcome terminal's environment, for the commands below
    env = {}
    for kv in machine.succeed(f"tr '\\0' '\\n' < /proc/{shell}/environ").splitlines():
        k, sep, v = kv.partition("=")
        if sep and k.replace("_", "").isalnum():
            env[k] = v
    for k in ("WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "PATH"):
        assert k in env, f"the welcome terminal has no {k}: {sorted(env)}"
    machine.succeed(
        # root's file, readable by demo (/tmp's protected_regular keeps
        # root from writing a file of demo's there)
        "cat > /run/term.env <<'EOF'\n"
        + "".join(f"export {k}={shlex.quote(v)}\n" for k, v in env.items())
        + "EOF\nchmod 0644 /run/term.env"
    )
    # sleep-ok: foot draws the text it was given (no event for that)
    machine.sleep(3)
    machine.screenshot("welcome")

    if not PRECONDITIONS_ONLY:
        steps = parse(COMMANDS)
        assert len(steps) >= 5, steps
        for i, (cmd, expected) in enumerate(steps):
            script = f"/tmp/step{i}.sh"
            machine.succeed(f"cat > {script} <<'FLATNIX_EOF'\n{cmd}\nFLATNIX_EOF\nchmod 0644 {script}")
            # as the terminal's shell runs it: bash, in ~, with its environment;
            # output to a file, so that a background app does not hold the pipe
            status, _ = machine.execute(
                f"su -s /bin/sh demo -c '. /run/term.env; cd; exec bash {script}' "
                f"> /tmp/step{i}.out 2>&1 < /dev/null"
            )
            out = machine.succeed(f"cat /tmp/step{i}.out")
            machine.log(f"$ {cmd}\n{out}[exit {status}]")
            assert status == 0, f"`{cmd}` exited {status}:\n{out}"
            lines = [l.strip() for l in out.splitlines()]
            for e in expected:
                assert any(matches(e, l) for l in lines), f"`{cmd}`: no line `{e}` in:\n{out}"
            for l in lines:
                if l.startswith("flatnix-run["):
                    assert any(matches(e, l) for e in expected), (
                        f"`{cmd}`: the launcher printed a line commands.txt does not show: {l}"
                    )

        for app in ("org.gnome.Calculator", "org.gnome.TextEditor"):
            machine.wait_until_succeeds(
                f"su -s /bin/sh demo -c '. /run/term.env; swaymsg -t get_tree' | grep -q '\"app_id\": \"{app}\"'",
                timeout=180,
            )
        # sleep-ok: the apps draw their windows (no event for that)
        machine.sleep(3)
        machine.screenshot("apps")

        # the password the welcome text gives
        machine.succeed("su -s /bin/sh demo -c 'echo demo | sudo -S -k true'")
  '';
}
