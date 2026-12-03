//! The suite library's opt-level guard (#2337), shared by `build.rs` and the
//! library's unit tests.

/// Whether rustc shares generic instantiations across crates at this
/// `OPT_LEVEL` (`share-generics`: 0, 1, `s` and `z`). A crate built so exports
/// its instantiations of every upstream generic, and the suite's dylib
/// re-exports them all: 535,485 symbols on Linux, against a Windows DLL's cap
/// of 65,535 (LNK1189, #2330).
pub fn shares_generics(opt_level: &str) -> bool {
    matches!(opt_level, "0" | "1" | "s" | "z")
}

/// Why a build of the suite library at `opt_level` must stop, and how to fix
/// it; `None` when it may go on.
pub fn refusal(opt_level: &str) -> Option<String> {
    shares_generics(opt_level).then(|| {
        format!(
            "docxy-suite is being built at opt-level {opt_level}, where rustc shares generic \
             instantiations: the suite's dylib would export far more than the 65,535 symbols \
             a Windows DLL may (LNK1189, #2330, #2337). Every workspace that builds docxy_suite \
             needs, in its root Cargo.toml, `[profile.dev] opt-level = 2` and \
             `[profile.dev.package.\"*\"] opt-level = 2`, with no per-package entry below 2 \
             (Cargo reads profiles from the root workspace only). This checks the suite crate's \
             own level only; scripts/check-dylib-exports.py checks what the others export."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_that_share_generics_are_refused_naming_the_fix() {
        for level in ["0", "1", "s", "z"] {
            assert!(shares_generics(level), "{level}");
            let why = refusal(level).expect("a refusal");
            assert!(why.contains(&format!("opt-level {level}")), "{why}");
            assert!(
                why.contains("[profile.dev.package.\"*\"] opt-level = 2"),
                "{why}"
            );
            assert!(why.contains("check-dylib-exports"), "{why}");
        }
        for level in ["2", "3"] {
            assert!(!shares_generics(level), "{level}");
            assert_eq!(refusal(level), None);
        }
    }
}
