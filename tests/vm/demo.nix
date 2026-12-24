# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-demo: the screenshots behind the README's demo (docs/media/demo.*;
# `just demo`, scripts/media-demo, the storyboard in docs/media/README.md).
# Not a regression test, and not run in CI (tests/vm/ci-groups.json
# "ondemand").
#
# In the headless sway session of the VM tests, a terminal (foot, which
# flatnix leaves unsandboxed: terminals are built-in excludes) runs a fixed
# script of real commands as the test user alice, scene by scene. The
# script prints each command, asks for a screenshot ("snap"), runs it, prints
# its output and asks for another; it also records where on the terminal's
# grid each command and its output start (the terminal's own answer to a
# cursor-position query) and the terminal's cell size, so that the renderer
# (scripts/media-demo-render) can draw its marks on exact text positions. A
# loop in the session takes each screenshot with grim, together with sway's
# window tree (window positions). The scenes:
#   1. the problem: `cat ~/.ssh/id_ed25519` (a test file, not a key) in the
#      terminal, then GNOME Text Editor as nixpkgs ships it (not wrapped by
#      flatnix) opening it;
#   2. with flatnix: the same read inside GNOME Calculator's sandbox fails,
#      and Calculator, sandboxed, opens and computes 12×7;
#   3. why: `flatnix info org.gnome.Calculator --show-permissions` and
#      `--file-access ~/.ssh`;
#   4. honest limits: inside GNOME Text Editor's sandbox, whose Flathub
#      permissions grant `host`, the read prints the file, and the report
#      flags the app;
#   5. the fix: one line of Nix (demo-fix.nix), a switch to the system
#      built with it (a specialisation, built with the VM), and the read in
#      Text Editor's sandbox fails.
# The checks make sure that each caption of the storyboard holds; see
# docs/media/README.md.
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
  # GNOME Text Editor as nixpkgs ships it: the test's own pkgs, which
  # flatnix does not wrap (the node's systemPackages are wrapped)
  rawEditor = "${pkgs.gnome-text-editor}/bin/gnome-text-editor";
  # the read each scene runs inside an app's sandbox; `|| true` keeps
  # bash's own status 0, so that the launcher's start-failure advice (for
  # apps that fail to start) is not added to a command that printed its
  # error
  readIn = id: "flatpak run --user --command=bash ${id} -c 'cat ~/.ssh/id_ed25519 || true'";
  # a script line that runs `step` with the command `c`, read from a file
  # so that its quotes reach bash as they are
  step = c: ''step "$(< ${pkgs.writeText "flatnix-demo-cmd" c})"'';

  # The terminal's script. Commands run with the terminal's bash, their
  # output goes to a file and then to the terminal (so that a cursor query
  # after it is answered after the output is drawn). /tmp/demo/marks gets
  # one line per event: `cell <h> <w>`, `grid <rows> <cols>`,
  # `scene <n>`, `cmd <n> <row>`, `end <n> <row>`, `rc <n> <status>`,
  # `snap <name>`.
  demoScript = pkgs.writeShellScript "flatnix-demo" ''
    export PATH=/run/wrappers/bin:/run/current-system/sw/bin
    export HOME=${common.home}
    cd "$HOME"
    D=/tmp/demo
    # the terminal's answers to queries must not be echoed on the screen
    stty -echo < /dev/tty
    # the script's own errors go to a file, not on the screen
    exec 2>> $D/script.err
    # job control: each command runs in a process group of its own
    set -m
    mark() { echo "$*" >> $D/marks; }
    # the terminal's answer to a query, read from the tty
    row() {
      local r
      # nothing typed into the terminal may answer for it
      while IFS= read -rs -t 0.05 -n 1000 _ < /dev/tty; do :; done
      printf '\033[6n' > /dev/tty
      IFS='[;' read -rs -d R _ r _ < /dev/tty
      echo "$r"
    }
    snap() {
      # sleep-ok: foot draws what was printed
      sleep 0.5
      mark snap "$1"
      touch "$D/req.$1"
      while [ -e "$D/req.$1" ]; do sleep 0.1; done
    }
    n=0
    step() {
      n=$((n + 1))
      mark cmd $n "$(row)"
      printf '%s\n' "$1" > $D/cmd.$n
      printf '\033[1;32m$\033[0m \033[1m%s\033[0m' "$1"
      printf '$ %s\n' "$1" >> $D/transcript
      snap s$n-cmd
      printf '\n'
      # in a process group of its own, as an interactive shell runs a
      # command: an app started with `&` must not take the terminal
      bash -c "$1" > $D/step.$n 2>&1 < /dev/null &
      wait $!
      mark rc $n $?
      cat $D/step.$n
      cat $D/step.$n >> $D/transcript
      mark end $n "$(row)"
      snap s$n-out
    }
    scene() {
      clear
      mark scene "$1"
      printf '\n' >> $D/transcript
    }
    # wait for a window of app_id $1 (whose title contains $2), record its pid
    waitwin() {
      for _ in $(seq 600); do
        ${pkgs.sway}/bin/swaymsg -t get_tree | jq -e --arg a "$1" --arg t "''${2:-}" \
          '[.. | objects | select(.app_id? == $a and ((.name // "") | contains($t)))] | first | .pid' \
          > $D/pid.$1 2>/dev/null && return 0
        sleep 0.2
      done
      return 1
    }
    # for the checks, not on the screen: is a shell started like the
    # demo's reads in a sandbox of that app (its /.flatpak-info names it)?
    # (bash builtins only: the sandbox has no grep)
    inbox() {
      flatpak run --user --command=bash "$1" -c 'r=unsandboxed; while IFS= read -r l; do [ "$l" = "name=$0" ] && r=sandboxed; done < /.flatpak-info; echo $r' "$1" \
        > "$D/box.$2" 2>&1 < /dev/null
    }
    closewin() {
      ${pkgs.sway}/bin/swaymsg "[app_id=\"$1\"] kill" > /dev/null
      for _ in $(seq 100); do
        ${pkgs.sway}/bin/swaymsg -t get_tree | jq -e --arg a "$1" '[.. | objects | select(.app_id? == $a)] | length == 0' > /dev/null && return 0
        sleep 0.2
      done
    }
    # the terminal's cell size in pixels and its size in cells
    # once sway has given the terminal the whole screen (its first size is
    # foot's default); the renderer checks the size against sway's tree
    for _ in $(seq 50); do
      c=0
      printf '\033[18t' > /dev/tty; IFS='[;' read -rs -t 1 -d t _ _ r c < /dev/tty
      [ "''${c:-0}" -gt 80 ] && break
      sleep 0.2
    done
    sleep 0.5
    printf '\033[16t' > /dev/tty; IFS='[;' read -rs -d t _ _ h w < /dev/tty; mark cell "$h" "$w"
    printf '\033[18t' > /dev/tty; IFS='[;' read -rs -d t _ _ r c < /dev/tty; mark grid "$r" "$c"

    scene 1
    # the terminal (and this script) is not in a sandbox
    if [ -e /.flatpak-info ]; then echo sandboxed; else echo unsandboxed; fi > $D/term.check
    ${step "cat ~/.ssh/id_ed25519"}
    ${step "${rawEditor} ~/.ssh/id_ed25519 &"}
    waitwin ${editorId} id_ed25519
    # a process that is not in a sandbox has no /.flatpak-info
    # and its root is the host's: it sees every file alice can read
    pid=$(cat $D/pid.${editorId})
    if [ -e "/proc/$pid/root/.flatpak-info" ]; then echo sandboxed; else echo unsandboxed; fi > $D/raw.check
    readlink "/proc/$pid/root" > $D/raw.root
    sleep 1
    snap s$n-win
    closewin ${editorId}

    scene 2
    ${step "${readIn calcId}"}
    inbox ${calcId} calc
    ${step "gnome-calculator &"}
    waitwin ${calcId}
    # Calculator's processes (the window's client may be a proxy) are
    # sandboxed: each has a /.flatpak-info
    for p in $(pgrep -u "$(id -u)" gnome-calcul); do
      if [ -e "/proc/$p/root/.flatpak-info" ]; then echo sandboxed; else echo "unsandboxed $p"; fi
    done > $D/calc.check
    # a real calculation, typed into the window once it has the keyboard
    # focus; the result is read back from the screenshot (tesseract)
    for _ in $(seq 100); do
      ${pkgs.sway}/bin/swaymsg "[app_id=\"${calcId}\"] focus" > /dev/null
      ${pkgs.sway}/bin/swaymsg -t get_tree | jq -e --arg a ${calcId} \
        '[.. | objects | select(.app_id? == $a and .focused == true)] | length == 1' > /dev/null && break
      sleep 0.2
    done
    sleep 2
    snap s$n-win
    # (Escape first: the first key of a new virtual keyboard can be lost)
    wtype -k Escape -s 500 -d 150 '12*7='
    sleep 1.5
    snap s$n-calc
    # the window in the screenshot the video shows
    crop=$(jq -r --arg a ${calcId} \
      '[.. | objects | select(.app_id? == $a)] | first | .rect | "\(.width)x\(.height)+\(.x)+\(.y)"' \
      $D/s$n-calc.json)
    magick $D/s$n-calc.png -crop "$crop" -resize 200% $D/calc.png
    tesseract $D/calc.png - > $D/calc.result 2> $D/calc.err
    closewin ${calcId}

    scene 3
    ${step "flatnix info ${calcId} --show-permissions"}
    ${step "flatnix info ${calcId} --file-access ~/.ssh"}

    scene 4
    ${step "${readIn editorId}"}
    inbox ${editorId} editor
    ${step "flatnix report | grep -A5 '^    ${editorId} '"}

    # for the checks, not on the screen: where each grant comes from, before the fix
    flatnix permissions ${editorId} > $D/grants.before 2>&1
    flatnix report > $D/report.before 2>&1

    scene 5
    ${step "cat fix.nix"}
    ${step "sudo /run/current-system/specialisation/fixed/bin/switch-to-configuration test"}
    ${step "${readIn editorId}"}
    inbox ${editorId} fixed

    mark done
    touch $D/done
    exec sleep infinity
  '';

  # The screenshot loop: one grim screenshot and one window tree per
  # request of the script.
  snapLoop = pkgs.writeShellScript "flatnix-demo-snaps" ''
    D=/tmp/demo
    while [ ! -e $D/done ]; do
      for r in $D/req.*; do
        [ -e "$r" ] || continue
        name=''${r#$D/req.}
        ${pkgs.grim}/bin/grim -l 1 "$D/$name.png"
        ${pkgs.sway}/bin/swaymsg -t get_tree > "$D/$name.json"
        rm "$r"
      done
      sleep 0.1
    done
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
      security = {
        flatnix.enable = true;
        # `flatnix permissions` says where each grant comes from (the checks)
        flatnix.permissionOrigins = true;
        # the switch in scene 5, without a password prompt
        sudo.extraRules = [
          {
            users = [ common.user ];
            commands = [
              {
                command = "ALL";
                options = [ "NOPASSWD" ];
              }
            ];
          }
        ];
      };
      environment.systemPackages = [
        pkgs.gnome-calculator
        pkgs.gnome-text-editor
        pkgs.foot
        pkgs.grim
        pkgs.jq
        pkgs.wtype
        pkgs.tesseract
        pkgs.imagemagick
      ];
      fonts.packages = [ pkgs.dejavu_fonts ];
      virtualisation.memorySize = pkgs.lib.mkForce 3072;
      # scene 5: the same system with the one line of demo-fix.nix,
      # built with the VM, which the script switches to
      specialisation.fixed.configuration.imports = [ ./demo-fix.nix ];
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      SWAYMSG = "${pkgs.sway}/bin/swaymsg"
      FOOT = "/run/current-system/sw/bin/foot"
      D = "/tmp/demo"


      def _walk(node):
          yield node
          for k in ("nodes", "floating_nodes"):
              for c in node.get(k, []):
                  yield from _walk(c)


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("demo: five scenes in a terminal and two app windows"):
              # the file the demo reads: a test file, not a key
              alice(
                  f"mkdir -m 0700 -p {HOME}/.ssh && "
                  f"printf 'not a real key: a test file in the VM, readable only by alice\\n' > {HOME}/.ssh/id_ed25519 && "
                  f"chmod 0600 {HOME}/.ssh/id_ed25519 && "
                  f"cp ${./demo-fix.nix} {HOME}/fix.nix && chmod 0644 {HOME}/fix.nix"
              )
              # no borders; the apps' windows float at the right, over the terminal
              alice(f"{SWAYMSG} 'default_border none; default_floating_border none'")
              alice(
                  f"{SWAYMSG} 'for_window [app_id=\"${calcId}\"] "
                  "\"floating enable, move position 860 150\"'"
              )
              alice(
                  f"{SWAYMSG} 'for_window [app_id=\"${editorId}\"] "
                  "\"floating enable, resize set 620 420, move position 620 200\"'"
              )
              # one start of each app before the recording, so that the
              # launcher's one-time first-start notice is not in it
              for app in ("${calcId}", "${editorId}"):
                  alice(f"flatpak run --user --command=true {app}")
              sh(f"rm -rf {D} && mkdir -m 0777 {D}")
              alice("${snapLoop} > /tmp/snaps.log 2>&1 &")
              alice(
                  f"{SWAYMSG} exec '{FOOT} -o font=monospace:size=15 -o pad=24x20 "
                  "${demoScript}'"
              )
              machine.wait_for_file(f"{D}/done", timeout=600)

              machine.log(sh(f"cat {D}/transcript"))
              script_err = sh(f"cat {D}/script.err 2>/dev/null || true")
              check(script_err.strip() == "", f"the demo script printed errors: {script_err}")
              machine.log(sh(f"cat {D}/marks"))
              out = {i: sh(f"cat {D}/step.{i}") for i in range(1, 12)}
              rc = dict(
                  (int(n), int(s))
                  for kind, n, s in (line.split() for line in sh(f"cat {D}/marks").splitlines() if line.startswith("rc "))
              )
              key = "not a real key"
              no_file = f"{HOME}/.ssh/id_ed25519: No such file or directory"

              def box(tag):
                  return sh(f"cat {D}/box.{tag}").strip()

              # scene 1: the terminal is not sandboxed and reads the file;
              # Text Editor without flatnix is not sandboxed either, its root
              # is the host's, and its window shows the file (title)
              check(sh(f"cat {D}/term.check").strip() == "unsandboxed", "the terminal is sandboxed")
              check(key in out[1], f"the host read did not print the file: {out[1]}")
              check(sh(f"cat {D}/raw.check").strip() == "unsandboxed", "the unwrapped Text Editor is sandboxed")
              check(sh(f"cat {D}/raw.root").strip() == "/", "the unwrapped Text Editor's root is not the host's")
              tree = json.loads(sh(f"cat {D}/s2-win.json"))
              titles = [c.get("name") or "" for c in _walk(tree) if c.get("app_id") == "${editorId}"]
              check(any("id_ed25519" in t for t in titles), f"Text Editor's window does not show the file: {titles}")
              # scene 2: a shell in Calculator's sandbox cannot read the file,
              # and the sandboxed Calculator computes 12*7
              check(box("calc") == "sandboxed", f"the shell is not in Calculator's sandbox: {box('calc')}")
              check(no_file in out[3] and key not in out[3], f"the read in Calculator's sandbox did not fail: {out[3]}")
              calc = sh(f"cat {D}/calc.check").split("\n")
              check(
                  calc[0] == "sandboxed" and not any(c.startswith("unsandboxed") for c in calc),
                  f"Calculator's processes are not all sandboxed: {calc}",
              )
              result = sh(f"cat {D}/calc.result")
              machine.log(f"Calculator's window, read by tesseract: {result!r}")
              check(
                  re.search(r"12\s*[x×]\s*7\s*=\s*84", result) is not None,
                  f"Calculator's window does not show 12×7 = 84: {result!r}",
              )
              # both apps' permissions come from Flathub (the report's source=),
              # and Text Editor's host grant from its Flathub entry
              report = sh(f"cat {D}/report.before")
              for app in ("${calcId}", "${editorId}"):
                  line = next((x for x in report.splitlines() if x.split()[:1] == [app]), "")
                  check("source=flathub" in line, f"{app}'s permissions do not come from Flathub: {line}")
              grants = sh(f"cat {D}/grants.before")
              machine.log(grants)
              check(
                  any("--filesystem=host" in x and "flathub" in x.lower() for x in grants.splitlines()),
                  f"Text Editor's host grant is not Flathub's: {grants}",
              )
              # scene 3: Calculator's permissions: IPC, network, Wayland and
              # X11 fallback, the GPU, no files; ~/.ssh is hidden from it
              perms = out[5]
              check("[Context]" in perms, f"flatnix info printed no permissions: {perms}")
              check("filesystems=" not in perms, f"Calculator has a filesystem grant: {perms}")
              for want in ("shared=ipc;network;", "sockets=fallback-x11;wayland;", "devices=dri;"):
                  check(want in perms, f"Calculator's permissions lack {want}: {perms}")
              check(out[6].strip().endswith("hidden"), f"~/.ssh is not hidden from Calculator: {out[6]}")
              # scene 4: a shell in Text Editor's sandbox reads the file; the
              # report flags the app and suggests --nofilesystem=host
              check(box("editor") == "sandboxed", f"the shell is not in Text Editor's sandbox: {box('editor')}")
              check(key in out[7], f"the read in Text Editor's sandbox did not print the file: {out[7]}")
              check("not meaningfully sandboxed: host" in out[8], f"the report does not flag Text Editor: {out[8]}")
              check("add --nofilesystem=host" in out[8], f"the report does not suggest the fix: {out[8]}")
              # scene 5: one line of Nix, a switch that lists the grant as
              # removed, and the read fails, still in a sandbox
              check(
                  out[9].count("\n") == 3 and '[ "--nofilesystem=host" ]' in out[9],
                  f"fix.nix: {out[9]}",
              )
              check(rc[10] == 0, f"the switch failed: {out[10]}")
              check("${editorId} (" in out[10] and "): narrowed" in out[10], f"the switch does not call the change narrowed: {out[10]}")
              check(
                  re.search(r"^\s*- filesystems=host$", out[10], re.M) is not None,
                  f"the switch does not list Text Editor's host grant as removed: {out[10]}",
              )
              check(box("fixed") == "sandboxed", f"the shell is not in Text Editor's sandbox: {box('fixed')}")
              check(no_file in out[11] and key not in out[11], f"the read in Text Editor's sandbox did not fail: {out[11]}")
              # neither the launcher's first-start notice nor its start-failure advice
              check("flatnix-run[" not in sh(f"cat {D}/transcript"), "the launcher printed a notice")

              sh(f"cd {D} && tar -cf /tmp/demo.tar marks transcript cmd.* step.* *.png *.json")
              machine.copy_from_machine("/tmp/demo.tar")
    '';
}
