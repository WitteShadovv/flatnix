# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-network: per-app network control (apps.<name>.network,
# docs/configuration.md "Network control", docs/security-tradeoffs.md 6.5).
# Two VMs on the test LAN (192.168.1.0/24): `machine` runs the session and
# the apps; `server` listens on TCP 8080 on its LAN address and on a
# second, non-private address (203.0.113.2, standing in for the internet),
# which `machine` reaches through `server` as its router (off-link, as the
# internet is on a real host). Both also share a public subnet of their own
# (198.51.100.0/24, and the driver's 2001:db8:1::/64): the host's own
# network, where home devices have public addresses.
# `machine` has a resolver on its own loopback (dnsmasq on 127.0.0.1, as
# systemd-resolved or a local cache would be) that knows inet.test and
# lan.test, and the session's host listener (TCP 127.0.0.1 and an abstract
# socket, common.nix).
#   * net (the default, shared=network, landlock off): reaches the host
#     loopback listener, its abstract socket, the LAN and the "internet"
#     (control: the host's namespace, as in Flatpak); no pasta, no
#     --block-fd in the dry run;
#   * nolo (network = "no-loopback", landlock off): its own namespace:
#     the host's loopback listener and abstract socket are refused
#     (ECONNREFUSED: nothing listens there in its namespace), the LAN and
#     the internet work, names resolve through the host's loopback
#     resolver; a port it listens on is not reachable from the host; the
#     dry run has pasta with --map-host-loopback none and no forwarding;
#   * nolo and nolan: a listener on all addresses of the host is not
#     reached through the host's addresses (pasta would deliver it over the
#     host's loopback, past its firewall); the app cannot delete or add
#     routing rules, nor delete the packet filter (EPERM);
#   * nolo and nolan, with rp_filter 0 and 2: sockets that name their
#     interface (SO_BINDTODEVICE, IP_PKTINFO, IP_UNICAST_IF) or a source
#     address get no further than others: nothing sent to a refused
#     destination (nolan: the LAN, multicast and broadcast; both: the host's
#     addresses) is seen on the host or on `server`, whose packets a sniffer
#     records; DNS, the internet and the app's own addresses still work;
#   * a kernel without nf_tables: both modes refuse to start (126), the
#     app without the option starts;
#   * nolan (network = "no-lan", landlock auto): as nolo, and the LAN
#     address and IPv6 unique-local and site-local ones give
#     EACCES, as does a neighbour on the host's own public subnet and
#     IPv6 /64 (nolo reaches it), and a port other than 53 on the
#     resolver addresses,
#     while the internet one works; the dry run scopes
#     abstract sockets (the host's abstract sockets are not in its
#     namespace anyway);
#   * nonet (network = "no-lan" without shared=network): nothing is
#     reachable, no pasta (the option only applies with the network);
#   * no pasta process outlives its sandbox.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;
  # A GUI app whose bin/ entry runs its arguments; `netcheck` on PATH.
  mkNetApp =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/libexec $out/share/applications
      cat > $out/libexec/netcheck <<EOF
      #!${pkgs.bash}/bin/bash
      exec ${pkgs.python3}/bin/python3 -I ${./netcheck.py} "\$@"
      EOF
      cat > $out/bin/${pname} <<EOF
      #!${pkgs.bash}/bin/bash
      export PATH=$out/libexec:${
        lib.makeBinPath [
          pkgs.bash
          pkgs.coreutils
        ]
      }
      exec "\$@"
      EOF
      chmod 0755 $out/bin/${pname} $out/libexec/netcheck
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Terminal=false
      Categories=Utility;
      EOF
    '';
  names = [
    "net"
    "nolo"
    "nolan"
    "nonet"
  ];
  apps = lib.genAttrs names (n: mkNetApp "flatnix-vmtest-net-${n}");
  netPerms = [
    "--share=ipc"
    "--share=network"
    "--socket=wayland"
  ];
  serverPort = 8080;
