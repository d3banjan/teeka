//! `teeka reanchor`: re-anchor a stream of cases, one JSON object per line.
//!
//! Input line (field names follow teeka-bench's `spans.jsonl`):
//!
//! ```text
//! {"quote": "...", "prefix": "...", "suffix": "...",
//!  "src_start": 10, "src_end": 25, "copies": 1, "text": "the new snapshot"}
//! ```
//!
//! Output line, in the same order, flushed after each case:
//!
//! ```text
//! {"start": 12, "end": 27, "status": "moved", "via": "quote"}
//! ```
//!
//! `start` and `end` are null when the span is orphaned. Offsets are code points.
//! `copies` (how many separate copies of the quote the source held) is optional.

use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use teeka_core::anchor::{
    Options, Status, TextAnchor, TextPositionSelector, TextQuoteSelector, Via, reanchor,
};

#[derive(Deserialize)]
struct Case {
    quote: String,
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    suffix: String,
    src_start: usize,
    src_end: usize,
    /// Copies of the quote in the source snapshot, if the caller knows it.
    #[serde(default)]
    copies: Option<usize>,
    text: String,
}

#[derive(Serialize)]
struct Answer {
    start: Option<usize>,
    end: Option<usize>,
    status: Status,
    via: Via,
}

fn run() -> Result<(), String> {
    let opts = Options::default();
    let mut out = io::stdout().lock();
    for (n, line) in io::stdin().lock().lines().enumerate() {
        let line = line.map_err(|e| format!("reading stdin: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let c: Case = serde_json::from_str(&line).map_err(|e| format!("line {}: {e}", n + 1))?;
        let a = TextAnchor {
            source: String::new(),
            quote: TextQuoteSelector {
                exact: c.quote,
                prefix: c.prefix,
                suffix: c.suffix,
            },
            position: TextPositionSelector {
                start: c.src_start,
                end: c.src_end,
            },
            copies: c.copies,
        };
        let r = reanchor(&a, &c.text, &opts);
        let ans = Answer {
            start: r.span.as_ref().map(|s| s.start),
            end: r.span.as_ref().map(|s| s.end),
            status: r.status,
            via: r.via,
        };
        let json = serde_json::to_string(&ans).map_err(|e| e.to_string())?;
        writeln!(out, "{json}")
            .and_then(|_| out.flush())
            .map_err(|e| format!("writing stdout: {e}"))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args != ["reanchor"] {
        eprintln!("usage: teeka reanchor < cases.jsonl > answers.jsonl");
        return ExitCode::from(2);
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("teeka: {e}");
            ExitCode::FAILURE
        }
    }
}
