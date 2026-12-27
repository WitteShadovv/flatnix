// SPDX-License-Identifier: GPL-3.0-or-later
//
//! libglib-2.0 itself as the oracle (feature `glib`): GKeyFile loading,
//! reading and writing, `g_shell_parse_argv` and `g_shell_quote`,
//! `g_unichar_isgraph`, and GVariant's type strings, normal form and
//! printer, called through its C API. Used by the targets keyfile_glib,
//! keyfile_write_glib, overrides_glib, gshell_glib and gvariant_glib, and
//! by tests/replay.rs (README.md).

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *mut c_char,
}

extern "C" {
    fn g_free(p: *mut c_void);
    fn g_strfreev(v: *mut *mut c_char);
    fn g_error_free(e: *mut GError);
    fn g_log_set_writer_func(f: *const c_void, data: *mut c_void, destroy: *const c_void);
    fn g_key_file_new() -> *mut c_void;
    fn g_key_file_free(k: *mut c_void);
    fn g_key_file_load_from_data(
        k: *mut c_void,
        data: *const c_char,
        len: usize,
        flags: c_int,
        err: *mut *mut GError,
    ) -> c_int;
    fn g_key_file_get_groups(k: *mut c_void, len: *mut usize) -> *mut *mut c_char;
    fn g_key_file_get_keys(
        k: *mut c_void,
        g: *const c_char,
        len: *mut usize,
        err: *mut *mut GError,
    ) -> *mut *mut c_char;
    fn g_key_file_get_string(
        k: *mut c_void,
        g: *const c_char,
        key: *const c_char,
        err: *mut *mut GError,
    ) -> *mut c_char;
    fn g_key_file_get_string_list(
        k: *mut c_void,
        g: *const c_char,
        key: *const c_char,
        len: *mut usize,
        err: *mut *mut GError,
    ) -> *mut *mut c_char;
    fn g_key_file_set_string(k: *mut c_void, g: *const c_char, key: *const c_char, v: *const c_char);
    fn g_key_file_set_string_list(
        k: *mut c_void,
        g: *const c_char,
        key: *const c_char,
        list: *const *const c_char,
        n: usize,
    );
    fn g_key_file_to_data(k: *mut c_void, len: *mut usize, err: *mut *mut GError) -> *mut c_char;
    fn g_shell_parse_argv(
        line: *const c_char,
        argc: *mut c_int,
        argv: *mut *mut *mut c_char,
        err: *mut *mut GError,
    ) -> c_int;
    fn g_shell_quote(s: *const c_char) -> *mut c_char;
    fn g_unichar_isgraph(c: u32) -> c_int;
    fn g_variant_type_string_is_valid(s: *const c_char) -> c_int;
    fn g_variant_type_is_definite(t: *const c_char) -> c_int;
    fn g_variant_new_from_data(
        t: *const c_char,
        data: *const c_void,
        size: usize,
        trusted: c_int,
        notify: *const c_void,
        user_data: *mut c_void,
    ) -> *mut c_void;
    fn g_variant_ref_sink(v: *mut c_void) -> *mut c_void;
    fn g_variant_unref(v: *mut c_void);
    fn g_variant_is_normal_form(v: *mut c_void) -> c_int;
    fn g_variant_print(v: *mut c_void, annotate: c_int) -> *mut c_char;
    fn g_variant_classify(v: *mut c_void) -> c_int;
    fn g_variant_get_type(v: *mut c_void) -> *const c_void;
    fn g_variant_type_element(t: *const c_void) -> *const c_void;
    fn g_variant_n_children(v: *mut c_void) -> usize;
    fn g_variant_get_child_value(v: *mut c_void, i: usize) -> *mut c_void;
    fn g_variant_get_variant(v: *mut c_void) -> *mut c_void;
    fn g_variant_new_variant(v: *mut c_void) -> *mut c_void;
    fn g_variant_new_maybe(t: *const c_void, v: *mut c_void) -> *mut c_void;
    fn g_variant_new_array(t: *const c_void, c: *const *mut c_void, n: usize) -> *mut c_void;
    fn g_variant_new_tuple(c: *const *mut c_void, n: usize) -> *mut c_void;
    fn g_variant_new_dict_entry(k: *mut c_void, v: *mut c_void) -> *mut c_void;
    fn g_variant_ref(v: *mut c_void) -> *mut c_void;
    fn g_variant_get_size(v: *mut c_void) -> usize;
    fn g_variant_get_data(v: *mut c_void) -> *const c_void;
}

