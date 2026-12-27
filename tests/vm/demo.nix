# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-demo: the README's demo (docs/media/demo.gif, demo.png, demo.txt; `just
# demo`, scripts/media-demo). Not a regression test, and not run in CI
# (tests/vm/ci-groups.json "ondemand").
#
# In the headless sway session of the VM tests, a terminal (foot, which
# flatnix leaves unsandboxed: terminals are built-in excludes) runs a fixed
# script of real commands as the test user alice and prints each one before
# it runs it:
#   * `cat ~/.ssh/id_ed25519` on the host: a test file the VM creates, not a
#     key;
#   * the same `cat` inside GNOME Calculator's sandbox (`flatpak run`
#     through flatnix's shim) and inside GNOME Text Editor's, whose Flathub
#     permissions grant `host`;
#   * the report's lines for GNOME Text Editor;
#   * then, on a cleared screen, GNOME Calculator itself, sandboxed, and
#     `flatnix info org.gnome.Calculator --show-permissions`.
# Both apps are started once before the recording, so that the launcher's
# one-time first-start notice is not in it. grim captures the screen about
# twice a second; ffmpeg turns the frames into an animated GIF at the
# screen's size (1280x800) with each frame's real duration. The test copies
# the GIF, a still of the screen with the reads and the report (PNG) and
# the terminal's transcript to its output. The checks make sure the demo shows what its captions say: the
# host read prints the file, the read in Calculator's sandbox fails, the
# read in Text Editor's prints it, the report marks Text Editor "not
# meaningfully sandboxed", Calculator's window opens and flatnix info
# prints its permissions, and the launcher printed nothing of its own.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  calcId = "org.gnome.Calculator";
  editorId = "org.gnome.TextEditor";

  # The terminal's script. `step` prints a command, waits so that a reader
  # can read it, runs it with the terminal's bash and waits again. The
  # output is the commands' own; `tee` keeps a transcript for the test.
  demoScript = pkgs.writeShellScript "flatnix-demo" ''
    export PATH=/run/wrappers/bin:/run/current-system/sw/bin
    export HOME=${common.home}
    cd "$HOME"
    exec > >(tee /tmp/demo.transcript) 2>&1
    n=0
    note() { printf '\033[2m# %s\033[0m\n' "$@"; }
    # each step's output also goes to /tmp/demo.step<n> for the checks
    step() {
      n=$((n + 1))
      printf '\033[1;32m$\033[0m \033[1m%s\033[0m\n' "$1"
      sleep 1.5
      bash -c "$1" 2>&1 | tee /tmp/demo.step$n
      echo
      sleep 3
    }
    sleep 1
    note "foot is a terminal, which flatnix leaves unsandboxed:"
    step "cat ~/.ssh/id_ed25519"
    note "the same file from inside GNOME Calculator's sandbox:"
    # `; echo` keeps bash's own status 0: the launcher's start-failure
    # advice is for apps, not for a command that printed its error
    step "flatpak run --user --command=bash ${calcId} -c 'cat ~/.ssh/id_ed25519; echo \"exit status \$?\"'"
    note "GNOME Text Editor's Flathub permissions grant the whole host (host)," \
      "as they do for about 20 of Flathub's 100 most installed apps:"
    step "flatpak run --user --command=bash ${editorId} -c 'cat ~/.ssh/id_ed25519; echo \"exit status \$?\"'"
    note "the report flags it:"
    step "flatnix report | grep -A5 '^    ${editorId} '"
    # the test takes the still image (demo.png) now
    touch /tmp/demo.contrast
    sleep 3
    clear
    note "GNOME Calculator, sandboxed, and the permissions it runs with:"
    # not through step: a background app would keep tee's pipe open
    printf '\033[1;32m$\033[0m \033[1m%s\033[0m\n' "gnome-calculator &"
    sleep 1.5
    gnome-calculator > /dev/null 2>&1 &
    # the test touches /tmp/demo.window once the window is up
    for _ in $(seq 240); do [ -e /tmp/demo.window ] && break; sleep 0.5; done
    sleep 1
    step "flatnix info ${calcId} --show-permissions"
    sleep 2
    touch /tmp/demo.done
    exec sleep infinity
  '';
