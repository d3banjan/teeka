//! `teeka reanchor`: re-anchor a stream of cases, one JSON object per line.
//! `teeka import`: see [`teeka_cli::import`]; `teeka approve`,
//! `teeka deny`, `teeka write` and `teeka status`: see
//! [`teeka_cli::workspace`]; `teeka edit`: see [`teeka_cli::edit`];
//! `teeka show`: see [`teeka_cli::show`];
//! `teeka settings`: see [`teeka_cli::settings`].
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
//! `start` and `end` are null when the span is orphaned or ambiguous.
//! Offsets are code points. `copies` (how many separate copies of the quote
//! the source held) is optional.
//!
//! With history: a line `{"snapshot": "id", "text": "..."}` stores a
//! snapshot and gets no answer; a case then names `"history": ["id", ...]`,
//! the stored snapshots from the one the span was anchored in to the new
//! one, oldest first, in place of `text`. `{"clear": true}` forgets every
//! stored snapshot (no answer either).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::ExitCode;
use teeka_core::anchor::{
    Alignments, Options, Snapshot, Status, TextAnchor, TextPositionSelector, TextQuoteSelector,
    Via, reanchor, reanchor_history,
};
use teeka_store::Store;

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
    /// The new snapshot, unless `history` names it.
    #[serde(default)]
    text: Option<String>,
    /// Ids of stored snapshots, from the anchored one to the new one.
    #[serde(default)]
    history: Option<Vec<String>>,
}

