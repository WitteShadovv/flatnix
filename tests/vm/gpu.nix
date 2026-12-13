# SPDX-License-Identifier: LGPL-2.1-or-later
#
# vm-gpu: the GPU paths of the sandbox (architecture.md 6.3 step K, 6.4) on a
# VM with a virtio-gpu device and Mesa from hardware.graphics:
#   * /etc/flatnix/host.json lists the store root of /run/opengl-driver
#     (graphics-drivers) and its closure equals `nix-store -qR`;
#   * an app with the strict profile (devices=dri) sees /dev/dri with its
#     render node and can open it read-write; /run/opengl-driver inside
#     resolves to the host's driver root, and its EGL vendor file and driver
#     libraries are readable;
#   * EGL (surfaceless, llvmpipe) and Vulkan (lavapipe) work inside the
#     sandbox. The app's own closure has libglvnd, the Vulkan loader and
#     libgbm but no Mesa driver, so this works only through the host closure
#     from host.json;
#   * the same app with `--nodevice=dri` sees no /dev/dri (and no render
#     node), while the driver closure is still mounted (as Flatpak's GL
#     extension is).
# No compositor is started: the probes need no display.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  coreutils = "${pkgs.coreutils}/bin";
  # The probe: plain key/value lines (no python, so the app closure stays
  # free of anything Mesa-related besides the loaders).
  gpuProbe = pkgs.writeShellScript "flatnix-vmtest-gpu-probe" ''
    export PATH=${coreutils}
    echo "DRI=$(ls -1 /dev/dri 2>/dev/null | tr '\n' ' ')"
    for n in /dev/dri/renderD*; do
      [ -e "$n" ] || continue
      if (exec 3<>"$n") 2>/dev/null; then echo "OPEN=$n ok"; else echo "OPEN=$n fail"; fi
    done
    if [ -e /dev/udmabuf ]; then echo "UDMABUF=yes"; else echo "UDMABUF=no"; fi
    echo "OPENGL_LINK=$(readlink /run/opengl-driver 2>/dev/null)"
    echo "OPENGL_REAL=$(readlink -f /run/opengl-driver 2>/dev/null)"
    if [ -e /run/opengl-driver-32 ]; then echo "OPENGL32=$(readlink -f /run/opengl-driver-32)"; else echo "OPENGL32="; fi
    for f in /run/opengl-driver/share/glvnd/egl_vendor.d/*.json /run/opengl-driver/share/vulkan/icd.d/*.json; do
      [ -r "$f" ] && echo "ICD=$f"
    done
    # the EGL driver the vendor file names must load from the host closure
    for l in /run/opengl-driver/lib/libEGL_mesa.so.0; do
      [ -r "$(readlink -f "$l")" ] && echo "EGLLIB=$(readlink -f "$l")"
    done
    echo "---EGL"
    ${pkgs.mesa-demos}/bin/eglinfo -B -p surfaceless 2>&1
    echo "EGL_RC=$?"
    echo "---VK"
    ${pkgs.vulkan-tools}/bin/vulkaninfo --summary 2>&1
    echo "VK_RC=$?"
  '';
  mkGpuApp =
    pname:
    pkgs.runCommand "${pname}-1.0" { } ''
      mkdir -p $out/bin $out/share/applications
      ln -s ${gpuProbe} $out/bin/${pname}
      printf '[Desktop Entry]\nType=Application\nName=${pname}\nExec=${pname}\n' \
        > $out/share/applications/${pname}.desktop
    '';
  gpuApp = mkGpuApp "flatnix-vmtest-gpu";
  noDriApp = mkGpuApp "flatnix-vmtest-nodri";
in
{
  name = "flatnix-gpu";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      # virtio-gpu (2D: QEMU in the build sandbox has no virgl) gives a DRM
      # device; Mesa renders with llvmpipe / lavapipe.
      virtualisation.qemu.options = [
        "-vga none"
        "-device virtio-gpu-pci"
      ];
      hardware.graphics.enable = true;
      security.flatnix = {
        enable = true;
        apps.flatnix-vmtest-nodri.permissions = [ "--nodevice=dri" ];
      };
      users.users.${common.user}.packages = [
        gpuApp
        noDriApp
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        gpuProbe = "${gpuProbe}";
      }
      // common.nodeCfg nodes
    )
    + ''
      machine.wait_for_unit("multi-user.target")
      machine.wait_for_unit(f"user@{UID}.service")
      BINDIR = f"/etc/profiles/per-user/{CFG['user']}/bin"


      def parse(out: str) -> dict[str, list[str]]:
          kv: dict[str, list[str]] = {}
          for line in out.splitlines():
              if "=" in line and line.split("=", 1)[0].isupper():
                  k, v = line.split("=", 1)
                  kv.setdefault(k, []).append(v)
          return kv


      def one(kv: dict[str, list[str]], k: str) -> str:
          return (kv.get(k) or [""])[0].strip()


      with subtest("host: DRM render node and driver link"):
          machine.log(sh("ls -l /dev/dri; readlink -f /run/opengl-driver; lsmod | grep -i -e virtio_gpu -e drm || true"))
          renders = sh("ls -1 /dev/dri | grep '^renderD' || true").split()
          check(renders != [], "the VM has no DRM render node (virtio-gpu)")
          host_root = realpath_root("/run/opengl-driver")
          check(
              host_root is not None and host_root.endswith("-graphics-drivers"),
              f"/run/opengl-driver -> {host_root}",
          )
          # host control run: the unwrapped probe works on the host
          host = sh(f"{CFG['asAlice']} {CFG['gpuProbe']}")
          machine.log(host)
          hkv = parse(host)
          check(one(hkv, "EGL_RC") == "0", "host control: eglinfo failed")

      if not CFG["preconditionsOnly"]:
          with subtest("host.json lists the GPU driver closure"):
              idx = read_json("/etc/flatnix/host.json")
              check(
                  host_root in idx.get("closures", {}),
                  f"{host_root} not in host.json: {sorted(idx.get('closures', {}))}",
              )
              check(
                  machine.execute("test -e /run/opengl-driver-32")[0] != 0,
                  "/run/opengl-driver-32 exists without enable32Bit",
              )
              check(
                  not any(k.endswith("-32bit") for k in idx["closures"]),
                  "32-bit driver root listed without enable32Bit",
              )
              # the Mesa driver package (mesa-<version>, not mesa-libgbm)
              mesa_in_closure = [
                  p
                  for p in sh(f"cat {idx['closures'][host_root]}").split()
                  if re.search(r"-mesa-[0-9]", p)
              ]
              check(mesa_in_closure != [], "no Mesa in the graphics-drivers closure")
              # closure files equal nix-store -qR, roots only from 6.4
              host_closures()

          # roots of host files bound by content at their FHS place (6.3 B, 6.4)
          file_roots = set(sh(
              f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-bundle.crt "
              "/etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo /etc/fonts /etc/asound.conf /etc/alsa/conf.d"
          ).split())


          def dry_run(bin_path: str) -> list[tuple[str, list[str]]]:
              """The app's own dry run, checked against the invariants
              (device binds only as the profile's devices grant them, store
              binds only from its closure and the host closures)."""
              run, profile, _ = wrapper_script(bin_path)
              prof = read_json(profile)
              argv = alice(f"{run} --profile {profile} --print-bwrap-args").splitlines()
              check_bwrap_argv(
                  argv[1:], prof["appId"], allowed_store_paths(prof), file_roots,
                  forbidden_store_roots(), prof["permissions"]["context"],
              )
              ops, _ = parse_bwrap_argv(argv[1:])
              return ops


          def dev_binds(ops: list[tuple[str, list[str]]]) -> set[str]:
              """Destinations of the device binds. /dev/ntsync is bound (-try)
              whatever the devices, as by Flatpak."""
              return {a[1] for o, a in ops if o.startswith("--dev-bind") and a[1] != "/dev/ntsync"}


          # devices=dri is Flatpak's dri_devices list; on this VM /dev/dri and
          # (with the udmabuf module) /dev/udmabuf exist
          host_udmabuf = machine.execute("test -e /dev/udmabuf")[0] == 0
          want_dri = {"/dev/dri"} | ({"/dev/udmabuf"} if host_udmabuf else set())

          with subtest("devices=dri: render node, driver closure, EGL and Vulkan"):
              _, profile, _ = wrapper_script(f"{BINDIR}/flatnix-vmtest-gpu")
              prof = read_json(profile)
              ctx = prof["permissions"]["context"]
              machine.log(f"profile context: {ctx}")
              check(ctx.get("devices", []) == ["dri"], f"strict devices {ctx.get('devices')}")
              ops = dry_run(f"{BINDIR}/flatnix-vmtest-gpu")
              check(
                  dev_binds(ops) == want_dri,
                  f"dry run device binds: {sorted(dev_binds(ops))}, want {sorted(want_dri)}",
              )
              # the app's closure (its storeClosure, which bounds its store
              # binds) carries no Mesa driver package of any build ...
              app_closure = set(sh(f"cat {prof['storeClosure']}").split())
              check(CFG["gpuProbe"] in app_closure, "the GPU probe is not in the app's closure")
              app_mesa = sorted(p for p in app_closure if re.search(r"-mesa-[0-9]", p))
              check(app_mesa == [], f"the app's closure contains Mesa's drivers: {app_mesa}")
              # ... so Mesa is bound only because the host closure lists it
              bound = {a[1] for o, a in ops if o in RO_BIND_OPTS and a[1].startswith("/nix/store/")}
              check(
                  all(m in bound for m in mesa_in_closure),
                  f"Mesa from the host closure not bound: {sorted(set(mesa_in_closure) - bound)}",
              )
              out = alice_run(f"{BINDIR}/flatnix-vmtest-gpu", "/tmp/gpu.err")
              machine.log(out)
              kv = parse(out)
              dri = one(kv, "DRI").split()
              check(any(d.startswith("renderD") for d in dri), f"no render node inside: {dri}")
              opens = kv.get("OPEN", [])
              check(
                  opens != [] and all(o.endswith(" ok") for o in opens),
                  f"render node not openable read-write inside: {opens}",
              )
              check(
                  one(kv, "OPENGL_REAL") == host_root,
                  f"/run/opengl-driver inside -> {one(kv, 'OPENGL_REAL')!r}, host {host_root}",
              )
              check(
                  one(kv, "UDMABUF") == ("yes" if host_udmabuf else "no"),
                  f"/dev/udmabuf inside: {one(kv, 'UDMABUF')!r}, on the host: {host_udmabuf}",
              )
              check(one(kv, "OPENGL32") == "", f"/run/opengl-driver-32 inside: {one(kv, 'OPENGL32')}")
              icds = kv.get("ICD", [])
              check(
                  any("/egl_vendor.d/" in i for i in icds),
                  f"no EGL vendor file under /run/opengl-driver inside: {icds}",
              )
              check(
                  any("/vulkan/icd.d/lvp_icd" in i for i in icds),
                  f"no lavapipe ICD under /run/opengl-driver inside: {icds}",
              )
              egllib = one(kv, "EGLLIB")
              check(egllib.startswith("/nix/store/"), f"libEGL_mesa not readable inside: {egllib!r}")
              check(one(kv, "EGL_RC") == "0", "eglinfo -p surfaceless failed inside the sandbox")
              egl = out.split("---EGL", 1)[1].split("---VK", 1)[0]
              check(
                  "OpenGL" in egl and "llvmpipe" in egl,
                  f"eglinfo inside shows no llvmpipe OpenGL renderer:\n{egl}",
              )
              vk = out.split("---VK", 1)[1]
              check(one(kv, "VK_RC") == "0", f"vulkaninfo failed inside the sandbox:\n{vk}")
              check("llvmpipe" in vk, f"vulkaninfo inside shows no lavapipe device:\n{vk}")

          with subtest("--nodevice=dri: no /dev/dri"):
              _, profile, _ = wrapper_script(f"{BINDIR}/flatnix-vmtest-nodri")
              ctx = read_json(profile)["permissions"]["context"]
              check("dri" not in ctx.get("devices", []), f"nodri devices {ctx.get('devices')}")
              ops = dry_run(f"{BINDIR}/flatnix-vmtest-nodri")
              check(dev_binds(ops) == set(), f"dry run binds devices: {sorted(dev_binds(ops))}")
              out = alice_run(f"{BINDIR}/flatnix-vmtest-nodri", "/tmp/nodri.err")
              machine.log(out)
              kv = parse(out)
              check(one(kv, "DRI") == "", f"/dev/dri visible without devices=dri: {one(kv, 'DRI')}")
              check(kv.get("OPEN", []) == [], f"render node opened without devices=dri: {kv.get('OPEN')}")
              check(one(kv, "UDMABUF") == "no", "/dev/udmabuf visible without devices=dri")
              # the driver closure is still mounted (like Flatpak's GL extension)
              check(
                  one(kv, "OPENGL_REAL") == host_root,
                  f"/run/opengl-driver inside (nodri) -> {one(kv, 'OPENGL_REAL')!r}",
              )
              # software rendering still works without the device
              check(one(kv, "EGL_RC") == "0", "eglinfo -p surfaceless failed without /dev/dri")
    '';
}