/// GLib logs a critical for a name `g_key_file_set_*` refuses: silence it
/// (the targets compare what is written instead).
extern "C" fn quiet(_level: c_int, _fields: *const c_void, _n: usize, _data: *mut c_void) -> c_int {
    1 // G_LOG_WRITER_HANDLED
}

fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a writer function with GLib's signature, set once.
    ONCE.call_once(|| unsafe { g_log_set_writer_func(quiet as *const c_void, ptr::null_mut(), ptr::null()) });
}

/// SAFETY: `v` is a NULL-terminated array of C strings (freed by the caller).
unsafe fn strv(v: *mut *mut c_char) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while !(*v.add(i)).is_null() {
        out.push(CStr::from_ptr(*v.add(i)).to_string_lossy().into_owned());
        i += 1;
    }
    out
}

/// SAFETY: `s` is NULL or a string GLib allocated (freed here).
unsafe fn take(s: *mut c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let r = CStr::from_ptr(s).to_string_lossy().into_owned();
    g_free(s as *mut c_void);
    Some(r)
}

/// SAFETY: `e` is NULL or a GError GLib set.
unsafe fn failed(e: &mut *mut GError) -> bool {
    if e.is_null() {
        return false;
    }
    g_error_free(*e);
    *e = ptr::null_mut();
    true
}

/// One key as GLib reads it: name, `g_key_file_get_string`,
/// `g_key_file_get_string_list` (`None` where GLib fails).
pub type Key = (String, Option<String>, Option<Vec<String>>);

/// `g_key_file_load_from_data` (no flags): `None` if GLib refuses the
/// file, else its groups in order with their keys. GLib lists a key that
/// appears twice twice (with the last value); this keeps the first.
pub fn load(data: &str) -> Option<Vec<(String, Vec<Key>)>> {
    init();
    // SAFETY: every pointer passed is valid for the call; results are freed.
    unsafe {
        let k = g_key_file_new();
        let mut e = ptr::null_mut();
        let ok = g_key_file_load_from_data(k, data.as_ptr() as *const c_char, data.len(), 0, &mut e);
        if ok == 0 {
            failed(&mut e);
            g_key_file_free(k);
            return None;
        }
        let mut n = 0;
        let gs = g_key_file_get_groups(k, &mut n);
        let mut out = Vec::new();
        for g in strv(gs) {
            let gc = CString::new(g.as_str()).unwrap();
            let ks = g_key_file_get_keys(k, gc.as_ptr(), &mut n, &mut e);
            let mut keys: Vec<Key> = Vec::new();
            if !failed(&mut e) && !ks.is_null() {
                for key in strv(ks) {
                    if keys.iter().any(|(x, _, _)| *x == key) {
                        continue;
                    }
                    let kc = CString::new(key.as_str()).unwrap();
                    let s = take(g_key_file_get_string(k, gc.as_ptr(), kc.as_ptr(), &mut e));
                    let s = if failed(&mut e) { None } else { s };
                    let l = g_key_file_get_string_list(k, gc.as_ptr(), kc.as_ptr(), &mut n, &mut e);
                    let l = if failed(&mut e) || l.is_null() {
                        None
                    } else {
                        let v = strv(l);
                        g_strfreev(l);
                        Some(v)
                    };
                    keys.push((key, s, l));
                }
                g_strfreev(ks);
            }
            out.push((g, keys));
        }
        g_strfreev(gs);
        g_key_file_free(k);
        Some(out)
    }
}

