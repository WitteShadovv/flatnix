// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `--env-fd`: the caller's environment variables, which flatpak-portal puts
//! into a sealed memfd instead of the host process environment (the
//! CVE-2021-21261 fix). Parsed strictly as data; the variables only ever
//! reach the payload's environment inside the sub-instance
//! (docs/spawn.md 5.6).

use std::os::fd::RawFd;

use super::request::valid_env_name;
use super::sys;
use crate::util::{Error, Result};

pub const MAX_BYTES: usize = 1 << 20;
pub const MAX_ENTRIES: usize = 4096;

/// Parse `NAME=VALUE\0NAME=VALUE\0...` (every entry NUL-terminated).
pub fn parse_block(data: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    if data.len() > MAX_BYTES {
        return Err(Error::usage("--env-fd: more than 1 MiB"));
    }
    if data.is_empty() {
        return Ok(Vec::new());
    }
    if *data.last().unwrap() != 0 {
        return Err(Error::usage("--env-fd: last entry is not NUL-terminated"));
    }
    let mut out = Vec::new();
    for entry in data[..data.len() - 1].split(|b| *b == 0) {
        if out.len() >= MAX_ENTRIES {
            return Err(Error::usage("--env-fd: too many entries"));
        }
        let Some(eq) = entry.iter().position(|b| *b == b'=') else {
            return Err(Error::usage("--env-fd: entry without '='"));
        };
        let (name, value) = (&entry[..eq], &entry[eq + 1..]);
        if !valid_env_name(name) {
            return Err(Error::usage("--env-fd: invalid variable name"));
        }
        out.push((name.to_vec(), value.to_vec()));
    }
    Ok(out)
}