/// A line that stores a snapshot for later cases' `history`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    snapshot: String,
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
    let mut snapshots: HashMap<String, Snapshot> = HashMap::new();
    let mut cache = Alignments::new();
    for (n, line) in io::stdin().lock().lines().enumerate() {
        let line = line.map_err(|e| format!("reading stdin: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let at = |e: String| format!("line {}: {e}", n + 1);
        let value: serde_json::Value =
            serde_json::from_str(&line).map_err(|e| at(e.to_string()))?;
        if value.get("snapshot").is_some() {
            let s: Stored = serde_json::from_value(value).map_err(|e| at(e.to_string()))?;
            snapshots.insert(s.snapshot.clone(), Snapshot::with_id(s.snapshot, s.text));
            continue;
        }
        if value.get("clear").is_some() {
            if value != serde_json::json!({"clear": true}) {
                return Err(at("a clear line is exactly {\"clear\": true}".into()));
            }
            snapshots.clear();
            cache.clear();
            continue;
        }
        let c: Case = serde_json::from_value(value).map_err(|e| at(e.to_string()))?;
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
        let r = match (c.history, c.text) {
            (Some(ids), None) => {
                let history = ids
                    .iter()
                    .map(|id| {
                        snapshots
                            .get(id)
                            .ok_or_else(|| at(format!("no stored snapshot {id:?}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if history.is_empty() {
                    return Err(at("history is empty".into()));
                }
                reanchor_history(&a, &history, &opts, &mut cache)
            }
            (None, Some(text)) => reanchor(&a, &text, &opts),
            _ => return Err(at("give either text or history".into())),
        };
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

const USAGE: &str = "usage:
  teeka reanchor < cases.jsonl > answers.jsonl
  teeka import plan SOURCE --into DIR
  teeka import apply ID
  teeka propose -m INTENT DIR
  teeka edit -m INTENT PATH
  teeka edit PROPOSAL PATH
  teeka show PROPOSAL [PATH]
  teeka check
  teeka approve PROPOSAL
  teeka deny PROPOSAL
  teeka write
  teeka status
  teeka settings show [KEY]
  teeka settings get KEY
  teeka settings set KEY VALUE -m WHY
  teeka settings unset KEY -m WHY
  teeka settings history KEY
  teeka tune (not implemented yet)";

/// `teeka import ...`, run in the current directory as the workspace.
fn import(args: &[&str]) -> Result<(), String> {
    use teeka_cli::import;
    let workspace = Path::new(".");
    match args {
        ["plan", source, "--into", into] => {
            let plan = import::plan(workspace, Path::new(source), Path::new(into))?;
            let count = |a| plan.rows.iter().filter(|r| r.action == a).count();
            let commit = plan.source.commit.as_deref().unwrap_or("-");
            println!(
                "{}: {} copy, {} cite, {} review (source {}, {} files modified)",
                plan.id,
                count(import::Action::Copy),
                count(import::Action::Cite),
                count(import::Action::Review),
                &commit[..commit.len().min(7)],
                plan.source.modified.len(),
            );
            println!(
                "wrote .teeka/imports/{}.tsv; settle the review rows, then apply",
                plan.id
            );
        }
        ["apply", id] => {
            let id = id
                .strip_prefix('i')
                .and_then(|n| n.parse().ok())
                .map(import::ImportId)
                .ok_or_else(|| format!("not an import id: {id}"))?;
            let plan = import::read_plan(workspace, id)?;
            let done = import::apply(workspace, &plan)?;
            println!(
                "opened {} \"{}\": {} files and SOURCE.md",
                done.proposal,
                Store::open(workspace)
                    .and_then(|s| s.proposal(done.proposal))
                    .map(|p| p.intent)
                    .unwrap_or_default(),
                done.copied
            );
            println!(
                "next: teeka approve {}; then run marking when ready",
                done.proposal
            );
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

/// `teeka propose -m INTENT DIR`, in the current directory as the
/// workspace. `-m` may come before or after DIR.
fn propose(intent: &str, from: &str) -> Result<(), String> {
    let done = teeka_cli::propose::propose(Path::new("."), intent, Path::new(from))?;
    println!(
        "opened {} \"{}\": {} new, {} changed",
        done.proposal,
        one_line(intent),
        done.added.len(),
        done.changed.len()
    );
    println!(
        "next: teeka approve {} or teeka deny {}",
        done.proposal, done.proposal
    );
    Ok(())
}

/// `teeka edit`: open `path` in the person's editor and stage what they
/// save, on a new proposal with `intent` or on open proposal `to`.
fn edit(target: teeka_cli::edit::Target, path: &str) -> Result<(), String> {
    use teeka_cli::edit::{Outcome, Target};
    let done = teeka_cli::edit::edit(Path::new("."), target, path, teeka_cli::edit::system_editor)?;
    let (what, p) = match (done.outcome, done.proposal) {
        (Outcome::Unchanged, _) => {
            println!("{}: no change; nothing proposed", one_line(&done.path));
            return Ok(());
        }
        (Outcome::Changed, Some(p)) => ("changed", p),
        (Outcome::Added, Some(p)) => ("new", p),
        (_, None) => unreachable!("a staged edit names its proposal"),
    };
    let path = one_line(&done.path);
    match target {
        Target::New(intent) => println!("opened {p} \"{}\": {path} {what}", one_line(intent)),
        Target::Open(_) => println!("added to {p}: {path} {what}"),
    }
    println!("next: teeka show {p}, then teeka approve {p} or teeka deny {p}");
    Ok(())
}

/// `teeka show P [PATH]`: the intent, the files with what happens to
/// each, then each diff. A file approving would be refused for goes to
/// stderr.
fn show(p: &str, only: Option<&str>) -> Result<(), String> {
    use teeka_cli::show::Kind;
    let p = proposal_id(p)?;
    let shown = teeka_cli::show::show(Path::new("."), p, only)?;
    for path in &shown.approved_since {
        eprintln!(
            "teeka: {} was approved by another proposal since {p} was opened; \
             approving {p} will be refused",
            one_line(path)
        );
    }
    println!("{p}: {}", one_line(&shown.intent));
    for f in &shown.files {
        let kind = match f.kind {
            Kind::Added => "new",
            Kind::Changed => "changed",
        };
        println!("{}\t{kind}", one_line(&f.path));
    }
    println!();
    for f in &shown.files {
        print!("{}", f.diff);
    }
    Ok(())
}

/// `teeka check`: one line per problem on stdout; exits 1 if any
/// citation is broken (a warning alone does not fail), 2 if it could not
/// run.
fn check() -> ExitCode {
    match teeka_cli::check::check(Path::new(".")) {
        Err(e) => {
            eprintln!("teeka: {}", safe_lines(&e));
            ExitCode::from(2)
        }
        Ok(report) => {
            for f in &report.findings {
                let detail = if f.detail.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", f.detail)
                };
                let warning = if f.problem.breaks() { "" } else { "warning: " };
                println!(
                    "{}:{}: {warning}{}: {}{detail}",
                    f.note,
                    f.line,
                    f.problem.name(),
                    f.reference
                );
            }
            for s in &report.unchecked {
                eprintln!(
                    "teeka: source {s} could not be read; references into it were not checked"
                );
            }
            if report.findings.iter().any(|f| f.problem.breaks()) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
    }
}

/// `p<n>` as a proposal id.
fn proposal_id(p: &str) -> Result<teeka_store::ProposalId, String> {
    p.strip_prefix('p')
        .and_then(|n| n.parse().ok())
        .map(teeka_store::ProposalId)
        .ok_or_else(|| format!("not a proposal id: {p}"))
}

/// `teeka approve P`, in the current directory as the workspace.
fn approve(p: &str) -> Result<(), String> {
    let id = proposal_id(p)?;
    let written = teeka_cli::workspace::approve(Path::new("."), id)?;
    println!("approved {id}; wrote {} files, read-only", written.len());
    Ok(())
}

/// `teeka deny P`: close a proposal without approving it.
fn deny(p: &str) -> Result<(), String> {
    let id = proposal_id(p)?;
    teeka_cli::workspace::deny(Path::new("."), id)?;
    println!("denied {id}");
    Ok(())
}

/// `teeka write`: write approved files not on disk yet.
fn write() -> Result<(), String> {
    let written = teeka_cli::workspace::write(Path::new("."))?;
    println!("wrote {} files, read-only", written.len());
    Ok(())
}

/// `teeka status`: open proposals, then files not as approved.
fn status() -> Result<(), String> {
    use teeka_cli::workspace::FileState;
    let s = teeka_cli::workspace::status(Path::new("."))?;
    for (p, intent) in &s.proposals {
        println!("{p}\topen\t{}", one_line(intent));
    }
    for (path, state) in &s.files {
        let state = match state {
            FileState::Clean => "clean",
            FileState::Unbaked => "unwritten",
            FileState::External => "changed outside teeka",
            FileState::Missing => "missing",
        };
        println!("{}\t{state}", one_line(path));
    }
    Ok(())
}

/// Split `-m WHY`, wherever it stands, from a command's other arguments,
/// which must number `N`. `None` for the reason when there is no `-m`.
fn with_reason<'a, const N: usize>(
    args: &[&'a str],
) -> Result<([&'a str; N], Option<&'a str>), String> {
    let mut rest = Vec::new();
    let mut why = None;
    let mut args = args.iter();
    while let Some(&a) = args.next() {
        if a == "-m" {
            let reason = args.next().ok_or("-m needs a reason after it")?;
            if why.replace(*reason).is_some() {
                return Err("give -m once".into());
            }
        } else {
            rest.push(a);
        }
    }
    let rest: [&str; N] = rest.try_into().map_err(|_| USAGE.to_string())?;
    Ok((rest, why))
}

/// `s` as it is, line breaks and tabs included, with every other
/// character that could act on the terminal or print as nothing written
/// as `\u{..}`: for errors, which name paths and may span lines.
fn safe_lines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c != '\n' && c != '\t' && teeka_cli::show::hidden(c) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// `s` on one line, safe to print: tabs and line breaks are written as
/// `\t`, `\n` and `\r`, and the other characters
/// [`teeka_cli::show::hidden`] names as `\u{..}`, so text from the
/// settings log can't act on the terminal, reorder what it shows or hide.
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            // Controls, separators, bidi and invisible characters.
            c if teeka_cli::show::hidden(c) => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out
}

/// `teeka settings ...`, in the current directory as the workspace.
fn settings(args: &[&str]) -> Result<(), String> {
    use teeka_cli::settings::{read, record};
    use teeka_settings::{Change, KEYS, Layer, Source, resolve};
    let workspace = Path::new(".");
    // Lines a newer teeka wrote, or for a key since removed, are kept in
    // the file but not used; say so once per run.
    for note in read(workspace)?.skipped() {
        eprintln!("teeka: {}", one_line(note));
    }
    let user = |key, value, why| Change {
        key,
        layer: Layer::User,
        value,
        by: "teeka settings",
        why,
        evidence: None,
    };
    let fmt = |v: Option<f64>| v.map_or("-".to_string(), |v| v.to_string());
    match args {
        ["show", rest @ ..] if rest.len() <= 1 => {
            let log = read(workspace)?;
            let names: Vec<&str> = match rest {
                [name] => vec![name],
                _ => KEYS.iter().map(|k| k.name).collect(),
            };
            for name in names {
                let r = resolve(&log, name, None)?;
                for note in &r.ignored {
                    eprintln!("teeka: {note}");
                }
                let source = match r.source {
                    Source::Default => "default",
                    Source::Tuned => "tuned",
                    Source::User => "user",
                    Source::Flag => "flag",
                };
                let mut under = Vec::new();
                if r.source == Source::User {
                    under.extend(r.tuned.map(|t| format!("tuned {t}")));
                }
                if r.source != Source::Default {
                    under.push(format!("default {}", r.key.default));
                }
                let under: String = under.iter().map(|u| format!("; {u}")).collect();
                println!("{name} = {} ({source}{under})", r.value);
                println!("  {}", r.key.help);
            }
        }
        ["get", name] => {
            let r = resolve(&read(workspace)?, name, None)?;
            for note in &r.ignored {
                eprintln!("teeka: {note}");
            }
            println!("{}", r.value);
        }
        ["set", rest @ ..] => {
            let ([name, value], why) = with_reason(rest)?;
            let why = why.ok_or_else(|| format!("{name}: a change needs a reason (-m WHY)"))?;
            let value: f64 = value
                .parse()
                .map_err(|_| format!("{name}: not a number: {value}"))?;
            record(workspace, user(name, Some(value), why))?;
        }
        ["unset", rest @ ..] => {
            let ([name], why) = with_reason(rest)?;
            let why = why.ok_or_else(|| format!("{name}: a change needs a reason (-m WHY)"))?;
            record(workspace, user(name, None, why))?;
        }
        ["history", name] => {
            let log = read(workspace)?;
            // Refuses a name teeka doesn't know, rather than print nothing.
            resolve(&log, name, None)?;
            for e in log.history(name) {
                let evidence = e.evidence.as_deref().map(|e| format!("\t{}", one_line(e)));
                let layer = match e.layer {
                    Layer::Tuned => "tuned",
                    Layer::User => "user",
                };
                println!(
                    "{}\t{layer}\t{} -> {}\t{}\t{}{}",
                    one_line(&e.at),
                    fmt(e.was),
                    fmt(e.value),
                    one_line(&e.by),
                    one_line(&e.why),
                    evidence.unwrap_or_default()
                );
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["reanchor"] => run(),
        ["import", rest @ ..] => import(rest),
        ["propose", "-m", intent, from] | ["propose", from, "-m", intent] => propose(intent, from),
        ["edit", "-m", intent, path] | ["edit", path, "-m", intent] => {
            edit(teeka_cli::edit::Target::New(intent), path)
        }
        ["edit", p, path] if !p.starts_with('-') && !path.starts_with('-') => {
            proposal_id(p).and_then(|p| edit(teeka_cli::edit::Target::Open(p), path))
        }
        ["show", p] => show(p, None),
        ["show", p, path] => show(p, Some(path)),
        ["check"] => return check(),
        ["approve", p] => approve(p),
        ["deny", p] => deny(p),
        ["write"] => write(),
        ["status"] => status(),
        ["settings", rest @ ..] => settings(rest),
        // Scaffolding: #13 refits tuned settings from logged cases here.
        ["tune"] => Err("teeka tune is not implemented yet (d3banjan/teeka#13)".into()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("teeka: {}", safe_lines(&e));
            ExitCode::FAILURE
        }
    }
}