pub enum Value<'a> {
    Str(&'a str),
    List(&'a [String]),
}

/// `g_key_file_set_string` / `g_key_file_set_string_list` for each entry,
/// then `g_key_file_to_data`. Strings must not contain NUL.
pub fn write(entries: &[(&str, &str, Value)]) -> String {
    init();
    // SAFETY: every pointer passed is valid for the call; results are freed.
    unsafe {
        let k = g_key_file_new();
        for (g, key, v) in entries {
            let gc = CString::new(*g).unwrap();
            let kc = CString::new(*key).unwrap();
            match v {
                Value::Str(s) => {
                    let sc = CString::new(*s).unwrap();
                    g_key_file_set_string(k, gc.as_ptr(), kc.as_ptr(), sc.as_ptr());
                }
                Value::List(l) => {
                    let cs: Vec<CString> = l.iter().map(|s| CString::new(s.as_str()).unwrap()).collect();
                    let ps: Vec<*const c_char> = cs.iter().map(|c| c.as_ptr()).collect();
                    g_key_file_set_string_list(k, gc.as_ptr(), kc.as_ptr(), ps.as_ptr(), ps.len());
                }
            }
        }
        let mut e = ptr::null_mut();
        let d = take(g_key_file_to_data(k, ptr::null_mut(), &mut e));
        failed(&mut e);
        g_key_file_free(k);
        d.unwrap_or_default()
    }
}

/// `G_SHELL_ERROR_EMPTY_STRING`: `g_shell_parse_argv` found no words.
pub const SHELL_ERROR_EMPTY_STRING: c_int = 1;

/// `g_shell_parse_argv`: the words (as bytes), or the `GShellError` code.
/// `line` must not contain NUL.
pub fn shell_parse_argv(line: &[u8]) -> Result<Vec<Vec<u8>>, c_int> {
    init();
    let c = CString::new(line).expect("no NUL");
    // SAFETY: valid pointers for the call; the result is freed here.
    unsafe {
        let mut argc = 0;
        let mut argv = ptr::null_mut();
        let mut e: *mut GError = ptr::null_mut();
        if g_shell_parse_argv(c.as_ptr(), &mut argc, &mut argv, &mut e) == 0 {
            let code = if e.is_null() { -1 } else { (*e).code };
            failed(&mut e);
            return Err(code);
        }
        let mut out = Vec::new();
        for i in 0..argc as usize {
            out.push(CStr::from_ptr(*argv.add(i)).to_bytes().to_vec());
        }
        g_strfreev(argv);
        Ok(out)
    }
}

/// `g_shell_quote` (what xdg-desktop-portal quotes the words of an `Exec`
/// line with). `s` must not contain NUL.
pub fn shell_quote(s: &str) -> String {
    let c = CString::new(s).expect("no NUL");
    // SAFETY: a valid C string; the result is freed by `take`.
    unsafe { take(g_shell_quote(c.as_ptr())).expect("g_shell_quote") }
}

/// `g_unichar_isgraph`.
pub fn unichar_isgraph(c: u32) -> bool {
    // SAFETY: a plain function of an integer.
    unsafe { g_unichar_isgraph(c) != 0 }
}

/// `g_variant_type_string_is_valid` and `g_variant_type_is_definite`.
pub fn variant_type_is_definite(t: &str) -> bool {
    let Ok(c) = CString::new(t) else { return false };
    // SAFETY: a valid C string; a valid type string is a GVariantType.
    unsafe { g_variant_type_string_is_valid(c.as_ptr()) != 0 && g_variant_type_is_definite(c.as_ptr()) != 0 }
}

/// A value of the definite type `t` from untrusted `data`: `None` if it is
/// not in normal form (`g_variant_is_normal_form`), else whether `data` is
/// also what GLib's serialiser writes for the value (`rebuild`: GLib calls
/// a few other byte strings normal too, such as an empty tuple whose
/// framing offset is missing), and `g_variant_print(v, TRUE)`.
///
/// The children of a value that is not in normal form are never read. Its
/// type may be 129 levels deep, the type scanner's limit, and GLib fails an
/// assertion on the child of such a value (`g_variant_get_child_value`,
/// GLib 2.90). It trusts a value once it has found it normal and leaves
/// that check out.
pub fn variant_normal_print(t: &str, data: &[u8]) -> Option<(bool, String)> {
    let c = CString::new(t).expect("no NUL");
    // GLib wants the data aligned for the type (8 bytes at most)
    let mut aligned = vec![0u64; data.len().div_ceil(8)];
    // SAFETY: the u64 buffer holds at least data.len() bytes.
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), aligned.as_mut_ptr() as *mut u8, data.len()) };
    // SAFETY: `c` is a definite type string (checked by the caller), the
    // data outlives the variant, which is freed before returning.
    unsafe {
        let v = g_variant_ref_sink(g_variant_new_from_data(
            c.as_ptr(),
            aligned.as_ptr() as *const c_void,
            data.len(),
            0,
            ptr::null(),
            ptr::null_mut(),
        ));
        if g_variant_is_normal_form(v) == 0 {
            g_variant_unref(v);
            return None;
        }
        let n = rebuild(v);
        let size = g_variant_get_size(n);
        let p = g_variant_get_data(n) as *const u8;
        let canonical = size == data.len() && (size == 0 || std::slice::from_raw_parts(p, size) == data);
        g_variant_unref(n);
        let printed = take(g_variant_print(v, 1)).unwrap_or_default();
        g_variant_unref(v);
        Some((canonical, printed))
    }
}

