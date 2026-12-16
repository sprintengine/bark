//! Runs a cleanup tagger model directory on transcripts, for comparing the
//! Rust runtime with `training/cleanup-tagger/runtime.py` and for timing it.
//!
//!     cargo run --release -p bark-core --features tagger --example cleanup_tagger -- \
//!         <model dir> [--threads N] [--latency | --probabilities]
//!
//! It reads one JSON object with a `text` field per line from standard input.
//! Without `--latency` it writes one JSON object per line with the cleaned
//! `text` and the `removed` words. With `--latency` it joins the words of
//! every input and times whole transcripts of 10, 100 and 400 words, model
//! and decoder together. With `--probabilities` it writes each word's three
//! probability lists instead of the text, to compare with Python's.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

use bark_core::tagger::{self, OnnxTagger, TaggerOptions, WordTagger};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut directory: Option<PathBuf> = None;
    let mut options = TaggerOptions::default();
    let mut latency = false;
    let mut probabilities = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--threads" => {
                options.threads = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .expect("--threads needs a number");
            }
            "--latency" => latency = true,
            "--probabilities" => probabilities = true,
            _ => directory = Some(PathBuf::from(arg)),
        }
    }
    let directory = directory.expect("usage: cleanup_tagger <model dir> [--threads N] [--latency]");
    let started = Instant::now();
    let tagger = OnnxTagger::load(&directory, options).unwrap_or_else(|err| {
        eprintln!("The model could not be loaded: {err}");
        std::process::exit(1);
    });
    eprintln!(
        "Loaded model {} in {} ms",
        tagger.model_id(),
        started.elapsed().as_millis()
    );
    let texts: Vec<String> = std::io::stdin()
        .lock()
        .lines()
        .map(|line| line.expect("standard input could not be read"))
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let value: serde_json::Value = serde_json::from_str(&line).expect("a line is not JSON");
            value["text"]
                .as_str()
                .expect("a line has no text")
                .to_string()
        })
        .collect();

    if latency {
        let words: Vec<String> = texts
            .iter()
            .flat_map(|t| {
                tagger::words_of(t)
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect();
        for n in [10, 100, 400] {
            if words.len() < n {
                eprintln!("Only {} words were given; {n} needs more", words.len());
                continue;
            }
            let text = words[..n].join(" ");
            let _ = tagger::clean(&tagger, &text);
            let mut times: Vec<f64> = (0..50)
                .map(|_| {
                    let started = Instant::now();
                    let _ = tagger::clean(&tagger, &text);
                    started.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            times.sort_by(f64::total_cmp);
            println!(
                "{n} words: p50 {:.1} ms, p90 {:.1} ms",
                times[times.len() / 2],
                times[times.len() * 9 / 10]
            );
        }
        return;
    }

    let mut out = std::io::stdout().lock();
    for text in texts {
        if probabilities {
            let words = tagger::words_of(&text);
            let answer = match tagger.probabilities(&words) {
                Ok(rows) => serde_json::json!(rows
                    .iter()
                    .map(|p| serde_json::json!([p.action, p.punctuation, p.case]))
                    .collect::<Vec<_>>()),
                Err(err) => serde_json::json!({ "error": err.to_string() }),
            };
            writeln!(out, "{answer}").expect("standard output could not be written");
            continue;
        }
        let answer = match tagger::clean(&tagger, &text) {
            Ok(cleaned) => serde_json::json!({ "text": cleaned.text, "removed": cleaned.removed }),
            Err(err) => serde_json::json!({ "error": err.to_string() }),
        };
        writeln!(out, "{answer}").expect("standard output could not be written");
    }
}
