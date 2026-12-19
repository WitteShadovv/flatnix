// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Port of Flatpak's common/flatpak-run-x11.c (DISPLAY parsing, socket bind,
//! filtered Xauthority), without libXau: the Xauthority format is parsed
//! and written directly.
//   Copyright © 2014-2019 Red Hat, Inc

use super::bwrap::Bwrap;
use crate::context::SHARED_NETWORK;
use crate::util;

pub const FAMILY_LOCAL: u16 = 256;
pub const FAMILY_WILD: u16 = 65535;
pub const FAMILY_INTERNET6: u16 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Xauth {
    pub family: u16,
    pub address: Vec<u8>,
    pub number: Vec<u8>,
    pub name: Vec<u8>,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDisplay {
    pub family: u16,
    pub x11_socket: Option<String>,
    pub remote_host: Option<String>,
    pub display_nr: String,
}

/// `flatpak_run_parse_x11_display`.
pub fn parse_display(display: &str) -> Result<ParsedDisplay, String> {
    let colon = display
        .rfind(':')
        .ok_or_else(|| format!("No colon found in DISPLAY={}", display))?;
    let rest = &display[colon + 1..];
    if !rest.bytes().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        return Err(format!("Colon not followed by a digit in DISPLAY={}", display));
    }
    let nr: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if colon == 0 || display.starts_with("unix:") {
        Ok(ParsedDisplay {
            family: FAMILY_LOCAL,
            x11_socket: Some(format!("/tmp/.X11-unix/X{}", nr)),
            remote_host: None,
            display_nr: nr,
        })
    } else if display.starts_with('[') && colon >= 1 && display.as_bytes()[colon - 1] == b']' {
        Ok(ParsedDisplay {
            family: FAMILY_INTERNET6,
            x11_socket: None,
            remote_host: Some(display[1..colon - 1].to_string()),
            display_nr: nr,
        })
    } else {
        Ok(ParsedDisplay {
            family: FAMILY_WILD,
            x11_socket: None,
            remote_host: Some(display[..colon].to_string()),
            display_nr: nr,
        })
    }
}

pub fn parse_xauthority(data: &[u8]) -> Vec<Xauth> {
    let mut out = Vec::new();
    let mut i = 0;
    let rd16 = |d: &[u8], i: usize| -> Option<u16> { Some(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?])) };
    let rdbuf = |d: &[u8], i: &mut usize| -> Option<Vec<u8>> {
        let n = rd16(d, *i)? as usize;
        *i += 2;
        let b = d.get(*i..*i + n)?.to_vec();
        *i += n;
        Some(b)
    };
    while let Some(family) = rd16(data, i) {
        let mut j = i + 2;
        let (Some(address), Some(number), Some(name), Some(d)) = (
            rdbuf(data, &mut j),
            rdbuf(data, &mut j),
            rdbuf(data, &mut j),
            rdbuf(data, &mut j),
        ) else {
            break;
        };
        out.push(Xauth {
            family,
            address,
            number,
            name,
            data: d,
        });
        i = j;
    }
    out
}

pub fn write_xauth_entry(x: &Xauth, out: &mut Vec<u8>) {
    out.extend_from_slice(&x.family.to_be_bytes());
    for b in [&x.address, &x.number, &x.name, &x.data] {
        out.extend_from_slice(&(b.len() as u16).to_be_bytes());
        out.extend_from_slice(b);
    }
}

/// `xauth_entry_should_propagate`.
pub fn should_propagate(
    xa: &Xauth,
    family: u16,
    remote: Option<&str>,
    local_hostname: &str,
    number: &str,
    xauthlocalhostname: Option<&str>,
) -> bool {
    if family != FAMILY_WILD && xa.family != family && xa.family != FAMILY_WILD {
        return false;
    }
    if xa.family != FAMILY_WILD && xa.family != FAMILY_LOCAL {
        match remote {
            Some(r) if r.as_bytes() == xa.address.as_slice() => {}
            _ => return false,
        }
    }
    if xa.family == FAMILY_LOCAL && local_hostname.as_bytes() != xa.address.as_slice() {
        match xauthlocalhostname {
            Some(h) if h.as_bytes() == xa.address.as_slice() => {}
            _ => return false,
        }
    }
    if !xa.number.is_empty() && number.as_bytes() != xa.number.as_slice() {
        // Xau gives NULL number only for zero-length; libXau compares when set
        return false;
    }
    true
}

