// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `g_shell_parse_argv` (GLib, glib/gshell.c), byte for byte: how GLib
//! splits a desktop entry's `Exec` into words, and so the words
//! xdg-desktop-portal meant when it wrote one with `g_shell_quote`
//! (docs/architecture.md 6.15).

/// Split `line` like `g_shell_parse_argv`: first into tokens (unquoted
/// blanks separate them; quotes and backslashes are kept for the second
/// step; `#` at the start of a token starts a comment up to the end of the
/// line), then each token unquoted like `g_shell_unquote`. Errors where
/// GLib fails: an unterminated quote, a trailing backslash, no words.
pub fn parse_argv(line: &str) -> Result<Vec<String>, String> {
    tokenize(line)?.iter().map(|t| unquote(t)).collect()
}

/// `tokenize_command_line`.
fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let b = line.as_bytes();
    let mut out: Vec<String> = vec![];
    let mut cur: Option<Vec<u8>> = None;
    let mut quote: u8 = 0;
    // consecutive backslashes mod 2 (an escaped `"` inside `"…"`)
    let mut quoted = false;
    let delimit = |cur: &mut Option<Vec<u8>>, out: &mut Vec<String>| {
        if let Some(t) = cur.take() {
            // splitting at ASCII bytes keeps UTF-8 intact
            out.push(String::from_utf8(t).expect("split at ASCII"));
        }
    };
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if quote == b'\\' {
            if c != b'\n' {
                let t = cur.get_or_insert_with(Vec::new);
                t.push(b'\\');
                t.push(c);
            }
            quote = 0;
        } else if quote == b'#' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            quote = 0;
            if i >= b.len() {
                break;
            }
        } else if quote != 0 {
            if c == quote && !(quote == b'"' && quoted) {
                quote = 0;
            }
            cur.get_or_insert_with(Vec::new).push(c);
        } else {
            match c {
                b'\n' => delimit(&mut cur, &mut out),
                b' ' | b'\t' => {
                    if cur.as_ref().is_some_and(|t| !t.is_empty()) {
                        delimit(&mut cur, &mut out);
                    }
                }
                b'\'' | b'"' => {
                    cur.get_or_insert_with(Vec::new).push(c);
                    quote = c;
                }
                b'\\' => quote = c,
                b'#' => {
                    if i == 0 || matches!(b[i - 1], b' ' | b'\n' | 0) {
                        quote = c;
                    } else {
                        cur.get_or_insert_with(Vec::new).push(c);
                    }
                }
                _ => cur.get_or_insert_with(Vec::new).push(c),
            }
        }
        quoted = if c != b'\\' { false } else { !quoted };
        i += 1;
    }
    delimit(&mut cur, &mut out);
    match quote {
        0 => {}
        b'\\' => return Err("text ended just after a \\ character".into()),
        // GLib: a `#` that starts a comment as the text's last character
        // fails it as empty, whatever words came before (found by gshell_glib)
        b'#' => return Err("text was empty (or contained only whitespace)".into()),
        q => return Err(format!("text ended before the matching quote for {}", q as char)),
    }
    if out.is_empty() {
        return Err("text was empty (or contained only whitespace)".into());
    }
    Ok(out)
}

/// `g_shell_unquote`: outside quotes a backslash escapes any character
/// (a backslash-newline is removed); `'…'` is literal; inside `"…"` a
/// backslash escapes only `"`, `\`, `` ` ``, `$` and newline.
fn unquote(t: &str) -> Result<String, String> {
    let b = t.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                i += 1;
                if i < b.len() {
                    if b[i] != b'\n' {
                        out.push(b[i]);
                    }
                    i += 1;
                }
            }
            b'\'' => {
                let rest = &b[i + 1..];
                let end = rest
                    .iter()
                    .position(|c| *c == b'\'')
                    .ok_or("unmatched quotation mark")?;
                out.extend_from_slice(&rest[..end]);
                i += end + 2;
            }
            b'"' => {
                i += 1;
                loop {
                    let Some(&c) = b.get(i) else {
                        return Err("unmatched quotation mark".into());
                    };
                    i += 1;
                    match c {
                        b'"' => break,
                        b'\\' => match b.get(i) {
                            Some(&e @ (b'"' | b'\\' | b'`' | b'$' | b'\n')) => {
                                out.push(e);
                                i += 1;
                            }
                            _ => out.push(b'\\'),
                        },
                        _ => out.push(c),
                    }
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "invalid UTF-8".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Vec<String> {
        parse_argv(s).unwrap_or_else(|e| panic!("{:?}: {}", s, e))
    }

    #[test]
    fn like_g_shell_parse_argv() {
        // what xdg-desktop-portal writes (g_shell_quote: '…', ' as '\'')
        assert_eq!(
            p("flatpak run --command='bash\" org.example.Target -c \"echo done' 'org.example.Caller' arg"),
            [
                "flatpak",
                "run",
                "--command=bash\" org.example.Target -c \"echo done",
                "org.example.Caller",
                "arg"
            ]
        );
        assert_eq!(p("a 'it'\\''s' b"), ["a", "it's", "b"]);
        assert_eq!(p("  a\t b  "), ["a", "b"]);
        assert_eq!(p("a '' \"\" b"), ["a", "", "", "b"]);
        assert_eq!(p("a\nb"), ["a", "b"]);
        // backslash outside quotes: any character; backslash-newline goes
        assert_eq!(p("a\\ b c\\\nd \\'x"), ["a b", "cd", "'x"]);
        // a backslash-newline between words makes no word
        assert_eq!(p("a \\\n b"), ["a", "b"]);
        assert_eq!(p("a\\\n\\\nb"), ["ab"]);
        // inside "…": only " \ ` $ and newline are escaped
        assert_eq!(p("\"a\\\"b\\\\c\\$d\\`e\\nf\\\ng\""), ["a\"b\\c$d`e\\nf\ng"]);
        // quotes join with what is around them
        assert_eq!(p("x'a b'\"c d\"y"), ["xa bc dy"]);
        // `#` starts a comment at the start of a word (not after a tab)
        assert_eq!(p("a #b c\nd"), ["a", "d"]);
        assert_eq!(p("#a\nb"), ["b"]);
        assert_eq!(p("a #\n"), ["a"]);
        assert_eq!(p("a#b"), ["a#b"]);
        assert_eq!(p("a\t#b"), ["a", "#b"]);
        // field codes are text here
        assert_eq!(p("x '%u' %F --a=%c"), ["x", "%u", "%F", "--a=%c"]);
        // non-ASCII stays as it is, U+00A0 is not a blank
        assert_eq!(p("a\u{a0}b ü"), ["a\u{a0}b", "ü"]);
        for bad in ["", "  ", "#x", "'a", "\"a", "a\\", "a 'b\"", "\"a\\\"", "\\\n"] {
            assert!(parse_argv(bad).is_err(), "{:?}", bad);
        }
        // a `#` as the last character: no words, as in GLib (but "a #b" is "a")
        for empty in ["#", "a #", "a\n#", "a 'b' #"] {
            assert_eq!(
                parse_argv(empty),
                Err("text was empty (or contained only whitespace)".into()),
                "{:?}",
                empty
            );
        }
    }
}