in
{
  name = "flatnix-network";

  nodes.server = _: {
    networking.firewall.allowedTCPPorts = [ serverPort ];
    systemd.services.vmtest-server = {
      description = "TCP listener on all addresses (flatnix VM tests)";
      wantedBy = [ "multi-user.target" ];
      serviceConfig.ExecStart = "${pkgs.python3}/bin/python3 -m http.server ${toString serverPort} --bind 0.0.0.0";
    };
  };

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      environment.systemPackages = lib.attrValues apps ++ [ pkgs.dnsmasq ];
      security.flatnix = {
        enable = true;
        apps = {
          flatnix-vmtest-net-net = {
            replacePermissions = true;
            permissions = netPerms;
            landlock = "off";
          };
          flatnix-vmtest-net-nolo = {
            replacePermissions = true;
            permissions = netPerms;
            landlock = "off";
            network = "no-loopback";
          };
          flatnix-vmtest-net-nolan = {
            replacePermissions = true;
            permissions = netPerms;
            network = "no-lan";
          };
          flatnix-vmtest-net-nonet = {
            replacePermissions = true;
            permissions = [ "--socket=wayland" ];
            network = "no-lan";
          };
        };
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        report = "${nodes.machine.system.build.flatnixReport}";
      }
      // common.nodeCfg nodes
    )
    + ''
      SW = "/run/current-system/sw/bin"
      PY = CFG["python"]
      NETCHECK = "${./netcheck.py}"
      DNSMASQ = "${pkgs.dnsmasq}/bin/dnsmasq"
      NAMES = ${builtins.toJSON names}
      LAN = "${nodes.server.networking.primaryIPAddress}"
      MACHINE = "${nodes.machine.networking.primaryIPAddress}"
      INET = "203.0.113.2"
      # a neighbour on the host's own public subnet and IPv6 /64
      NEIGH = "198.51.100.2"
      NEIGH6 = "${nodes.server.networking.primaryIPv6Address}"
      MACHINE6 = "${nodes.machine.networking.primaryIPv6Address}"
      PORT = ${toString serverPort}
      LOOPBACK_PORT = CFG["port"]
      ABSTRACT = CFG["abstract"]


      def app(n: str) -> str:
          return f"{SW}/flatnix-vmtest-net-{n}"


      def inside(n: str, *args: str) -> dict:
          """netcheck's JSON line from inside app n's sandbox."""
          err = f"/tmp/net-{n}.err"
          cmd = " ".join(shlex.quote(a) for a in args)
          status, out = machine.execute(as_alice(f"{app(n)} netcheck {cmd} 2>{err}"))  # noqa: F821
          check(
              status == 0 and bool(out.strip()),
              f"{n}: netcheck {cmd} exited {status}:\n{out}\n{machine.execute(f'cat {err}')[1]}",  # noqa: F821
          )
          return json.loads(out.strip().splitlines()[-1])


      def host(*args: str) -> dict:
          cmd = " ".join(shlex.quote(a) for a in args)
          return json.loads(alice(f"{PY} -I {NETCHECK} {cmd}").strip().splitlines()[-1])


      def dry(n: str) -> dict:
          run, prof, _ = wrapper_script(app(n))
          return json.loads(alice(f"{run} --profile {prof} --print-bwrap-args=json -- true"))


      def pastas() -> list[str]:
          # pgrep exits 1 for no match; an error (2, 3) is not "none left"
          st, out = machine.execute("pgrep -a -x pasta")  # noqa: F821
          if st not in (0, 1):
              return [f"pgrep failed (exit {st}): {out.strip()}"]
          return [ln for ln in out.splitlines() if ln.strip()]


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()
          server.wait_for_unit("vmtest-server.service")  # noqa: F821

      if not CFG["preconditionsOnly"]:
          with subtest("hosts: an internet-like address, a resolver on the loopback"):
              # 203.0.113.0/24 (TEST-NET-3) is not a private range: it stands
              # in for the internet, off-link behind `server` as the router
              server.succeed("ip addr add 203.0.113.2/32 dev eth1")  # noqa: F821
              sh(f"ip route add 203.0.113.0/24 via {LAN} dev eth1")
              # the host's own public networks, with `server` as a neighbour
              # on them (no-lan takes them from the host's interfaces)
              server.succeed("ip addr add 198.51.100.2/24 dev eth1")  # noqa: F821
              sh("ip addr add 198.51.100.1/24 dev eth1")
              # (the test driver already gives both an address in
              # 2001:db8:1::/64 on that interface)
              server.wait_until_succeeds(f"{PY} -I {NETCHECK} tcp 127.0.0.1 {PORT} | grep -q OK", timeout=60)  # noqa: F821
              sh(
                  f"{DNSMASQ} --no-resolv --no-hosts --listen-address=127.0.0.1 --bind-interfaces "
                  f"--address=/inet.test/{INET} --address=/lan.test/{LAN} --pid-file=/run/vmtest-dnsmasq.pid"
              )
              sh("rm -f /etc/resolv.conf && echo 'nameserver 127.0.0.1' > /etc/resolv.conf")
              machine.wait_until_succeeds(f"{PY} -I {NETCHECK} resolve inet.test | grep -q {INET}", timeout=30)  # noqa: F821
              for h in (LAN, INET, NEIGH):
                  check(host("tcp", h, str(PORT))["result"] == "OK", f"host cannot reach {h}:{PORT}")
              check(host("tcp", "127.0.0.1", str(LOOPBACK_PORT))["result"] == "OK", "no host loopback listener")
              check(host("abstract", ABSTRACT)["result"] == "OK", "no host abstract socket")

          for n in NAMES:
              with subtest(f"{n}: profile"):
                  prof = read_json(wrapper_script(app(n))[1])
                  machine.log(f"{n}: options {prof['options']} tools {prof['tools']}")  # noqa: F821
                  want = {"nolo": "no-loopback", "nolan": "no-lan", "nonet": "no-lan"}.get(n)
                  check(prof["options"].get("network") == want, f"{n}: options.network {prof['options']}")
                  check(("pasta" in prof["tools"]) == (want is not None), f"{n}: tools {prof['tools']}")

          with subtest("dry runs"):
              d = {n: dry(n) for n in NAMES}
              for n in ("net", "nonet"):
                  check(d[n]["network"] is None, f"{n}: pasta in the dry run: {d[n]['network']}")
                  for opt in ("--block-fd", "--json-status-fd"):
                      check(opt not in d[n]["bwrap"], f"{n}: {opt} in the dry run")
              check("--unshare-net" not in d["net"]["bwrap"], "net: --unshare-net")
              check("--unshare-net" in d["nonet"]["bwrap"], "nonet: no --unshare-net")
              for n in ("nolo", "nolan"):
                  a, p = d[n]["bwrap"], d[n]["network"]
                  check(p is not None and p[0].endswith("/bin/pasta"), f"{n}: no pasta: {p}")
                  for opt in ("--unshare-net", "--block-fd", "--json-status-fd"):
                      check(opt in a, f"{n}: no {opt}")
                  pairs = {(p[i], p[i + 1]) for i in range(len(p) - 1)}
                  for k in ("--map-host-loopback", "--tcp-ports", "--udp-ports", "--tcp-ns", "--udp-ns"):
                      check((k, "none") in pairs, f"{n}: {k} none missing: {p}")
                  check("--disable-userns" in a, f"{n}: user namespaces not disabled")
              check(d["nolan"]["landlock"] is not None and "abstract-unix-socket" in d["nolan"]["landlock"]["scoped"], f"nolan: landlock {d['nolan']['landlock']}")

          with subtest("net (host namespace): loopback, abstract socket, LAN and internet"):
              check(inside("net", "tcp", "127.0.0.1", str(LOOPBACK_PORT))["result"] == "OK", "net: no host loopback")
              check(inside("net", "abstract", ABSTRACT)["result"] == "OK", "net: no abstract socket")
              for h in (LAN, INET):
                  check(inside("net", "tcp", h, str(PORT))["result"] == "OK", f"net: {h}")

          for n in ("nolo", "nolan"):
              with subtest(f"{n}: no host loopback, no host abstract socket"):
                  r = inside(n, "tcp", "127.0.0.1", str(LOOPBACK_PORT))["result"]
                  check(r == "ECONNREFUSED", f"{n}: host loopback listener: {r}")
                  r = inside(n, "abstract", ABSTRACT)["result"]
                  check(r == "ECONNREFUSED", f"{n}: host abstract socket: {r}")
              with subtest(f"{n}: internet and DNS through the host's loopback resolver"):
                  check(inside(n, "tcp", INET, str(PORT))["result"] == "OK", f"{n}: internet")
                  res = inside(n, "resolve", "inet.test")
                  check(res["addrs"] == [INET], f"{n}: resolve inet.test: {res}")
                  check(inside(n, "tcp", "inet.test", str(PORT))["result"] == "OK", f"{n}: inet.test")

          with subtest("nolo: the LAN"):
              check(inside("nolo", "tcp", LAN, str(PORT))["result"] == "OK", "nolo: LAN")
              check(inside("nolo", "tcp", NEIGH, str(PORT))["result"] == "OK", "nolo: neighbour on the host's subnet")

          with subtest("nolo, nolan: no host address, past the host's firewall"):
              # a listener on all addresses of the host, which its firewall
              # closes to the LAN; pasta would reach it over the host's
              # loopback through any host address the namespace does not have
              machine.execute(f"{PY} -I {NETCHECK} listen 47901 120 >/tmp/net-wild.out 2>&1 &")  # noqa: F821
              machine.wait_until_succeeds("grep -q listening /tmp/net-wild.out", timeout=60)  # noqa: F821
              check(host("tcp", MACHINE, "47901")["result"] == "OK", "no host wildcard listener")
              for n in ("nolo", "nolan"):
                  for h in (MACHINE, "198.51.100.1", MACHINE6):
                      r = inside(n, "tcp", h, "47901")["result"]
                      # EACCES: a rule refuses it; ECONNREFUSED: pasta copied
                      # that address into the namespace, where it is the app's
                      check(r in ("EACCES", "ECONNREFUSED"), f"{n}: host address {h}: {r}")

          for n in ("nolo", "nolan"):
              with subtest(f"{n}: the app cannot change its routing rules"):
                  r = inside(n, "rules")
                  check(all(r[k] == "EPERM" for k in ("delete", "add", "filter", "filter6")), f"{n}: rules: {r}")

          with subtest("sniffers on both machines"):
              SNIFFED = "/tmp/vmtest-sniffed"
              for m in (machine, server):  # noqa: F821
                  m.succeed(f"touch {SNIFFED}")
                  m.execute(f"{PY} -I {NETCHECK} sniff {SNIFFED} >/tmp/sniff.out 2>&1 &")
                  m.wait_until_succeeds("grep -q sniffing /tmp/sniff.out", timeout=60)
              ports = iter(range(20000, 30000))

              def seen(m: Any, port: int) -> list[str]:
                  return [ln for ln in m.succeed(f"cat {SNIFFED}").splitlines() if ln.endswith(f" {port}")]

              def arrived(m: Any, port: int) -> bool:
                  return bool(wait_for(lambda: seen(m, port)))

              def settled(n: str) -> None:
                  """Until a packet sent now has arrived: those before it have too."""
                  port = next(ports)
                  inside(n, "bound", INET, str(port))
                  for m in (machine, server):  # noqa: F821
                      check(arrived(m, port), f"{n}: no packet to {INET}:{port} seen")

              # the sniffer sees what reaches the host over its loopback
              port = next(ports)
              host("tcp", MACHINE, str(port))
              check(arrived(machine, port), "the host's sniffer misses its loopback")  # noqa: F821

          # (2001:db8:1::, the subnet-router anycast address, is the host's
          # while it forwards IPv6)
          sh("sysctl -w net.ipv6.conf.all.forwarding=1")
          HOST_ADDRS = (MACHINE, "198.51.100.1", "127.0.0.1", MACHINE6, "2001:db8:1::")
          LAN_ADDRS = (LAN, NEIGH, NEIGH6, "224.0.0.251", "239.255.255.250", "255.255.255.255")
          for rp in (0, 2):
              # a new network namespace takes both from the host's
              sh(f"sysctl -w net.ipv4.conf.all.rp_filter=0 net.ipv4.conf.default.rp_filter={rp}")
              with subtest(f"rp_filter {rp}: bound sockets reach what the mode allows"):
                  for n in ("nolo", "nolan"):
                      r = inside(n, "bound", INET, str(PORT))
                      check(r["rp_filter"] == rp, f"{n}: rp_filter {r['rp_filter']}, not {rp}")
                      check(set(r["results"].values()) == {"OK"}, f"{n}: internet: {r}")
                      r = inside(n, "bound", "169.254.0.53", "53")["results"]
                      check(set(r.values()) == {"OK"}, f"{n}: DNS: {r}")
                      r = inside(n, "self")["results"]
                      check(set(r.values()) == {"OK"}, f"{n}: its own addresses: {r}")
                  # the control for the refusals below: the same attempts
                  # arrive where the LAN is allowed
                  for h in (LAN, NEIGH):
                      port = next(ports)
                      r = inside("nolo", "bound", h, str(port))["results"]
                      check(all(v == "OK" for k, v in r.items() if k.startswith("udp")), f"nolo: {h}: {r}")
                      check(arrived(server, port), f"nolo: nothing arrived at {h}")  # noqa: F821

              for n, dests in (("nolo", HOST_ADDRS), ("nolan", HOST_ADDRS + LAN_ADDRS)):
                  with subtest(f"{n}, rp_filter {rp}: bound sockets are refused as others are"):
                      used: dict[int, str] = {}
                      for h in dests:
                          port = next(ports)
                          used[port] = h
                          for way, res in inside(n, "bound", h, str(port))["results"].items():
                              if h == "127.0.0.1" and way in ("tcp source", "udp source"):
                                  continue  # stays on the namespace's own loopback
                              # a TCP connect the filter drops times out
                              want = ["EACCES", "EPERM"]
                              if way.startswith("tcp"):
                                  want += ["ETIMEDOUT", "ENETUNREACH"]
                              check(res in want, f"{n}: {way} to {h}: {res}")
                      settled(n)
                      for port, h in used.items():
                          for m in (machine, server):  # noqa: F821
                              check(not seen(m, port), f"{n}: {h}: arrived on {m.name}: {seen(m, port)}")

          with subtest("nolan: no LAN"):
              # NEIGH, NEIGH6: the host's own public networks (from its
              # interfaces at launch), not in any fixed private range
              for h in (LAN, "lan.test", "169.254.1.1", "10.0.2.2", "fd12::1", "fec0::1", NEIGH, NEIGH6):
                  r = inside("nolan", "tcp", h, str(PORT))["result"]
                  check(r == "EACCES", f"nolan: {h}: {r}")
              # the DNS exemption is port 53 only
              # (pasta would pass port 853 on to the host's resolver too)
              for h in ("169.254.0.53", "fd00:f1a7::53"):
                  for n in ("nolo", "nolan"):
                      for p in ("80", "853"):
                          r = inside(n, "tcp", h, p)["result"]
                          check(r == "EACCES", f"{n}: {h} port {p}: {r}")

          with subtest("nolo: no inbound port forwarding"):
              machine.execute(as_alice(f"{app('nolo')} netcheck listen 47900 20 >/tmp/net-listen.out 2>&1 &"))  # noqa: F821
              machine.wait_until_succeeds("grep -q listening /tmp/net-listen.out", timeout=60)  # noqa: F821
              r = host("tcp", "127.0.0.1", "47900")["result"]
              check(r == "ECONNREFUSED", f"host reached the app's port: {r}")
              # pasta binds nothing on the host for it (-t none), on any address
              ls = sh("ss -ltnH 'sport = :47900'").strip()
              check(ls == "", f"a host socket listens on the app's port: {ls}")
              r = json.loads(server.succeed(f"{PY} -I {NETCHECK} tcp {MACHINE} 47900").strip().splitlines()[-1])["result"]  # noqa: F821
              check(r != "OK", f"the LAN reached the app's port: {r}")

          with subtest("nonet: no network at all"):
              for h, p in ((LAN, PORT), (INET, PORT), ("127.0.0.1", LOOPBACK_PORT)):
                  r = inside("nonet", "tcp", h, str(p))["result"]
                  check(r in ("ENETUNREACH", "ECONNREFUSED"), f"nonet: {h}: {r}")

          with subtest("no pasta outlives its sandbox"):
              left = wait_gone(pastas, timeout=60)
              check(not left, f"pasta still runs: {left}")

          with subtest("a kernel without nf_tables: no start"):
              # last: this takes the host's firewall down
              sh("systemctl stop firewall.service")
              sh("${pkgs.nftables}/bin/nft flush ruleset")
              # nothing loads it again
              sh("sysctl -w kernel.modprobe=/nonexistent")

              def unload() -> bool:
                  """Remove nf_tables and what uses it (namespaces of ended
                  apps may hold it for a moment)."""
                  mods = {f[0]: f[3].strip(",").split(",") for f in (ln.split() for ln in sh("cat /proc/modules").splitlines())}
                  if "nf_tables" not in mods:
                      return True
                  for user in mods["nf_tables"]:
                      if user != "-":
                          machine.execute(f"rmmod {user}")  # noqa: F821
                  machine.execute("rmmod nf_tables")  # noqa: F821
                  return False

              check(bool(wait_for(unload, timeout=60)), f"nf_tables still loaded: {sh('lsmod')}")
              for n in ("nolo", "nolan"):
                  status, out = machine.execute(as_alice(f"{app(n)} netcheck self 2>/tmp/net-nonft.err"))  # noqa: F821
                  err = sh("cat /tmp/net-nonft.err")
                  check(status == 126 and not out.strip(), f"{n}: exit {status}: {out}\n{err}")
                  check("adding the packet filter failed" in err and "nf_tables" in err, f"{n}: {err}")
              check(inside("net", "tcp", LAN, str(PORT))["result"] == "OK", "net: does not start without nf_tables")
    '';
}