/// The value `v` built again from its parts, so that GLib serialises it
/// afresh (`g_variant_get_normal_form` returns a value GLib calls normal
/// as it is). Returns a full reference.
///
/// SAFETY: `v` is a valid GVariant that GLib has found in normal form.
unsafe fn rebuild(v: *mut c_void) -> *mut c_void {
    // containers only: GLib aborts on the children of a basic value
    let kids = |v: *mut c_void| -> Vec<*mut c_void> {
        (0..g_variant_n_children(v))
            .map(|i| {
                let c = g_variant_get_child_value(v, i);
                let r = rebuild(c);
                g_variant_unref(c);
                r
            })
            .collect()
    };
    let out = match g_variant_classify(v) as u8 {
        b'v' => {
            let c = g_variant_get_variant(v);
            let r = rebuild(c);
            g_variant_unref(c);
            let out = g_variant_new_variant(r);
            g_variant_unref(r);
            out
        }
        b'm' => {
            let k = kids(v);
            let out = match k.first() {
                Some(&c) => g_variant_new_maybe(ptr::null(), c),
                None => g_variant_new_maybe(g_variant_type_element(g_variant_get_type(v)), ptr::null_mut()),
            };
            k.into_iter().for_each(|c| g_variant_unref(c));
            out
        }
        b'a' => {
            let k = kids(v);
            let out = g_variant_new_array(g_variant_type_element(g_variant_get_type(v)), k.as_ptr(), k.len());
            k.into_iter().for_each(|c| g_variant_unref(c));
            out
        }
        b'(' => {
            let k = kids(v);
            let out = g_variant_new_tuple(k.as_ptr(), k.len());
            k.into_iter().for_each(|c| g_variant_unref(c));
            out
        }
        b'{' => {
            let k = kids(v);
            let out = g_variant_new_dict_entry(k[0], k[1]);
            k.into_iter().for_each(|c| g_variant_unref(c));
            out
        }
        // a basic value's data is its only serialisation
        _ => return g_variant_ref(v),
    };
    // the new container is floating: take that reference
    g_variant_ref_sink(out)
}
