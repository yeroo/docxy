//! The fixture's settings (#2328, the optional symbols
//! `projcore::plugin_abi` documents): one field of each kind, so the suite's
//! drawing, saving and applying are covered end to end without any real
//! plugin.
//!
//! - `verbose` (checkbox, off), `mode` (choice `fast`/`thorough`, `fast`),
//!   `prefix` (text, empty) in "General"; `level` (number 0 to 10, 3) in
//!   "Limits".
//! - `yppx_settings_apply` keeps the values it was given, and the Fixture
//!   group's launcher (`fixture.font`) adds them to its status when they are
//!   not the defaults. A `prefix` of `fail` is refused, with a message.

use crate::{INTERNAL_ERROR, OK, YppxBuf, bytes, fail, give};
use std::sync::Mutex;

const SCHEMA: &str = r#"{"label":"Fixture Plugin","sections":[
{"title":"General","fields":[
 {"id":"verbose","label":"Verbose log","kind":"checkbox","default":false},
 {"id":"mode","label":"Mode","kind":"choice","default":"fast",
  "choices":[{"id":"fast","label":"Fast"},{"id":"thorough","label":"Thorough"}]},
 {"id":"prefix","label":"Name prefix","kind":"text","default":""}]},
{"title":"Limits","fields":[
 {"id":"level","label":"Level","kind":"number","default":3,"min":0,"max":10,"step":1}]}]}"#;

/// The values the host applies when nothing is saved, as it writes them.
pub(crate) const DEFAULTS: &str = r#"{"verbose":false,"mode":"fast","prefix":"","level":3}"#;

/// The last values applied, as the host sent them; empty before the first.
static APPLIED: Mutex<String> = Mutex::new(String::new());

/// The last values applied when they are not [`DEFAULTS`].
pub(crate) fn changed() -> Option<String> {
    let applied = APPLIED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    (!applied.is_empty() && applied != DEFAULTS).then_some(applied)
}

/// # Safety
/// `out` is a valid buffer pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn yppx_settings_schema(out: *mut YppxBuf) -> i32 {
    // SAFETY: the ABI's contract.
    unsafe { give(out, SCHEMA.as_bytes().to_vec()) };
    OK
}

/// # Safety
/// `values` points at `len` readable bytes, or `len` is 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn yppx_settings_apply(values: *const u8, len: usize) -> i32 {
    // SAFETY: the ABI's contract.
    let text = String::from_utf8_lossy(unsafe { bytes(values, len) }).into_owned();
    if text.contains(r#""prefix":"fail""#) {
        return fail(INTERNAL_ERROR, "the prefix 'fail' is refused");
    }
    *APPLIED.lock().unwrap_or_else(|e| e.into_inner()) = text;
    OK
}
