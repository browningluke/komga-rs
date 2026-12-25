//! Custom functions and collations for SQLite. Ports `SqliteUdfDataSource` and `Collators`.
use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::{Collator, CollatorBorrowed};
use komga_core::language::strip_accents;
use libsqlite3_sys as ffi;
use regex::{Regex, RegexBuilder};
use std::cmp::Ordering;
use std::ffi::{c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::LazyLock;

fn collator(strength: Strength) -> CollatorBorrowed<'static> {
    let mut options = CollatorOptions::default();
    options.strength = Some(strength);
    Collator::try_new(Default::default(), options).expect("root collation is built in")
}

static COLLATOR_1: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| collator(Strength::Primary));
static COLLATOR_3: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| collator(Strength::Tertiary));

/// Used for matching.
pub fn compare_unicode_1(a: &str, b: &str) -> Ordering {
    COLLATOR_1.compare(a, b)
}

/// Used for sorting.
pub fn compare_unicode_3(a: &str, b: &str) -> Ordering {
    COLLATOR_3.compare(a, b)
}

/// # Safety
/// `value` must be a valid value passed by SQLite to a function.
unsafe fn text<'a>(value: *mut ffi::sqlite3_value) -> Option<&'a str> {
    unsafe {
        let ptr = ffi::sqlite3_value_text(value);
        if ptr.is_null() {
            return None;
        }
        let len = ffi::sqlite3_value_bytes(value) as usize;
        std::str::from_utf8(std::slice::from_raw_parts(ptr, len)).ok()
    }
}

unsafe fn error(ctx: *mut ffi::sqlite3_context, message: &str) {
    unsafe { ffi::sqlite3_result_error(ctx, message.as_ptr() as *const c_char, message.len() as c_int) }
}

unsafe extern "C" fn udf_strip_accents(ctx: *mut ffi::sqlite3_context, _: c_int, argv: *mut *mut ffi::sqlite3_value) {
    unsafe {
        match text(*argv) {
            None => error(ctx, "Argument must not be null"),
            Some(s) => {
                let r = strip_accents(s);
                ffi::sqlite3_result_text(
                    ctx,
                    r.as_ptr() as *const c_char,
                    r.len() as c_int,
                    ffi::SQLITE_TRANSIENT(),
                );
            }
        }
    }
}

unsafe extern "C" fn drop_regex(p: *mut c_void) {
    drop(unsafe { Box::from_raw(p as *mut Regex) });
}

/// `text REGEXP pattern` calls `REGEXP(pattern, text)`.
unsafe extern "C" fn udf_regexp(ctx: *mut ffi::sqlite3_context, _: c_int, argv: *mut *mut ffi::sqlite3_value) {
    unsafe {
        let value = text(*argv.add(1)).unwrap_or("");
        // the compiled pattern is kept by SQLite for the duration of the statement
        let cached = ffi::sqlite3_get_auxdata(ctx, 0) as *const Regex;
        if !cached.is_null() {
            return ffi::sqlite3_result_int(ctx, (*cached).is_match(value) as c_int);
        }
        match RegexBuilder::new(text(*argv).unwrap_or(""))
            .case_insensitive(true)
            .build()
        {
            Err(e) => error(ctx, &e.to_string()),
            Ok(re) => {
                ffi::sqlite3_result_int(ctx, re.is_match(value) as c_int);
                ffi::sqlite3_set_auxdata(ctx, 0, Box::into_raw(Box::new(re)) as *mut c_void, Some(drop_regex));
            }
        }
    }
}

/// # Safety
/// `db` must be an open connection, which is not used concurrently.
pub(crate) unsafe fn register(db: *mut ffi::sqlite3) -> Result<(), String> {
    type Func = unsafe extern "C" fn(*mut ffi::sqlite3_context, c_int, *mut *mut ffi::sqlite3_value);
    let functions: [(&std::ffi::CStr, c_int, Func); 2] =
        [(c"UDF_STRIP_ACCENTS", 1, udf_strip_accents), (c"REGEXP", 2, udf_regexp)];
    for (name, args, f) in functions {
        let flags = ffi::SQLITE_UTF8 | ffi::SQLITE_DETERMINISTIC;
        let rc = unsafe {
            ffi::sqlite3_create_function_v2(db, name.as_ptr(), args, flags, null_mut(), Some(f), None, None, None)
        };
        if rc != ffi::SQLITE_OK {
            return Err(format!("could not register {name:?}: error {rc}"));
        }
    }
    Ok(())
}