pub fn nodename() -> String {
    // SAFETY: zeroed utsname is a valid out-parameter.
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer.
    if unsafe { libc::uname(&mut u) } != 0 {
        return String::new();
    }
    let b: Vec<u8> = u.nodename.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&b).into_owned()
}

/// libXau's `XauFileName`, which `write_xauth` reads: `$XAUTHORITY` exactly
/// as set (an empty value names no file, so nothing is propagated), else
/// `<home>/.Xauthority`.
pub fn xauthority_path(xauthority: Option<&std::ffi::OsStr>, home: &str) -> Option<std::path::PathBuf> {
    match xauthority {
        Some(p) if p.is_empty() => None,
        Some(p) => Some(p.into()),
        None => Some(format!("{}/.Xauthority", home).into()),
    }
}

/// `write_xauth`: filtered Xauthority content.
pub fn filtered_xauthority(family: u16, remote: Option<&str>, number: &str, home: &str) -> Vec<u8> {
    let Some(path) = xauthority_path(std::env::var_os("XAUTHORITY").as_deref(), home) else {
        return Vec::new();
    };
    let Ok(data) = std::fs::read(&path) else {
        return Vec::new();
    };
    let node = nodename();
    let xlh = std::env::var("XAUTHLOCALHOSTNAME").ok();
    let mut out = Vec::new();
    for mut xa in parse_xauthority(&data) {
        if should_propagate(&xa, family, remote, &node, number, xlh.as_deref()) {
            if xa.family == FAMILY_LOCAL && xa.address != node.as_bytes() {
                xa.address = node.as_bytes().to_vec();
            }
            write_xauth_entry(&xa, &mut out);
        }
    }
    out
}

