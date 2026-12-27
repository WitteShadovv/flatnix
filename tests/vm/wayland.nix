# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-wayland: the Wayland security context (wp_security_context_v1) is
# created by flatnix-run and applied by the compositor (headless sway, which
# hides its privileged globals from security-context clients):
#   * the host client (unsandboxed wayland-info) sees the privileged globals
#     (screencopy / image-copy-capture, wlr and ext data-control, virtual
#     keyboard and pointer, layer-shell, security-context manager, ...);
#   * the same wayland-info inside the sandbox (security.flatnix.wayland.
#     securityContext = "require", so a missing context is a launch error)
#     sees none of them, but still the ordinary globals (wl_compositor,
#     wl_shm, wl_seat, xdg_wm_base); the launch made exactly one new
#     $XDG_RUNTIME_DIR/.flatpak/wl socket;
#   * control: the same profile with waylandSecurityContext = "off" (raw
#     compositor socket) sees exactly the host's globals, so the difference
#     comes from the security context and nothing else;
#   * the raw-socket warning (security-tradeoffs.md 2.3): with "require" and
#     with "auto" under sway (which has the protocol) flatnix-run prints
#     none; under a second compositor without the protocol (headless cage,
#     which offers screencopy, virtual input, foreign-toplevel and output
#     management), "auto" runs the app on the raw socket and warns, naming
#     exactly the privileged globals the app then sees; "require" refuses to
#     start without the warning; "off" stays silent;
#   * allowUserNamespaces on that compositor (security-tradeoffs.md 1.1):
#     the same app with options.userNamespaces under "auto" runs on the raw
#     socket and prints one warning that it can hide or forge its app ID,
#     also without FLATNIX_DEBUG; none without the option, with "off", with
#     "require" (refuses to start) or under sway (context created);
#   * a sandboxed window carries the context's metadata in sway's IPC tree:
#     sandbox_engine "org.flatpak", sandbox_app_id = the app ID and
#     sandbox_instance_id = the live flatnix instance;
#   * ALSA configuration (architecture.md 6.4, a deviation from Flatpak,
#     architecture.md 7) is bound only with sound access: the strict
#     profile's dry run binds neither /etc/alsa nor /etc/asound.conf nor
#     the store paths behind them; the same profile with sockets=pulseaudio, or with xdg-run/pipewire-0,
#     binds all of them;
#   * the launch time (time to exec inside the sandbox) is logged.
# Every launch and Wayland client the test waits for runs with a time limit
# (helpers.py alice_launch): a launch that hangs fails within minutes,
# naming the state and kernel stack of each of its processes. The sandboxed
# window and cage start in the background; the waits on them are bounded.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  # A wrapped app (strict profile: sockets=wayland;fallback-x11) whose bin/
  # entries are wayland-info and a toytoolkit window, both in its closure.
  wlApp = pkgs.runCommand "flatnix-vmtest-wl" { } ''
    mkdir -p $out/bin $out/share/applications
    cat > $out/bin/flatnix-vmtest-wl-info <<EOF
    #!${pkgs.bash}/bin/bash
    exec ${pkgs.wayland-utils}/bin/wayland-info "\$@"
    EOF
    cat > $out/bin/flatnix-vmtest-wl-window <<EOF
    #!${pkgs.bash}/bin/bash
    exec ${pkgs.weston}/bin/weston-flower "\$@"
    EOF
    cat > $out/bin/flatnix-vmtest-wl-date <<EOF
    #!${pkgs.bash}/bin/bash
    exec ${pkgs.coreutils}/bin/date "\$@"
    EOF
    chmod 0755 $out/bin/*
    cat > $out/share/applications/flatnix-vmtest-wl.desktop <<EOF
    [Desktop Entry]
    Type=Application
    Name=flatnix VM test (wayland)
    Exec=flatnix-vmtest-wl-info
    Icon=utilities-terminal
    Terminal=false
    Categories=Utility;
    EOF
  '';
  # Stand-ins for PipeWire's ALSA configuration: /etc/alsa entries and
  # /etc/asound.conf that link into the store (each its own store root).
  alsaConf = pkgs.writeText "flatnix-vmtest-alsa.conf" "# flatnix vmtest\n";
  asoundConf = pkgs.writeText "flatnix-vmtest-asound.conf" "# flatnix vmtest\n";
in
{
  name = "flatnix-wayland";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        wayland.securityContext = "require";
      };
      environment = {
        systemPackages = [ wlApp ];
        etc."alsa/conf.d/50-flatnix-vmtest.conf".source = alsaConf;
        etc."asound.conf".source = asoundConf;
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      SW = "/run/current-system/sw/bin"
      INFO_BIN = f"{SW}/flatnix-vmtest-wl-info"
      WIN_BIN = f"{SW}/flatnix-vmtest-wl-window"
      DATE_BIN = f"{SW}/flatnix-vmtest-wl-date"
      SWAYMSG = "${pkgs.sway}/bin/swaymsg"
      CAGE = "${pkgs.cage}/bin/cage"
      RAW_WARNING = "gets the raw Wayland socket"

      # sway 1.12 sway/server.c is_privileged(): hidden from every client that
      # connected through a security-context listener.
      PRIVILEGED = {
          "zwlr_output_manager_v1", "zwlr_output_power_manager_v1", "zwp_input_method_manager_v2",
          "ext_foreign_toplevel_list_v1", "zwlr_foreign_toplevel_manager_v1",
          "zwlr_data_control_manager_v1", "ext_data_control_manager_v1",
          "zwlr_screencopy_manager_v1", "ext_image_copy_capture_manager_v1", "zwlr_export_dmabuf_manager_v1",
          "wp_security_context_manager_v1", "zwlr_gamma_control_manager_v1", "zwlr_layer_shell_v1",
          "ext_session_lock_manager_v1", "zwp_keyboard_shortcuts_inhibit_manager_v1",
          "zwp_virtual_keyboard_manager_v1", "zwlr_virtual_pointer_manager_v1",
          "ext_transient_seat_manager_v1", "zxdg_output_manager_v1", "ext_workspace_manager_v1",
          "wp_drm_lease_device_v1",
      }
      # must be offered to the host, so their absence inside means something
      MUST_HIDE = {
          "wp_security_context_manager_v1", "zwlr_screencopy_manager_v1", "ext_image_copy_capture_manager_v1",
          "zwlr_data_control_manager_v1", "ext_data_control_manager_v1", "zwp_virtual_keyboard_manager_v1",
          "zwlr_virtual_pointer_manager_v1", "zwlr_layer_shell_v1", "zwlr_foreign_toplevel_manager_v1",
      }
      ORDINARY = {"wl_compositor", "wl_shm", "wl_seat", "xdg_wm_base", "wl_data_device_manager"}
      # in PRIVILEGED (sway hides them) but give no capability over the
      # session, so the raw-socket warning leaves them out (wayland.rs)
      NOT_WARNED = {
          "wp_security_context_manager_v1", "zxdg_output_manager_v1", "zwp_keyboard_shortcuts_inhibit_manager_v1",
          "ext_transient_seat_manager_v1", "ext_workspace_manager_v1", "wp_drm_lease_device_v1",
      }


      def wl_globals(out: str) -> set[str]:
          g = set(re.findall(r"interface: '([A-Za-z0-9_]+)'", out))
          check(g != set(), f"no globals in wayland-info output:\n{out[:2000]}")
          return g


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          run, prof_path, orig = wrapper_script(INFO_BIN)
          prof = read_json(prof_path)
          APP = prof["appId"]
          check(prof["options"]["waylandSecurityContext"] == "require", f"options {prof['options']}")
          check("wayland" in prof["permissions"]["context"].get("sockets", []), "profile has no wayland socket")

          with subtest("host client sees the privileged globals"):
              host = wl_globals(alice_launch_ok(CFG["waylandInfo"], "wl-host")[0])
              missing = MUST_HIDE - host
              check(not missing, f"sway does not offer {sorted(missing)} to the host; the test would prove nothing")
              machine.log(f"host globals: {len(host)}, privileged: {sorted(host & PRIVILEGED)}")

          def with_mode(mode: str) -> str:
              out = f"/tmp/wl-{mode}.profile.json"
              sh(
                  f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                  f"p[\"options\"][\"waylandSecurityContext\"]=sys.argv[3]; json.dump(p,open(sys.argv[2],\"w\"))' "
                  f"{prof_path} {out} {mode} && chmod 0644 {out}"
              )
              return out

          def warned_globals(err: str) -> set[str] | None:
              m = re.search(r"warning: compositor has no wp_security_context_v1: (\S+) " + RAW_WARNING + r", with (.*) \(see docs/security-tradeoffs\.md 2\.3\)", err)
              if m is None:
                  return None
              check(m.group(1) == APP, f"warning names {m.group(1)}, not {APP}")
              return set(m.group(2).split(", "))

          with subtest("sandboxed client: security context, privileged globals hidden"):
              before = flatpak_wl_sockets()
              out, err = alice_launch_ok(f"FLATNIX_DEBUG=1 {INFO_BIN}", "wl-info")
              check("Created Wayland socket with security context" in err, f"no security context in debug log:\n{err[-3000:]}")
              check(RAW_WARNING not in err, f"require: raw-socket warning with a security context:\n{err[-3000:]}")
              new = flatpak_wl_sockets() - before
              check(len(new) == 1, f"expected one new .flatpak/wl socket, got {sorted(new)}")
              inside = wl_globals(out)
              leaked = inside & PRIVILEGED
              check(not leaked, f"privileged globals visible inside the sandbox: {sorted(leaked)}")
              check(ORDINARY <= inside, f"ordinary globals missing inside: {sorted(ORDINARY - inside)}")
              check(inside <= host, f"sandbox sees globals the host does not: {sorted(inside - host)}")
              machine.log(f"sandbox globals: {len(inside)}; hidden: {sorted(host - inside)}")

          with subtest("control: the raw socket (waylandSecurityContext = off) shows everything"):
              sh(
                  f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                  f"p[\"options\"][\"waylandSecurityContext\"]=\"off\"; json.dump(p,open(sys.argv[2],\"w\"))' "
                  f"{prof_path} /tmp/wl-off.profile.json && chmod 0644 /tmp/wl-off.profile.json"
              )
              before = flatpak_wl_sockets()
              out, err = alice_launch_ok(f"FLATNIX_DEBUG=1 {run} --profile /tmp/wl-off.profile.json -- {orig}", "wl-off")
              check("Using ordinary Wayland socket, without security context" in err, f"control did not use the raw socket:\n{err[-3000:]}")
              check(flatpak_wl_sockets() == before, "control created a security-context socket")
              raw = wl_globals(out)
              check(raw == host, f"raw-socket sandbox differs from the host: +{sorted(raw - host)} -{sorted(host - raw)}")
              # an explicit "off" is not second-guessed: no extra connection, no warning
              check(RAW_WARNING not in err, f"off: raw-socket warning:\n{err[-3000:]}")

          with subtest("auto under sway: security context, no raw-socket warning"):
              auto = with_mode("auto")
              before = flatpak_wl_sockets()
              out, err = alice_launch_ok(f"FLATNIX_DEBUG=1 {run} --profile {auto} -- {orig}", "wl-auto")
              check("Created Wayland socket with security context" in err, f"auto: no security context:\n{err[-3000:]}")
              check(len(flatpak_wl_sockets() - before) == 1, "auto: no new security-context socket")
              check(RAW_WARNING not in err, f"auto: raw-socket warning under sway:\n{err[-3000:]}")
              check(not (wl_globals(out) & PRIVILEGED), "auto: privileged globals visible under sway")

          with subtest("compositor without wp_security_context_v1 (cage): auto warns, naming the exposed globals"):
              # A second, headless compositor next to sway: wlroots-based,
              # but cage does not create the security-context manager.
              alice(
                  f"WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 "
                  f"setsid {CAGE} -- sh -c 'echo \"$WAYLAND_DISPLAY\" > /tmp/cage-display; exec sleep 3600' "
                  f">/tmp/cage.log 2>&1 </dev/null &"
              )
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice('d=$(cat /tmp/cage-display) && test -n "$d" && test -S "$XDG_RUNTIME_DIR/$d"'), timeout=60
              )
              CAGE_WL = sh("cat /tmp/cage-display").strip()
              check(CAGE_WL != alice("echo $WAYLAND_DISPLAY").strip(), f"cage took sway's socket {CAGE_WL}")
              cage_host = wl_globals(alice_launch_ok(f"WAYLAND_DISPLAY={CAGE_WL} {CFG['waylandInfo']}", "wl-cage-host")[0])
              check(
                  "wp_security_context_manager_v1" not in cage_host,
                  "cage offers wp_security_context_manager_v1; this subtest needs a compositor without it",
              )
              exposed = (cage_host & PRIVILEGED) - NOT_WARNED
              check("zwlr_screencopy_manager_v1" in exposed, f"cage offers no screencopy: {sorted(cage_host)}")
              machine.log(f"cage ({CAGE_WL}) privileged globals: {sorted(exposed)}")

              # auto: raw socket, and a warning that names exactly what the app sees
              before = flatpak_wl_sockets()
              out, err = alice_launch_ok(f"WAYLAND_DISPLAY={CAGE_WL} FLATNIX_DEBUG=1 {run} --profile {auto} -- {orig}", "wl-cage-auto")
              check("does not support security_context_manager_v1" in err, f"cage auto: not the Unavailable path:\n{err[-3000:]}")
              check(flatpak_wl_sockets() == before, "cage auto: created a security-context socket")
              inside = wl_globals(out)
              check(inside == cage_host, f"cage auto: sandbox differs from the host: +{sorted(inside - cage_host)} -{sorted(cage_host - inside)}")
              named = warned_globals(err)
              check(named is not None, f"cage auto: no raw-socket warning:\n{err[-3000:]}")
              assert named is not None
              check(named == exposed, f"cage auto: warning names {sorted(named)}, the app sees {sorted(exposed)}")
              check(err.count(RAW_WARNING) == 1, f"cage auto: warned more than once:\n{err[-3000:]}")

              # the warning is also in a dry run (--print-bwrap-args), for inspection
              _, err = alice_launch_ok(f"WAYLAND_DISPLAY={CAGE_WL} {run} --profile {auto} --print-bwrap-args", "wl-cage-dry")
              check(warned_globals(err) == exposed, "cage dry run: no or a different warning")

              # require: refuses to start, and does not warn about a socket it never binds
              status, _, err = alice_launch(f"WAYLAND_DISPLAY={CAGE_WL} {INFO_BIN}", "wl-cage-req")
              check(status != 0, "cage require: the app started without a security context")
              check("does not support wp_security_context_manager_v1" in err, f"cage require: wrong error:\n{err[-3000:]}")
              check(RAW_WARNING not in err, f"cage require: raw-socket warning:\n{err[-3000:]}")

              # off: the user's explicit choice, no warning
              _, err = alice_launch_ok(f"WAYLAND_DISPLAY={CAGE_WL} {run} --profile /tmp/wl-off.profile.json -- {orig}", "wl-cage-off")
              check(RAW_WARNING not in err, "cage off: raw-socket warning")

          with subtest("allowUserNamespaces on a compositor without wp_security_context_v1 (cage): auto warns"):
              # With user namespaces the app can chroot and so hide or forge
              # the /.flatpak-info a compositor may read on the raw socket
              # (security-tradeoffs.md 1.1). One warning per launch, also
              # without FLATNIX_DEBUG; none for "off", "require" (refuses),
              # the same app without the option, or sway (context created).
              USERNS_WARNING = "allowUserNamespaces: the compositor has no Wayland security context"

              def ns_variant(name: str, mode: str, userns: bool) -> str:
                  out = f"/tmp/wl-{name}.profile.json"
                  sh(
                      f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); o=p[\"options\"]; "
                      f"o[\"waylandSecurityContext\"]=sys.argv[3]; o[\"userNamespaces\"]=sys.argv[4]==\"1\"; "
                      f"json.dump(p,open(sys.argv[2],\"w\"))' {prof_path} {out} {mode} {int(userns)} && chmod 0644 {out}"
                  )
                  return out

              def cage_launch(tag: str, profile: str, debug: bool = True) -> tuple[int, str, str]:
                  env = f"WAYLAND_DISPLAY={CAGE_WL} " + ("FLATNIX_DEBUG=1 " if debug else "")
                  return alice_launch(f"{env}{run} --profile {profile} -- {orig}", f"wl-{tag}")

              ns_auto = ns_variant("ns-auto", "auto", True)
              _, dry = alice_launch_ok(f"FLATNIX_DEBUG=1 {run} --profile {ns_auto} --print-bwrap-args", "wl-ns-dry")
              check(re.search(r"seccomp filter \S*nsnomount\.bpf", dry) is not None, f"the opted-in profile has no nsnomount filter:\n{dry[-3000:]}")

              # opted in, auto: raw socket, the app works, exactly one warning
              st, out, err = cage_launch("ns-auto", ns_auto)
              check(st == 0, f"userns + auto on cage exited {st}:\n{err[-3000:]}")
              check("does not support security_context_manager_v1" in err, f"userns + auto: not the Unavailable path:\n{err[-3000:]}")
              check("Using ordinary Wayland socket, without security context" in err, f"userns + auto: no raw socket:\n{err[-3000:]}")
              check(err.count(USERNS_WARNING) == 1, f"userns + auto: {err.count(USERNS_WARNING)} warnings:\n{err[-3000:]}")
              check(f"flatnix-run[{APP}]: warning: {USERNS_WARNING}. A compromised app can hide or forge its app ID" in err, f"userns + auto: wrong warning:\n{err[-3000:]}")
              check('Set wayland.securityContext = "require" to refuse' in err, f"userns + auto: no advice:\n{err[-3000:]}")
              # next to, not instead of, the privileged-globals warning
              check(warned_globals(err) == exposed, f"userns + auto: privileged-globals warning changed:\n{err[-3000:]}")
              got = wl_globals(out)
              check(got == cage_host, f"userns + auto: sandbox differs from the host: +{sorted(got - cage_host)} -{sorted(cage_host - got)}")
              st, out, err = cage_launch("ns-auto-nodebug", ns_auto, debug=False)
              check(st == 0 and err.count(USERNS_WARNING) == 1 and "debug:" not in err, f"userns + auto without FLATNIX_DEBUG ({st}):\n{err[-3000:]}")

              # controls: the same app without the option, and the option with "off"
              check(USERNS_WARNING not in sh("cat /tmp/wl-cage-auto.err"), "auto without userns: userns warning")
              for name, mode, userns in [("plain-auto", "auto", False), ("ns-off", "off", True)]:
                  st, out, err = cage_launch(name, ns_variant(name, mode, userns))
                  check(st == 0, f"{name} on cage exited {st}:\n{err[-3000:]}")
                  check("Using ordinary Wayland socket, without security context" in err, f"{name}: no raw socket:\n{err[-3000:]}")
                  check(USERNS_WARNING not in err, f"{name}: userns warning:\n{err[-3000:]}")
              # "require": refuses to start, no warning about a socket it never binds
              st, out, err = cage_launch("ns-require", ns_variant("ns-require", "require", True))
              check(st != 0, f"userns + require on cage started:\n{err[-3000:]}")
              check("does not support wp_security_context_manager_v1" in err, f"userns + require: wrong error:\n{err[-3000:]}")
              check(USERNS_WARNING not in err, f"userns + require: userns warning:\n{err[-3000:]}")
              # sway has the protocol: the context is created, no warning
              out, err = alice_launch_ok(f"FLATNIX_DEBUG=1 {run} --profile {ns_auto} -- {orig}", "wl-ns-auto-sway")
              check("Created Wayland socket with security context" in err, f"userns + auto on sway: no security context:\n{err[-3000:]}")
              check(USERNS_WARNING not in err, f"userns + auto on sway: userns warning:\n{err[-3000:]}")
              check(not (wl_globals(out) & PRIVILEGED), "userns + auto on sway: privileged globals visible")
              # [b]: the pattern must not match the shell running pkill
              sh("pkill -f '[b]in/cage -- sh -c' || true")

          with subtest("compositor tags the sandboxed window (sway IPC)"):
              machine.succeed(as_alice(f"{WIN_BIN} >/tmp/wl-window.log 2>&1 &"))  # noqa: F821

              def sandboxed_views() -> list[dict[str, Any]]:
                  tree = json.loads(alice_launch_ok(f"{SWAYMSG} -t get_tree -r", "wl-swaymsg")[0])
                  views: list[dict[str, Any]] = []
                  stack = [tree]
                  while stack:
                      n = stack.pop()
                      if n.get("pid") and n.get("sandbox_engine"):
                          views.append(n)
                      stack.extend(n.get("nodes", []) + n.get("floating_nodes", []))
                  return views

              # each try bounded too: a sway that does not answer would
              # otherwise block the first try until the test's global timeout.
              # The tree is matched in a variable with `case`, not piped to
              # `grep -q`: on a tree larger than a pipe's buffer, grep
              # stopping at the first match ends the writer with SIGPIPE.
              # The alice shell does not set pipefail, so today the pipe
              # takes grep's status; with pipefail the SIGPIPE would be a
              # failure (and `!` before it a pass).
              tagged = """*'"sandbox_engine": "org.flatpak"'*"""
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(f't=$(timeout 20 {SWAYMSG} -t get_tree -r) && case "$t" in {tagged}) true ;; *) false ;; esac'), timeout=60
              )
              views = sandboxed_views()
              check(len(views) == 1, f"expected one sandboxed view, got {views}")
              v = views[0]
              check(v["sandbox_engine"] == "org.flatpak", f"sandbox_engine {v['sandbox_engine']}")
              check(v["sandbox_app_id"] == APP, f"sandbox_app_id {v['sandbox_app_id']} != {APP}")
              inst = v["sandbox_instance_id"]
              check(re.fullmatch(r"[0-9]+", inst or "") is not None, f"sandbox_instance_id {inst!r}")
              info = parse_keyfile(sh(f"cat {RUNTIME}/.flatpak/{inst}/info"))
              check(info["Application"]["name"] == APP, f"instance {inst} belongs to {info['Application']['name']}")
              check(info["Instance"]["instance-id"] == inst, f"instance-id {info['Instance'].get('instance-id')}")
              machine.log(f"sandboxed view: app_id={v.get('app_id')} sandbox={v['sandbox_engine']}/{v['sandbox_app_id']}/{inst}")
              sh("pkill -f weston-flower")
              # gone: sway answered (within 20 s) and lists no sandboxed view
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(f't=$(timeout 20 {SWAYMSG} -t get_tree -r) && case "$t" in {tagged}) false ;; *) true ;; esac'), timeout=30
              )

          with subtest("ALSA configuration only with sound access (§6.4)"):
              alsa_roots = {"${alsaConf}", "${asoundConf}"}

              def alsa_binds(profile: str) -> tuple[set[str], set[str]]:
                  argv = alice_launch_ok(f"{run} --profile {profile} --print-bwrap-args", "wl-alsa-dry")[0].splitlines()[1:]
                  ops, _ = parse_bwrap_argv(argv)
                  dests = {a[-1] for o, a in ops if o in ("--bind", "--ro-bind", "--symlink")}
                  return {d for d in dests if under(d, "/etc/alsa") or d == "/etc/asound.conf"}, dests & alsa_roots

              def variant(name: str, edit: str) -> str:
                  out = f"/tmp/wl-{name}.profile.json"
                  sh(
                      f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); c=p[\"permissions\"][\"context\"]; "
                      f"{edit}; json.dump(p,open(sys.argv[2],\"w\"))' {prof_path} {out} && chmod 0644 {out}"
                  )
                  return out

              etc, store = alsa_binds(prof_path)
              check(not etc and not store, f"strict profile (no sound access) binds ALSA: {sorted(etc | store)}")
              for name, edit in [
                  ("pulse", 'c[\"sockets\"]=c.get(\"sockets\",[])+[\"pulseaudio\"]'),
                  ("pwfs", 'c[\"filesystems\"]=c.get(\"filesystems\",[])+[\"xdg-run/pipewire-0\"]'),
              ]:
                  etc, store = alsa_binds(variant(name, edit))
                  check(
                      etc == {"/etc/alsa/conf.d/50-flatnix-vmtest.conf", "/etc/asound.conf"} and store == alsa_roots,
                      f"{name}: ALSA binds {sorted(etc)}, store {sorted(store)}",
                  )

          with subtest("launch time (time to exec inside the sandbox)"):
              # first launch after the boot fills the host-closure cache
              cmd = f"s=$(date +%s%N); e=$({DATE_BIN} +%s%N); echo $(( (e - s) / 1000 ))"
              runs = [int(alice_launch_ok(cmd, "wl-launch-time")[0].strip()) for _ in range(6)]
              direct = [int(alice("s=$(date +%s%N); e=$(date +%s%N); echo $(( (e - s) / 1000 ))").strip()) for _ in range(3)]
              nbinds = len(sh(f"cat {prof['storeClosure']}").split())
              machine.log(
                  f"time to exec (us): first {runs[0]}, then {sorted(runs[1:])}; plain fork+exec {sorted(direct)}; "
                  f"{nbinds}-path app closure"
              )
              check(sorted(runs[1:])[2] < 5_000_000, f"warm launch took {sorted(runs[1:])[2]} us")
    '';
}
