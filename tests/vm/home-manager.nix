# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-home-manager-*: the flatnix Home Manager module with the real Home
# Manager (the flake's checks-only `home-manager` input).
#
# mode = "nixos" (vm-home-manager-nixos): HM's NixOS module with
#   `useUserPackages = true` and `useGlobalPkgs = true`, flatnix enabled in
#   NixOS (the HM module is injected through sharedModules and inherits
#   `apps.*`). Two test apps in `home-manager.users.alice.home.packages`:
#   * each is its own wrapper with its own profile (wrapped individually);
#   * `home-manager-path` is what /etc/profiles/per-user/alice is built from
#     (the NixOS hook passed it through), and its bin/ entries are the
#     wrapper scripts;
#   * the app runs sandboxed in alice's session (common sandbox checks,
#     /.flatpak-info, strict profile), and neither the per-user profile nor
#     home-manager-path is visible in its /nix/store;
#   * launcher-only entries (xdg.desktopEntries, architecture.md 5.1.2): one
#     that starts the second app by store path runs sandboxed as that app,
#     one that starts a script of the configuration runs unsandboxed.
#
# mode = "standalone" (vm-home-manager-standalone): no flatnix NixOS module
#   at all (Home Manager "on any Linux": no /etc/flatnix/host.json, host
#   closures through the launcher's nix-store fallback, which ignores a
#   ~/.config/nix/nix.conf that breaks alice's own nix). alice activates a
#   `homeManagerConfiguration` activationPackage herself; the apps in
#   ~/.nix-profile are wrapper scripts, run sandboxed with the same checks,
#   and neither ~/.nix-profile nor home-manager-path is visible inside.
#   Spawn (docs/spawn.md 2.4): with a host Flatpak's portal service file
#   (in $XDG_DATA_DIRS) activation succeeds with a warning, takes
#   flatnix's own service file out and stops flatnix's running portal,
#   which then cannot be started (ConditionPathExists); without the host
#   file the file is linked again. The `flatpak` shim (architecture.md
#   6.15) in ~/.nix-profile starts the app (`run --command=…` first, the
#   portals' form, only as a portal-written line); with a host `flatpak`
#   in PATH activation warns and the shim hands every call to it. The
#   user manager's PATH warning shows for a PATH without a flatpak and for
#   one with a flatpak that is not the shim, and not for the real one. Of
#   two Home Manager files in the second app's configuration directory,
#   the one granted with `xdg-config/<path>:ro` is in the app's
#   $XDG_CONFIG_HOME and the other is not (evaluation warns about it).
{
  pkgs,
  flatnixModule,
  common,
  home-manager,
  flatnixHomeModule,
  mode,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;

  # A second app: wrapped on its own, next to the strict test app.
  otherApp = common.mkTestApp {
    pname = "flatnix-vmtest-hmother";
    desktopId = "flatnix-vmtest-hmother";
  };

  # Glue built by the configuration: reports whether it runs sandboxed.
  glue = pkgs.writeShellScript "flatnix-vmtest-glue" ''
    if [ -e /.flatpak-info ]; then echo glue-sandboxed; else echo glue-on-host; fi
  '';

  hmUser = {
    home = {
      stateVersion = "26.05";
      # nixpkgs and Home Manager are locked independently
      enableNixpkgsReleaseCheck = false;
      packages = [
        common.strictApp
        otherApp
        # two font packages: the profile's share/fonts is then a farm of
        # their share/fonts directories (launcher/src/run/fonts.rs)
        pkgs.inconsolata
        pkgs.fira-mono
      ];
    };
    xdg.desktopEntries = {
      flatnix-vmtest-launch-app = {
        name = "flatnix VM test launcher (app)";
        exec = "${otherApp}/bin/flatnix-vmtest-hmother-check";
      };
      flatnix-vmtest-launch-glue = {
        name = "flatnix VM test launcher (glue)";
        exec = "${glue}";
      };
    };
  };

  standalone = home-manager.lib.homeManagerConfiguration {
    inherit pkgs;
    modules = [
      flatnixHomeModule
      hmUser
      {
        home.username = common.user;
        home.homeDirectory = common.home;
        security.flatnix = {
          enable = true;
          apps.flatnix-vmtest-strict.envPassthrough = common.probeEnv;
          # docs/security-tradeoffs.md 4.20: of two files Home Manager
          # writes into the second app's configuration directory, the one
          # granted read-only reaches the app's $XDG_CONFIG_HOME
          apps.flatnix-vmtest-hmother.permissions = [
            "--filesystem=xdg-config/flatnix-vmtest-hmother/granted.conf:ro"
          ];
        };
        xdg.configFile = {
          "flatnix-vmtest-hmother/granted.conf".text = "granted\n";
          "flatnix-vmtest-hmother/ignored.conf".text = "ignored\n";
        };
      }
    ];
  };
  # ... and evaluation warns about the other one only
  ignoredWarning = lib.concatStrings (
    lib.filter (lib.hasInfix "most likely do not read them") standalone.config.warnings
  );
  ignoredWarned =
    mode == "standalone"
    && lib.hasInfix "flatnix-vmtest-hmother: ~/.config/flatnix-vmtest-hmother/ignored.conf" ignoredWarning
    && !(lib.hasInfix "granted.conf" ignoredWarning);
in
{
  name = "flatnix-home-manager-${mode}";

  nodes.machine =
    { ... }:
    {
      imports = [
        common.sessionModule
      ]
      ++ lib.optionals (mode == "nixos") [
        flatnixModule
        home-manager.nixosModules.home-manager
      ];
      config =
        if mode == "nixos" then
          {
            security.flatnix = {
              enable = true;
              # set in NixOS, inherited by the injected HM module
              apps.flatnix-vmtest-strict.envPassthrough = common.probeEnv;
            };
            home-manager = {
              useUserPackages = true;
              useGlobalPkgs = true;
              users.${common.user} = hmUser;
            };
          }
        else
          {
            # in the VM's Nix database, so that alice's activation can add
            # it to her profile through the daemon
            system.extraDependencies = [ standalone.activationPackage ];
          };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly mode;
        activation = if mode == "standalone" then "${standalone.activationPackage}" else null;
        inherit ignoredWarned;
      }
      // common.nodeCfg nodes
    )
    + ''
      MODE = CFG["mode"]

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          if MODE == "nixos":
              machine.wait_for_unit(f"home-manager-{CFG['user']}.service")
              PROFILE = f"/etc/profiles/per-user/{CFG['user']}"
              check(
                  sh("test -e /etc/flatnix/host.json && echo yes").strip() == "yes",
                  "/etc/flatnix/host.json missing",
              )
          else:
              with subtest("standalone activation"):
                  check(
                      machine.execute("test -e /etc/flatnix/host.json")[0] != 0,
                      "/etc/flatnix/host.json exists without the NixOS module",
                  )
                  alice(f"{CFG['activation']}/activate")
                  PROFILE = alice(f"realpath {HOME}/.nix-profile").strip()
          strict_real = sh(f"realpath {PROFILE}/bin/flatnix-vmtest-strict-check").strip()
          machine.log(f"profile {PROFILE}; strict-check resolves to {strict_real}")

          with subtest("home-manager-path passes through, packages wrapped individually"):
              # The profile's entry leads through home-manager-path (not a
              # wrapper of it) to the app's own wrapper.
              hm_root = sh(f"{CFG['hostcheck']} chain-roots {PROFILE}/bin/flatnix-vmtest-strict-check").split()
              hm_paths = [r for r in hm_root if r.endswith("-home-manager-path")]
              check(len(hm_paths) == 1, f"no single home-manager-path on the chain: {hm_root}")
              HMP = hm_paths[0]
              run_s, prof_s, orig_s = wrapper_script(f"{PROFILE}/bin/flatnix-vmtest-strict-check")
              run_o, prof_o, orig_o = wrapper_script(f"{PROFILE}/bin/flatnix-vmtest-hmother-check")
              check(prof_s != prof_o, f"both apps share one profile: {prof_s}")
              check(store_root(prof_s) != store_root(prof_o), "both apps share one wrapper")
              for p in (prof_s, prof_o, orig_s, orig_o):
                  check(not p.startswith(HMP), f"{p} lies inside home-manager-path (aggregate wrapped)")
              prof = read_json(prof_s)
              APP = prof["appId"]
              check(APP.startswith("org.flatnix."), f"app id {APP}")
              check(prof["match"]["source"] == "strict", f"source {prof['match']['source']}")
              check(read_json(prof_o)["appId"] != APP, "both apps got the same app ID")
              hc = prof["hostClosures"]
              if MODE == "nixos":
                  check(hc["index"] == ["/etc/flatnix/host.json"], f"hostClosures {hc}")
              else:
                  check(hc["index"] == [] and hc["fallback"] == "nix-store", f"hostClosures {hc}")
                  ns = prof["tools"].get("nixStore", "")
                  check(ns.startswith("/nix/store/") and ns.endswith("/bin/nix-store"), f"tools.nixStore {ns}")
              # inherited from NixOS (mode nixos) / set in HM (standalone)
              check(
                  "PROBE_LABEL" in prof["options"]["extraEnvPassthrough"],
                  f"envPassthrough not applied: {prof['options']['extraEnvPassthrough']}",
              )

          if MODE == "standalone":
              with subtest("the nix-store fallback reads no user nix configuration"):
                  # A nix.conf an app with an xdg-config grant could write:
                  # a plugin that cannot load makes every nix command that
                  # reads it fail (the control), so the fallback below only
                  # fills its cache if it ignores the file.
                  alice(
                      f"mkdir -p {HOME}/.config/nix && "
                      f"echo 'plugin-files = /nonexistent/flatnix-vmtest-plugin.so' > {HOME}/.config/nix/nix.conf"
                  )
                  fonts_root = realpath_root("/etc/fonts")
                  check(
                      machine.execute(as_alice(f"{ns} -qR {fonts_root}"))[0] != 0,
                      "nix-store ignores the user's plugin-files: the control proves nothing",
                  )

          with subtest("app runs sandboxed in the user session"):
              BIN = f"{PROFILE}/bin/flatnix-vmtest-strict-check"
              res = run_checker(BIN)
              probe = run_probe(f"{PROFILE}/bin/flatnix-vmtest-strict-probe")
              info = check_common_sandbox(res, probe, APP, prof)
              check(info["Application"]["name"] == APP, f"/.flatpak-info names {info['Application']}")
              check_no_home(res, probe)
              check(res["interfaces"] == ["lo"], f"interfaces {res['interfaces']}")
              store = set(res["nix_store"])
              for root in (realpath_root(PROFILE), HMP):
                  check(root is not None, f"{PROFILE} is not in the store")
                  assert root is not None
                  check(
                      root.split("/")[3] not in store,
                      f"profile aggregate {root} visible in the sandbox /nix/store",
                  )

          with subtest("host closures (fonts) reach the sandbox"):
              # the store root /etc/fonts resolves to (bound with its
              # closure), from host.json (nixos) or the launcher's nix-store
              # fallback (standalone); intermediate hops of the chain need not
              # be bound
              for p in ("/etc/fonts", "/etc/fonts/fonts.conf"):
                  r = realpath_root(p)
                  check(r is not None, f"{p} is not in the store")
                  assert r is not None
                  check(r.split("/")[3] in store, f"{p} ({r}) missing in the sandbox /nix/store")
              if MODE == "standalone":
                  n = int(sh(f"ls -A {RUNTIME}/.flatnix/cache/v2 | wc -l").strip())
                  check(n > 0, "the nix-store fallback cache is empty")
                  machine.log(f"nix-store fallback: {n} cached closures")
                  r = realpath_root("/etc/fonts")
                  assert r is not None
                  cached = f"{RUNTIME}/.flatnix/cache/v2/closures/{r.split('/')[3]}"
                  check(
                      machine.execute(f"test -s {cached}")[0] == 0,
                      f"no cached closure of {r}: the fallback read ~/.config/nix/nix.conf",
                  )
                  alice(f"rm -r {HOME}/.config/nix")

          # NixOS links no share/fonts into the per-user profile
          # (environment.pathsToLink), so with useUserPackages Home Manager's
          # fonts are only in home-manager-path, which the launcher does not
          # read (docs/security-tradeoffs/06-host-exposure.md 6.10)
          if MODE == "standalone":
              with subtest("fonts in the profile reach the sandbox, the profile does not"):
                  # Home Manager installs fonts in the profile's share/fonts; the
                  # launcher mounts each profile's font directory at
                  # /run/host/profile-fonts/<n> (its debug line names the source)
                  # and binds the font packages' share/fonts at their store paths
                  alice_run("FLATNIX_DEBUG=1 " + checker_cmd(BIN, "--quick"), "/tmp/vmtest-fonts.err")
                  lines = sh("grep -a 'host fonts: ' /tmp/vmtest-fonts.err || true")
                  machine.log(lines)
                  # the profile Home Manager installs into: the per-user one with
                  # useUserPackages (nixos), ~/.nix-profile (standalone)
                  prof_link = f"{HOME}/.nix-profile" if MODE == "standalone" else f"/etc/profiles/per-user/{CFG['user']}"
                  m = re.search(
                      r"host fonts: (\S+) -> (/run/host/profile-fonts/\d+) \(as " + re.escape(prof_link) + r"/share/fonts\)",
                      lines,
                  )
                  check(m is not None, f"no profile font directory for {prof_link}: {lines!r}")
                  assert m is not None
                  src, dest = m.group(1), m.group(2)
                  machine.log(alice(f"realpath {prof_link}/share/fonts; ls -la {src}"))
                  font = sh(
                      f"cd {src} && find -L . -type f "
                      "\\( -name '*.ttf' -o -name '*.otf' \\) | sort | head -1"
                  ).strip()
                  check(font.startswith("./"), f"no font file below {src}: {font!r}")
                  font = font[2:]
                  pkg = realpath_root(f"{src}/{font}")
                  check(pkg is not None and pkg != HMP, f"{font} resolves to {pkg}")
                  assert pkg is not None
                  inside = f"{dest}/{font}"
                  resf = run_checker(BIN, f"--path {shlex.quote(inside)} --path {shlex.quote(dest)}")
                  pi = resf["paths"][inside]
                  check(pi.get("readable") is True, f"{inside}: {pi}; {dest}: {resf['paths'][dest]}")
                  check(
                      pi.get("realpath", "").startswith(f"{pkg}/share/fonts/"),
                      f"{inside} resolves to {pi.get('realpath')}",
                  )
                  storef = set(resf["nix_store"])
                  check(pkg.split("/")[3] in storef, f"font package {pkg} missing in the sandbox /nix/store")
                  for root in (realpath_root(PROFILE), HMP, store_root(src)):
                      assert root is not None
                      check(
                          root.split("/")[3] not in storef,
                          f"profile aggregate {root} visible in the sandbox /nix/store",
                      )

          with subtest("LOCALE_ARCHIVE_2_27 alone (Home Manager elsewhere) keeps the locale"):
              # Home Manager on other distributions sets only the versioned
              # name; glibc reads it first
              la_host = "/run/current-system/sw/lib/locale/locale-archive"
              la = sh(f"realpath {la_host}").strip()
              out = alice_run(
                  f"env -u LOCALE_ARCHIVE LOCALE_ARCHIVE_2_27={la_host} "
                  + checker_cmd(BIN, f"--path {shlex.quote(la)}"),
                  "/tmp/vmtest-locale.err",
              )
              resl = json.loads(out.strip().splitlines()[-1])
              check(
                  resl["env"].get("LOCALE_ARCHIVE_2_27") == la,
                  f"LOCALE_ARCHIVE_2_27={resl['env'].get('LOCALE_ARCHIVE_2_27')}, want {la}",
              )
              check(resl["paths"][la].get("readable") is True, f"{la}: {resl['paths'][la]}")

          with subtest("the second app runs under its own app ID"):
              res2 = run_checker(f"{PROFILE}/bin/flatnix-vmtest-hmother-check")
              app2 = read_json(prof_o)["appId"]
              info2 = check_flatpak_info(res2["flatpak_info"], app2)
              check(info2["Application"]["name"] == app2, f"/.flatpak-info names {info2['Application']}")
              check(res2["env"].get("FLATPAK_ID") == app2, f"FLATPAK_ID={res2['env'].get('FLATPAK_ID')}")

          if MODE == "standalone":
              with subtest("a Home Manager configuration file reaches the app only with a grant of it"):
                  # docs/security-tradeoffs.md 4.20: the app reads
                  # $XDG_CONFIG_HOME, which is ~/.var/app/<appId>/config; the
                  # file granted with xdg-config/<path>:ro is shown there (the
                  # store file its link leads to, bound in place), the other
                  # one is not
                  check(CFG["ignoredWarned"], "evaluation does not warn about exactly the ungranted file")
                  cdir = f"{HOME}/.var/app/{app2}/config/flatnix-vmtest-hmother"
                  paths = f"--path {cdir}/granted.conf --path {cdir}/ignored.conf"
                  # the mirror needs its directory in ~/.var/app/<appId>/config
                  # (an app creates it on its first start): without it the
                  # launcher skips the grant with a warning
                  sh(f"rm -rf {cdir}")
                  res3 = run_checker(f"{PROFILE}/bin/flatnix-vmtest-hmother-check", paths)
                  check(not res3["paths"][f"{cdir}/granted.conf"]["exists"], "granted file shown without its directory")
                  err = sh("cat /tmp/vmtest-checker.err")
                  check("Unable to resolve bind mount destination parent directory" in err, f"no warning: {err}")
                  alice(f"mkdir -p {cdir}")
                  res3 = run_checker(f"{PROFILE}/bin/flatnix-vmtest-hmother-check", paths)
                  g = res3["paths"][f"{cdir}/granted.conf"]
                  check(g["exists"] and g.get("readable"), f"the granted file is not readable in the sandbox: {g}")
                  check(
                      not res3["paths"][f"{cdir}/ignored.conf"]["exists"],
                      f"the ungranted file is visible: {res3['paths'][f'{cdir}/ignored.conf']}",
                  )

          def desktop_exec(desktop_id: str) -> str:
              text = sh(f"cat {PROFILE}/share/applications/{desktop_id}.desktop")
              m = re.search(r"(?m)^Exec=(.*)$", text)
              check(m is not None, f"{desktop_id}: no Exec line:\n{text}")
              assert m is not None
              return m.group(1)

          with subtest("a launcher entry for an app runs sandboxed as that app"):
              ex = desktop_exec("flatnix-vmtest-launch-app")
              check("/bin/flatnix-run --profile " in ex, f"launcher entry not wrapped: {ex}")
              prof_l = read_json(ex.split("--profile ", 1)[1].split()[0])
              check(prof_l["appId"] == app2, f"launcher entry app ID {prof_l['appId']}, not {app2}")
              check(prof_l["match"]["source"] == "strict", f"source {prof_l['match']['source']}")
              res_l = run_checker(ex)
              info_l = check_flatpak_info(res_l["flatpak_info"], app2)
              check(info_l["Application"]["name"] == app2, f"/.flatpak-info names {info_l['Application']}")

          with subtest("a launcher entry for configuration glue runs unsandboxed"):
              ex = desktop_exec("flatnix-vmtest-launch-glue")
              check("flatnix-run" not in ex, f"glue launcher was wrapped: {ex}")
              out = alice_run(ex, "/tmp/vmtest-glue.err").strip()
              check(out == "glue-on-host", f"glue launcher output {out!r}")

          if MODE == "standalone":
              with subtest("Spawn gives way to a host Flatpak's portal (docs/spawn.md 2.4)"):
                  # Spawn is on by default: flatnix's service file is linked.
                  # A host Flatpak (a foreign service file in $XDG_DATA_DIRS)
                  # found at activation: the activation succeeds, warns, and
                  # takes flatnix's file out again; without it, the next
                  # activation links it back.
                  svc = f"{HOME}/.local/share/dbus-1/services/org.freedesktop.portal.Flatpak.service"
                  own = "SystemdService=flatnix-flatpak-portal.service"
                  check(own in alice(f"cat {svc}"), "flatnix's D-Bus service file is not linked")
                  # flatnix's portal runs from before the host Flatpak
                  # appears: the activation that gives way must stop it, or
                  # it keeps the name and refuses real Flatpak apps.
                  unit = "flatnix-flatpak-portal.service"
                  alice(f"systemctl --user daemon-reload && systemctl --user start {unit}")
                  check(
                      alice(f"systemctl --user is-active {unit} || true").strip() == "active",
                      "flatnix's portal did not start before the host Flatpak appeared",
                  )
                  host = "/tmp/vmtest-hostflatpak/share"
                  sh(
                      f"mkdir -p {host}/dbus-1/services && printf '%s\\n'"
                      " '[D-BUS Service]' 'Name=org.freedesktop.portal.Flatpak'"
                      " 'Exec=/usr/libexec/flatpak-portal' 'SystemdService=flatpak-portal.service'"
                      f" > {host}/dbus-1/services/org.freedesktop.portal.Flatpak.service"
                      f" && chmod -R a+rX /tmp/vmtest-hostflatpak"
                  )
                  status, out = machine.execute(
                      as_alice(f'XDG_DATA_DIRS={host}:"$XDG_DATA_DIRS" {CFG["activation"]}/activate 2>&1')
                  )
                  machine.log(out)
                  check(status == 0, f"activation with a host Flatpak portal failed ({status}):\n{out[-4000:]}")
                  for t in (
                      "Spawn for flatnix apps is OFF",
                      f"{host}/dbus-1/services/org.freedesktop.portal.Flatpak.service",
                      "flatnix apps that start processes through Spawn",
                      "security.flatnix.spawn.interceptFlatpakPortal = true;",
                      "security.flatnix.spawn.enable = false;",
                  ):
                      check(t in out, f"activation output lacks {t!r}:\n{out[-4000:]}")
                  check(
                      machine.execute(as_alice(f"test -e {svc} || test -L {svc}"))[0] != 0,
                      "flatnix's D-Bus service file is still there next to the host's",
                  )
                  # built with Spawn on: chromiumSandbox is zypak for both kinds,
                  # and those apps fail without it (docs/spawn.md 2.4, 6.4)
                  check("in zypak mode" in out, f"warning does not name the apps in zypak mode:\n{out[-4000:]}")
                  check(
                      alice(f"systemctl --user is-active {unit} || true").strip() != "active",
                      "flatnix's portal still runs after the activation gave way",
                  )
                  # ConditionPathExists: it cannot be started while the file is out
                  alice(f"systemctl --user start {unit} || true")
                  check(
                      alice(f"systemctl --user is-active {unit} || true").strip() != "active"
                      and alice(f"systemctl --user show -P ConditionResult {unit}").strip() == "no",
                      "flatnix's portal starts although its D-Bus service file was taken out",
                  )
                  out = alice(f"{CFG['activation']}/activate 2>&1")
                  check("Spawn for flatnix apps is OFF" not in out, f"warning without a host portal:\n{out[-4000:]}")
                  check(own in alice(f"cat {svc}"), "flatnix's D-Bus service file is not linked back")

              with subtest("the flatpak shim (docs/architecture.md 6.15)"):
                  # in home.packages, with a store index of them; no host
                  # flatpak here, so `flatpak run <app id>` starts the app
                  fp = alice("command -v flatpak").strip()
                  real = sh(f"readlink -f {fp}").strip()
                  check(fp.startswith(HOME) and real.startswith("/nix/store/"), f"flatpak is {fp} -> {real}")
                  conf = json.loads(sh(f"cat {real.rsplit('/', 2)[0]}/share/flatnix-shim/config.json"))
                  check(conf["hostFlatpak"] == "yield" and conf["indexes"][0].startswith("/nix/store/"), f"{conf}")
                  # `run --command=…` first is the portals' form: from a
                  # shell, with no portal-written entry of the app, refused
                  st, out = machine.execute(
                      as_alice(f"flatpak run --command=flatnix-vmtest-strict-check {APP} --quick-info 2>&1")
                  )
                  check(st == 125 and "flatpak run --user --command=" in out, f"portal-form line ran ({st}): {out}")
                  out = alice(f"flatpak run --user --command=flatnix-vmtest-strict-check {APP} --quick-info")
                  got = parse_keyfile(json.loads(out.strip().splitlines()[-1])["flatpak_info"])
                  check(got["Application"]["name"] == APP, f"flatpak run started {got['Application']}")
                  # a host flatpak (a distribution's /usr/bin/flatpak, not in
                  # the session's PATH here): activation warns, and the shim
                  # hands it every call
                  host_fp = "/usr/bin/flatpak"
                  sh(
                      f"printf '#!/bin/sh\\necho host-flatpak \"$@\"\\n' > {host_fp}"
                      f" && chmod 0755 {host_fp}"
                  )
                  status, out = machine.execute(as_alice(f"{CFG['activation']}/activate 2>&1"))
                  machine.log(out)
                  check(status == 0, f"activation with a host flatpak failed ({status}):\n{out[-4000:]}")
                  for t in (
                      "`flatpak` shim for flatnix apps is OFF",
                      host_fp,
                      "security.flatnix.flatpakShim.enable = true;",
                      "security.flatnix.flatpakShim.enable = false;",
                  ):
                      check(t in out, f"activation output lacks {t!r}:\n{out[-4000:]}")
                  out = alice(f"flatpak run {APP} x").strip()
                  check(out == f"host-flatpak run {APP} x", f"the shim did not yield to the host flatpak: {out!r}")
                  sh(f"rm {host_fp}")
                  out = alice(f"{CFG['activation']}/activate 2>&1")
                  check("shim for flatnix apps is OFF" not in out, f"warning without a host flatpak:\n{out[-4000:]}")
                  # the user manager's PATH finds the shim (~/.nix-profile/bin
                  # through environment.d): no warning about it
                  check("systemd user manager's PATH" not in out, f"user manager PATH warning:\n{out[-4000:]}")
                  # ... and the warning does show when that PATH has no
                  # flatpak, or a flatpak that is not the shim. Home
                  # Manager's activation PATH has no systemctl (stateVersion
                  # 22.11 and later), so a bare `systemctl` here skipped the
                  # whole check silently.
                  mgr_path = alice("systemctl --user show-environment | sed -n 's/^PATH=//p'").strip()
                  check(mgr_path != "", "the user manager has no PATH")
                  try:
                      alice("systemctl --user set-environment PATH=/run/vmtest-nofp:/bin")
                      out = alice(f"{CFG['activation']}/activate 2>&1")
                      for t in (
                          "the systemd user manager's PATH (/run/vmtest-nofp:/bin) has no `flatpak`",
                          "~/.config/environment.d/50-nix-profile.conf",
                      ):
                          check(t in out, f"activation output lacks {t!r}:\n{out[-4000:]}")
                      # a non-shim flatpak only the user manager's PATH finds
                      # (not the activation's PATH or the shim's fallback
                      # directories, which the yield check reads first)
                      fake = "/run/vmtest-fp"
                      sh(
                          f"mkdir -p {fake} && printf '#!/bin/sh\\nexit 0\\n' > {fake}/flatpak"
                          f" && chmod -R a+rX {fake} && chmod 0755 {fake}/flatpak"
                      )
                      alice(f"systemctl --user set-environment PATH={fake}:/bin")
                      out = alice(f"{CFG['activation']}/activate 2>&1")
                      for t in (f"the systemd user manager's PATH finds {fake}/flatpak as `flatpak`", "not flatnix's shim"):
                          check(t in out, f"activation output lacks {t!r}:\n{out[-4000:]}")
                  finally:
                      alice(f"systemctl --user set-environment {shlex.quote('PATH=' + mgr_path)}")
                  out = alice(f"{CFG['activation']}/activate 2>&1")
                  check("systemd user manager's PATH" not in out, f"user manager PATH warning:\n{out[-4000:]}")
    '';
}