in
{
  name = "flatnix-demo";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix.enable = true;
      environment.systemPackages = [
        pkgs.gnome-calculator
        pkgs.gnome-text-editor
        pkgs.foot
        pkgs.grim
      ];
      fonts.packages = [ pkgs.dejavu_fonts ];
      virtualisation.memorySize = pkgs.lib.mkForce 3072;
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      SWAYMSG = "${pkgs.sway}/bin/swaymsg"
      GRIM = "${pkgs.grim}/bin/grim"
      FFMPEG = "${pkgs.ffmpeg-headless}/bin/ffmpeg"
      FOOT = "/run/current-system/sw/bin/foot"

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("demo: a terminal, two sandboxes and an app window"):
              # the file the demo reads: a test file, not a key
              alice(
                  f"mkdir -m 0700 -p {HOME}/.ssh && "
                  f"printf 'not a real key: a test file in the VM, readable only by alice\\n' > {HOME}/.ssh/id_ed25519 && "
                  f"chmod 0600 {HOME}/.ssh/id_ed25519"
              )
              # the app's window floats at the right, over the terminal
              alice(
                  f"{SWAYMSG} 'for_window [app_id=\"${calcId}\"] "
                  "\"floating enable, move position 840 110\"'"
              )
              # one start of each app before the recording, so that the
              # launcher's one-time first-start notice is not in it
              for app in ("${calcId}", "${editorId}"):
                  alice(f"flatpak run --user --command=true {app}")
              sh("rm -rf /tmp/frames /tmp/demo.done /tmp/demo.window /tmp/demo.contrast /tmp/demo.png && mkdir -m 0777 /tmp/frames")
              alice(
                  f"{SWAYMSG} exec '{FOOT} -o font=monospace:size=14 ${demoScript}'"
              )
              machine.wait_until_succeeds(as_alice(f"{SWAYMSG} -t get_tree | grep -q '\"app_id\": \"foot\"'"), timeout=30)
              # frames, named by their capture time in ns, until the script ends
              sh(
                  as_alice(
                      "while [ ! -e /tmp/demo.done ]; do "
                      f"{GRIM} -l 1 /tmp/frames/$(date +%s%N).png; sleep 0.4; done"
                  )
                  + " >/tmp/frames.log 2>&1 &"
              )
              # the still image: the screen with the reads and the report
              machine.wait_for_file("/tmp/demo.contrast", timeout=240)
              # sleep-ok: the terminal draws the report's lines (no event for that)
              machine.sleep(1)
              alice(f"{GRIM} -l 1 /tmp/demo.png")
              machine.wait_until_succeeds(
                  as_alice(f"{SWAYMSG} -t get_tree | grep -q '\"app_id\": \"${calcId}\"'"), timeout=300
              )
              sh("touch /tmp/demo.window")
              machine.wait_for_file("/tmp/demo.done", timeout=60)
              # sleep-ok: the capture loop writes its last frame
              machine.sleep(1)

              machine.log(sh("cat /tmp/demo.transcript"))
              out = {i: sh(f"cat /tmp/demo.step{i}") for i in range(1, 6)}
              check("not a real key" in out[1], f"the host read did not print the file: {out[1]}")
              check(
                  f"{HOME}/.ssh/id_ed25519: No such file or directory" in out[2] and "not a real key" not in out[2],
                  f"the read in Calculator's sandbox did not fail: {out[2]}",
              )
              check("not a real key" in out[3], f"the read in Text Editor's sandbox did not print the file: {out[3]}")
              check("not meaningfully sandboxed" in out[4], f"the report does not flag Text Editor: {out[4]}")
              check("[Context]" in out[5], f"flatnix info printed no permissions: {out[5]}")
              # neither the launcher's first-start notice nor its start-failure
              # advice: both apps were started once before the recording
              check("flatnix-run[" not in sh("cat /tmp/demo.transcript"), "the launcher printed a notice")

              # ffmpeg's concat list: each frame for as long as it was on screen,
              # the last one for 4 s more
              frames = sorted(sh("ls /tmp/frames").split())
              check(len(frames) > 20, f"only {len(frames)} frames")
              ts = [int(f.removesuffix(".png")) for f in frames]
              lines = []
              for i, f in enumerate(frames):
                  dur = (ts[i + 1] - ts[i]) / 1e9 if i + 1 < len(frames) else 4.0
                  lines += [f"file '/tmp/frames/{f}'", f"duration {dur:.3f}"]
              lines.append(f"file '/tmp/frames/{frames[-1]}'")
              sh("cat > /tmp/frames.txt <<'EOF'\n" + "\n".join(lines) + "\nEOF")
              sh(
                  f"{FFMPEG} -loglevel error -f concat -safe 0 -i /tmp/frames.txt "
                  "-vf 'split[a][b];[a]palettegen=max_colors=64:stats_mode=diff[p];"
                  "[b][p]paletteuse=dither=none:diff_mode=rectangle' -fps_mode vfr -loop 0 /tmp/demo.gif"
              )
              sh("cp /tmp/demo.transcript /tmp/demo.txt")
              for f in ("demo.gif", "demo.png", "demo.txt"):
                  machine.copy_from_machine(f"/tmp/{f}")
    '';
}