/// Read the block from `fd` (from offset 0, bounded) and parse it.
pub fn read(fd: RawFd) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let st = sys::fstat(fd).map_err(|e| Error::usage(format!("--env-fd: {}", e)))?;
    if st.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(Error::usage("--env-fd is not a regular file (memfd)"));
    }
    let data = sys::pread_bounded(fd, MAX_BYTES).map_err(|e| Error::usage(format!("--env-fd: {}", e)))?;
    parse_block(&data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_entries() {
        let v = parse_block(b"A=1\0LD_PRELOAD=/x.so\0EMPTY=\0EQ=a=b\0").unwrap();
        assert_eq!(v.len(), 4);
        assert_eq!(v[1], (b"LD_PRELOAD".to_vec(), b"/x.so".to_vec()));
        assert_eq!(v[3], (b"EQ".to_vec(), b"a=b".to_vec()));
        assert!(parse_block(b"").unwrap().is_empty());
    }

    #[test]
    fn malformed_blocks_fail() {
        for bad in [
            &b"A=1"[..], // not terminated
            b"=1\0",     // empty name
            b"NOEQ\0",   // no '='
            b"A=1\0\0",  // empty entry
            b"\0",       // empty entry
        ] {
            assert!(parse_block(bad).is_err(), "{:?}", bad);
        }
        let mut big = vec![b'A'; MAX_BYTES];
        big.push(0);
        assert!(parse_block(&big).is_err());
        let mut many = Vec::new();
        for i in 0..=MAX_ENTRIES {
            many.extend_from_slice(format!("V{}=1\0", i).as_bytes());
        }
        assert!(parse_block(&many).is_err());
        let long_name = [vec![b'N'; 5000], b"=1\0".to_vec()].concat();
        assert!(parse_block(&long_name).is_err());
    }

    #[test]
    fn fuzz_never_panics() {
        // deterministic xorshift: random blocks either parse or fail cleanly
        let mut s: u64 = 0x9e3779b97f4a7c15;
        for _ in 0..2000 {
            let len = (s % 64) as usize;
            let mut b = Vec::with_capacity(len);
            for _ in 0..len {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                b.push(match s % 5 {
                    0 => 0,
                    1 => b'=',
                    _ => (s >> 8) as u8,
                });
            }
            if let Ok(v) = parse_block(&b) {
                for (n, _) in v {
                    assert!(valid_env_name(&n));
                }
            }
        }
    }

    #[test]
    fn reads_memfd() {
        let fd = crate::util::sealed_memfd("env", b"X=1\0").unwrap();
        use std::os::fd::AsRawFd;
        assert_eq!(read(fd.as_raw_fd()).unwrap(), vec![(b"X".to_vec(), b"1".to_vec())]);
        // a pipe is refused
        let mut p = [0; 2];
        // SAFETY: valid array.
        unsafe { libc::pipe(p.as_mut_ptr()) };
        assert!(read(p[0]).is_err());
        // SAFETY: our fds.
        unsafe {
            libc::close(p[0]);
            libc::close(p[1]);
        }
    }

    #[test]
    fn size_boundary() {
        // exactly MAX_BYTES: one entry filling the block
        let mut exact = b"A=".to_vec();
        exact.resize(MAX_BYTES - 1, b'v');
        exact.push(0);
        assert_eq!(exact.len(), MAX_BYTES);
        let v = parse_block(&exact).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].1.len(), MAX_BYTES - 3);
        let mut over = exact.clone();
        over.insert(2, b'v');
        assert_eq!(over.len(), MAX_BYTES + 1);
        assert_eq!(parse_block(&over).unwrap_err().msg, "--env-fd: more than 1 MiB");
        // MAX_ENTRIES entries are fine, one more is not
        let block = |n: usize| {
            (0..n)
                .flat_map(|i| format!("V{}=\0", i).into_bytes())
                .collect::<Vec<u8>>()
        };
        assert_eq!(parse_block(&block(MAX_ENTRIES)).unwrap().len(), MAX_ENTRIES);
        assert_eq!(
            parse_block(&block(MAX_ENTRIES + 1)).unwrap_err().msg,
            "--env-fd: too many entries"
        );
    }

    /// Random blocks of valid entries round-trip; a block is refused if and
    /// only if it has an invalid name, an entry without '=' or no final NUL
    /// (and each refusal says which).
    #[test]
    fn roundtrip_and_refusal_property() {
        let mut s: u64 = 0x243f6a8885a308d3;
        let mut rnd = move |n: u64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s % n
        };
        for _ in 0..2000 {
            let count = rnd(8) as usize;
            let mut entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            for _ in 0..count {
                // names: any bytes but NUL and '=', 1..=12 long
                let name: Vec<u8> = (0..1 + rnd(12))
                    .map(|_| match rnd(256) as u8 {
                        0 | b'=' => b'N',
                        c => c,
                    })
                    .collect();
                // values: any bytes but NUL, '=' included
                let value: Vec<u8> = (0..rnd(16))
                    .map(|_| match rnd(256) as u8 {
                        0 => b'=',
                        c => c,
                    })
                    .collect();
                entries.push((name, value));
            }
            let mut data = Vec::new();
            for (n, v) in &entries {
                data.extend_from_slice(n);
                data.push(b'=');
                data.extend_from_slice(v);
                data.push(0);
            }
            assert_eq!(parse_block(&data).unwrap(), entries);
            if entries.is_empty() {
                continue;
            }
            // break one entry in one way
            let k = rnd(entries.len() as u64) as usize;
            let mut bad = entries.clone();
            let (want, no_eq) = match rnd(3) {
                0 => {
                    bad[k].0.clear();
                    ("--env-fd: invalid variable name", None)
                }
                1 => {
                    // drop the '=' (the value must not contain one then)
                    bad[k].1.retain(|b| *b != b'=');
                    ("--env-fd: entry without '='", Some(k))
                }
                _ => ("--env-fd: last entry is not NUL-terminated", None),
            };
            let mut data = Vec::new();
            for (i, (n, v)) in bad.iter().enumerate() {
                data.extend_from_slice(n);
                if no_eq != Some(i) {
                    data.push(b'=');
                }
                data.extend_from_slice(v);
                data.push(0);
            }
            if no_eq.is_none() && !bad[k].0.is_empty() {
                data.pop();
            }
            assert_eq!(parse_block(&data).unwrap_err().msg, want, "{:?}", data);
        }
    }
}
