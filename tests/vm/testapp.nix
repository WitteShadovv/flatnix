# SPDX-License-Identifier: GPL-3.0-or-later
#
# Fake GUI applications for the VM tests. Each one is a normal (unwrapped)
# package with a qualifying desktop entry, so the flatnix module wraps it like
# any other app. Every bin/ entry of a wrapped group gets the group's profile,
# so the in-sandbox checker, the static probe and the activatable D-Bus
# service all run with exactly the profile the app itself gets.
#
#   bin/<pname>-check    checker.py: JSON report of what the sandbox allows
#   bin/<pname>-probe    tests/probe static probe (in the closure, so no probe hook is needed)
#   bin/<pname>-service  service.py: owns a session bus name, writes a marker (D-Bus activation test)
#   bin/<pname>-spawnclient  spawnclient.py: raw Spawn calls to org.freedesktop.portal.Flatpak (vm-spawn)
#   bin/<pname>-spawnprobe   spawnprobe.py: the payload of those calls (vm-spawn)
#   bin/<pname>-displayprobe displayprobe.py: fake display servers and their client (vm-steam-fhs)
#
# Arguments:
#   pname        package pname (the key of `security.flatnix.apps.<pname>`)
#   desktopId    basename of the desktop file (without .desktop)
#   serviceName  if set, install share/dbus-1/services/<serviceName>.service
#   metainfoId   if set, install share/metainfo/<metainfoId>.metainfo.xml
#   extraInstall shell code appended to installPhase (more bin/ entries,
#                so their programs are in the group's closure)
{
  lib,
  stdenvNoCC,
  bash,
  python3,
  glib,
  gobject-introspection,
  probe,
}:

{
  pname,
  desktopId,
  serviceName ? null,
  metainfoId ? null,
  extraInstall ? "",
}:

let
  py = python3.withPackages (ps: [ ps.pygobject3 ]);
  typelibs = lib.concatStringsSep ":" [
    "${lib.getLib glib}/lib/girepository-1.0"
    "${lib.getLib gobject-introspection}/lib/girepository-1.0"
  ];
  pyScript = name: script: ''
    cat > $out/bin/${name} <<EOF
    #!${bash}/bin/bash
    export GI_TYPELIB_PATH=${typelibs}
    exec ${py}/bin/python3 -I ${script} "\$@"
    EOF
    chmod 0755 $out/bin/${name}
  '';
in
stdenvNoCC.mkDerivation {
  inherit pname;
  version = "1";
  dontUnpack = true;

  installPhase = ''
    runHook preInstall
    mkdir -p $out/bin $out/share/applications

    ${pyScript "${pname}-check" ./checker.py}
    ${pyScript "${pname}-service" ./service.py}
    ${pyScript "${pname}-spawnclient" ./spawnclient.py}
    ${pyScript "${pname}-spawnprobe" ./spawnprobe.py}
    ${pyScript "${pname}-displayprobe" ./displayprobe.py}
    cat > $out/bin/${pname}-probe <<EOF
    #!${bash}/bin/bash
    exec ${probe}/bin/probe "\$@"
    EOF
    chmod 0755 $out/bin/${pname}-probe

    cat > $out/share/applications/${desktopId}.desktop <<EOF
    [Desktop Entry]
    Type=Application
    Name=flatnix VM test (${pname})
    Comment=Reports what its sandbox allows
    Exec=${pname}-check %F
    Icon=utilities-terminal
    Terminal=false
    Categories=Utility;
    EOF
  ''
  + lib.optionalString (serviceName != null) ''
    mkdir -p $out/share/dbus-1/services
    cat > $out/share/dbus-1/services/${serviceName}.service <<EOF
    [D-BUS Service]
    Name=${serviceName}
    Exec=$out/bin/${pname}-service ${serviceName}
    EOF
  ''
  + lib.optionalString (metainfoId != null) ''
    mkdir -p $out/share/metainfo
    cat > $out/share/metainfo/${metainfoId}.metainfo.xml <<EOF
    <?xml version="1.0" encoding="UTF-8"?>
    <component type="desktop-application">
      <id>${metainfoId}</id>
      <name>flatnix VM test (${pname})</name>
      <summary>Reports what its sandbox allows</summary>
      <metadata_license>CC0-1.0</metadata_license>
      <launchable type="desktop-id">${desktopId}.desktop</launchable>
    </component>
    EOF
  ''
  + extraInstall
  + ''
    runHook postInstall
  '';

  meta = {
    description = "flatnix VM test application (${pname})";
    license = lib.licenses.gpl3Plus;
    platforms = lib.platforms.linux;
    mainProgram = "${pname}-check";
  };
}
