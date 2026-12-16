//! Runs the desktop app's deterministic cleanup (`transcript_cleanup::tidy`)
//! over transcripts, one per line on stdin, so that eval.py can compare the
//! tagger with the rules that ship. The module is compiled straight from the
//! app's source, so the baseline is always the current rules.
//!
//!     rustc --edition 2021 -O -o tidy rules/tidy.rs
//!     ./tidy < transcripts.txt
//!
//! Each output line is the cleaned text with backslashes and line breaks
//! escaped as \\ and \n.

#[allow(dead_code)]
#[path = "../../../src-tauri/src/transcript_cleanup.rs"]
mod transcript_cleanup;

use std::io::{self, BufRead, Write};

fn main() {
    let stdin = io::stdin();
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in stdin.lock().lines() {
        let line = line.expect("stdin is not UTF-8");
        let cleaned = transcript_cleanup::tidy(&line, "en", &[]);
        let escaped = cleaned.replace('\\', "\\\\").replace('\n', "\\n");
        writeln!(out, "{escaped}").expect("cannot write to stdout");
    }
}
