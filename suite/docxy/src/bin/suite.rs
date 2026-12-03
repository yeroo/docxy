//! The public docxy suite: the suite (`docxy_suite`, rooted at src/main.rs)
//! with no extensions but its PDF engine (#2337), which the suite's library
//! never links itself.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    docxy_suite::run(docxy_suite::ext::Extensions {
        pdf: Some(docxy_pdf_engine::engine()),
        ..Default::default()
    });
}