/// `flatpak_run_add_x11_args`.
pub fn add_x11_args(bw: &mut Bwrap, allowed: bool, shares: u32, home: &str) {
    bw.add(&["--tmpfs", "/tmp/.X11-unix"]);
    if !allowed {
        bw.unset_env("DISPLAY");
        return;
    }
    crate::debug("Allowing x11 access");
    let Ok(display) = std::env::var("DISPLAY") else {
        bw.unset_env("DISPLAY");
        return;
    };
    let pd = match parse_display(&display) {
        Ok(p) => p,
        Err(e) => {
            crate::warn(&e);
            bw.unset_env("DISPLAY");
            return;
        }
    };
    match &pd.x11_socket {
        Some(sock) if util::exists(sock) => {
            bw.add(&["--ro-bind", sock, sock]);
            bw.set_env("DISPLAY", &display);
        }
        _ => {
            if shares & SHARED_NETWORK == 0 {
                match &pd.x11_socket {
                    Some(s) => crate::warn(&format!("X11 socket {} does not exist in filesystem.", s)),
                    None => crate::warn("Remote X11 display detected."),
                }
                crate::warn("X11 access will require --share=network permission.");
            } else if let Some(s) = &pd.x11_socket {
                crate::warn(&format!(
                    "X11 socket {} does not exist in filesystem, trying to use abstract socket instead.",
                    s
                ));
            }
        }
    }
    let data = filtered_xauthority(pd.family, pd.remote_host.as_deref(), &pd.display_nr, home);
    bw.add_data("xauthority", &data, "/run/flatpak/Xauthority");
    bw.set_env("XAUTHORITY", "/run/flatpak/Xauthority");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays() {
        let p = parse_display(":0").unwrap();
        assert_eq!(p.family, FAMILY_LOCAL);
        assert_eq!(p.x11_socket.as_deref(), Some("/tmp/.X11-unix/X0"));
        let p = parse_display("unix:12.0").unwrap();
        assert_eq!(p.display_nr, "12");
        let p = parse_display("[::1]:3").unwrap();
        assert_eq!(p.family, FAMILY_INTERNET6);
        assert_eq!(p.remote_host.as_deref(), Some("::1"));
        let p = parse_display("host:1").unwrap();
        assert_eq!(p.family, FAMILY_WILD);
        assert!(parse_display("nocolon").is_err());
        assert!(parse_display("x:a").is_err());
    }

    #[test]
    fn xauthority_file_name() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::path::PathBuf;
        assert_eq!(
            xauthority_path(None, "/home/u"),
            Some(PathBuf::from("/home/u/.Xauthority"))
        );
        assert_eq!(
            xauthority_path(Some(OsStr::new("/run/user/1/xauth_X")), "/home/u"),
            Some(PathBuf::from("/run/user/1/xauth_X"))
        );
        // XauFileName returns "" and fopen fails: no cookie, never ~/.Xauthority
        assert_eq!(xauthority_path(Some(OsStr::new("")), "/home/u"), None);
        // not UTF-8: still the variable's file, not the fallback
        let raw = OsStr::from_bytes(b"/tmp/xa\xff");
        assert_eq!(xauthority_path(Some(raw), "/home/u"), Some(PathBuf::from(raw)));
    }

    #[test]
    fn xauth_filter() {
        let local = Xauth {
            family: FAMILY_LOCAL,
            address: b"myhost".to_vec(),
            number: b"0".to_vec(),
            name: b"MIT-MAGIC-COOKIE-1".to_vec(),
            data: vec![1; 16],
        };
        let other_dpy = Xauth {
            number: b"1".to_vec(),
            ..local.clone()
        };
        let other_host = Xauth {
            address: b"elsewhere".to_vec(),
            ..local.clone()
        };
        let inet = Xauth {
            family: 0,
            address: vec![10, 0, 0, 1],
            ..local.clone()
        };
        let mut buf = Vec::new();
        for x in [&local, &other_dpy, &other_host, &inet] {
            write_xauth_entry(x, &mut buf);
        }
        let parsed = parse_xauthority(&buf);
        assert_eq!(parsed.len(), 4);
        let keep: Vec<&Xauth> = parsed
            .iter()
            .filter(|x| should_propagate(x, FAMILY_LOCAL, None, "myhost", "0", None))
            .collect();
        assert_eq!(keep, vec![&local]);
        let keep2: Vec<&Xauth> = parsed
            .iter()
            .filter(|x| should_propagate(x, FAMILY_LOCAL, None, "myhost", "0", Some("elsewhere")))
            .collect();
        assert_eq!(keep2.len(), 2);
    }

    /// The cookie filter keeps only the entries for the display being
    /// passed: a cookie of another family, address or display number never
    /// reaches the sandbox.
    #[test]
    fn xauth_filter_family_and_address() {
        let cookie = |family: u16, address: &[u8], number: &[u8]| Xauth {
            family,
            address: address.to_vec(),
            number: number.to_vec(),
            name: b"MIT-MAGIC-COOKIE-1".to_vec(),
            data: vec![7; 16],
        };
        const FAMILY_INTERNET: u16 = 0;
        let local = |x: &Xauth, xlh: Option<&str>| should_propagate(x, FAMILY_LOCAL, None, "myhost", "0", xlh);
        // a FamilyInternet cookie for a local display
        assert!(!local(&cookie(FAMILY_INTERNET, b"myhost", b"0"), None));
        assert!(!local(&cookie(FAMILY_INTERNET6, b"myhost", b"0"), None));
        // a local cookie of another host, unless XAUTHLOCALHOSTNAME names it
        assert!(!local(&cookie(FAMILY_LOCAL, b"otherhost", b"0"), None));
        assert!(!local(&cookie(FAMILY_LOCAL, b"otherhost", b"0"), Some("thirdhost")));
        assert!(local(&cookie(FAMILY_LOCAL, b"otherhost", b"0"), Some("otherhost")));
        assert!(local(&cookie(FAMILY_LOCAL, b"myhost", b"0"), None));
        // FamilyWild matches any address; the number still has to match
        assert!(local(&cookie(FAMILY_WILD, b"anything", b"0"), None));
        assert!(local(&cookie(FAMILY_WILD, b"", b""), None));
        assert!(!local(&cookie(FAMILY_WILD, b"anything", b"1"), None));
        // remote displays: the address must be the display's host
        let remote = |x: &Xauth, host: &str| should_propagate(x, FAMILY_INTERNET6, Some(host), "myhost", "0", None);
        assert!(remote(&cookie(FAMILY_INTERNET6, b"::1", b"0"), "::1"));
        assert!(!remote(&cookie(FAMILY_INTERNET6, b"::2", b"0"), "::1"));
        assert!(!remote(&cookie(FAMILY_LOCAL, b"myhost", b"0"), "::1"));
        // a wildcard display (host:0) takes the cookie of any family whose
        // address is the host
        let wild = |x: &Xauth| should_propagate(x, FAMILY_WILD, Some("h"), "myhost", "0", None);
        assert!(wild(&cookie(FAMILY_INTERNET, b"h", b"0")));
        assert!(!wild(&cookie(FAMILY_INTERNET, b"other", b"0")));
    }
}
