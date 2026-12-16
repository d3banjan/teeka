//! `teeka reanchor`: re-anchor a stream of cases, one JSON object per line.
//! `teeka import`: see [`teeka_cli::import`]; `teeka approve`,
//! `teeka deny`, `teeka write` and `teeka status`: see
//! [`teeka_cli::workspace`]; `teeka edit`: see [`teeka_cli::edit`];
//! `teeka show`: see [`teeka_cli::show`]; `teeka install`: see
//! [`teeka_cli::install`];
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
use serde_json::json;
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::ExitCode;
use teeka_cli::error::Error;
use teeka_cli::workspace::{Start, count_files};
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

fn run() -> Result<(), Error> {
    let opts = Options::default();
    let mut out = io::stdout().lock();
    let mut snapshots: HashMap<String, Snapshot> = HashMap::new();
    let mut cache = Alignments::new();
    for (n, line) in io::stdin().lock().lines().enumerate() {
        let line = line.map_err(|e| format!("reading stdin: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let at = |e: String| Error::usage(format!("line {}: {e}", n + 1));
        let value: serde_json::Value =
            serde_json::from_str(&line).map_err(|e| at(json_error(&e)))?;
        if value.get("snapshot").is_some() {
            let s: Stored = serde_json::from_value(value).map_err(|e| at(json_error(&e)))?;
            cache.forget(&s.snapshot);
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
        let c: Case = serde_json::from_value(value).map_err(|e| {
            at(format!(
                "{}; a case holds quote, src_start, src_end, and text or history \
                 (prefix, suffix and copies optional)",
                json_error(&e)
            ))
        })?;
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

/// What is wrong with a line that is not the JSON it should be, without
/// serde's own position (`at line 1 column 15`), which counts within the
/// line, not the stream.
fn json_error(e: &serde_json::Error) -> String {
    let position = format!(" at line {} column {}", e.line(), e.column());
    let what = match e.classify() {
        serde_json::error::Category::Data => e.to_string(),
        _ => "not valid JSON".to_string(),
    };
    what.strip_suffix(&position).unwrap_or(&what).to_string()
}

const USAGE: &str = "usage:
  teeka reanchor < cases.jsonl > answers.jsonl
  teeka import plan SOURCE --into DIR
  teeka import apply ID
  teeka propose -m INTENT DIR
  teeka edit -m INTENT PATH
  teeka edit PROPOSAL PATH
  teeka show PROPOSAL [PATH] [--json]
  teeka check [--json]
  teeka flag PATH#Lx[-Ly] -m COMMENT [--cite REF]... [--by NAME] [--blocker]
  teeka flag dismiss FLAG -m REASON [--by NAME]
  teeka flags [PATH] [--json]
  teeka approve PROPOSAL
  teeka deny PROPOSAL
  teeka write
  teeka status [--json]
  teeka settings show [KEY]
  teeka settings get KEY
  teeka settings set KEY VALUE -m WHY
  teeka settings unset KEY -m WHY
  teeka settings history KEY
  teeka install --project [--agents-md]
  teeka install --user
  teeka tune (not implemented yet)
  teeka --help
  teeka --version";

/// `teeka import ...`, run in the current directory as the workspace.
fn import(args: &[&str]) -> Result<(), Error> {
    use teeka_cli::import;
    let workspace = Path::new(".");
    match args {
        ["plan", source, "--into", into] => {
            here(Start::Allowed)?;
            let plan = import::plan(workspace, Path::new(source), Path::new(into))?;
            let count = |a| plan.rows.iter().filter(|r| r.action == a).count();
            let commit = plan.source.commit.as_deref().unwrap_or("-");
            println!(
                "{}: {} copy, {} cite, {} review (source {}, {} modified)",
                plan.id,
                count(import::Action::Copy),
                count(import::Action::Cite),
                count(import::Action::Review),
                &commit[..commit.len().min(7)],
                count_files(plan.source.modified.len()),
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
                .ok_or_else(|| Error::usage(format!("not an import id: {id}")))?;
            here(Start::Refused)?;
            let plan = import::read_plan(workspace, id)?;
            let done = import::apply(workspace, &plan)?;
            println!(
                "opened {} \"{}\": {} and SOURCE.md",
                done.proposal,
                Store::open(workspace)
                    .and_then(|s| s.proposal(done.proposal))
                    .map(|p| p.intent)
                    .unwrap_or_default(),
                count_files(done.copied)
            );
            let p = done.proposal;
            println!("next: teeka show {p}, then teeka approve {p} or teeka deny {p}");
        }
        _ => return Err(Error::usage(USAGE)),
    }
    Ok(())
}

/// `teeka propose -m INTENT DIR`, in the current directory as the
/// workspace. `-m` may come before or after DIR.
fn propose(intent: &str, from: &str) -> Result<(), Error> {
    // A folder that is not there would leave a new, empty workspace
    // behind its error.
    if !Path::new(from).exists() {
        return Err(Error::not_found(format!(
            "{}: no such folder",
            one_line(from)
        )));
    }
    here(Start::Allowed)?;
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
fn edit(target: teeka_cli::edit::Target, path: &str) -> Result<(), Error> {
    use teeka_cli::edit::{Outcome, Target};
    here(match target {
        Target::New(_) => Start::Allowed,
        Target::Open(_) => Start::Refused,
    })?;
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
/// stderr. With `json`, all of it as one JSON document.
fn show(p: &str, only: Option<&str>, json: bool) -> Result<(), Error> {
    use teeka_cli::show::Kind;
    let p = proposal_id(p)?;
    here(Start::Refused)?;
    let shown = teeka_cli::show::show(Path::new("."), p, only)?;
    if json {
        let files: Vec<_> = shown
            .files
            .iter()
            .map(|f| {
                let kind = match f.kind {
                    Kind::Added => "added",
                    Kind::Changed => "changed",
                };
                json!({"path": f.path, "kind": kind, "diff": f.diff})
            })
            .collect();
        println!(
            "{}",
            json!({
                "proposal": p.to_string(),
                "intent": shown.intent,
                "files": files,
                "approved_since": shown.approved_since,
            })
        );
        return Ok(());
    }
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

/// `teeka check`: one line per problem on stdout, or with `json` one
/// JSON document; exits 1 if any citation is broken (a warning alone
/// does not fail), and as any error does if it could not run.
fn check(json: bool) -> ExitCode {
    if let Err(e) = here(Start::Refused) {
        return fail(&e, json);
    }
    match teeka_cli::check::check(Path::new(".")) {
        Err(e) => fail(&e.into(), json),
        Ok(report) if json => {
            let findings: Vec<_> = report
                .findings
                .iter()
                .map(|f| {
                    json!({
                        "note": f.note,
                        "line": f.line,
                        "problem": f.problem.key(),
                        "breaks": f.problem.breaks(),
                        "reference": f.reference,
                        "detail": f.detail,
                    })
                })
                .collect();
            println!(
                "{}",
                json!({
                    "findings": findings,
                    "unchecked": report.unchecked,
                    "unreadable_flags": report.unreadable_flags,
                })
            );
            outcome(&report, json)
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
            unreadable_flags(&report.unreadable_flags);
            outcome(&report, json)
        }
    }
}

/// Names, on stderr, each flag file that was left out as unreadable.
fn unreadable_flags(files: &[String]) {
    for f in files {
        eprintln!(
            "teeka: flag file {} could not be read; left out",
            one_line(f)
        );
    }
}

/// The options of `teeka flag`: `-m`, repeated `--cite`, `--by`,
/// `--blocker`, and the one word left over.
struct FlagArgs<'a> {
    word: Option<&'a str>,
    message: Option<&'a str>,
    cites: Vec<String>,
    by: Option<String>,
    blocker: bool,
}

fn flag_args<'a>(args: &[&'a str]) -> Result<FlagArgs<'a>, Error> {
    let mut f = FlagArgs {
        word: None,
        message: None,
        cites: Vec::new(),
        by: None,
        blocker: false,
    };
    let mut it = args.iter();
    while let Some(&a) = it.next() {
        let mut value = || {
            it.next()
                .copied()
                .ok_or_else(|| Error::usage(format!("{a} needs a value\n{USAGE}")))
        };
        match a {
            "-m" if f.message.is_none() => f.message = Some(value()?),
            "--cite" => f.cites.push(value()?.to_string()),
            "--by" if f.by.is_none() => f.by = Some(value()?.to_string()),
            "--blocker" if !f.blocker => f.blocker = true,
            w if f.word.is_none() && !w.starts_with('-') => f.word = Some(w),
            _ => return Err(Error::usage(USAGE)),
        }
    }
    // Who flags: `--by`, else $TEEKA_AUTHOR, else the login name.
    f.by = f.by.or_else(|| {
        ["TEEKA_AUTHOR", "USER", "USERNAME"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
    });
    Ok(f)
}

/// `teeka flag PATH#Lx[-Ly] -m COMMENT ...`: prints the new flag's id.
fn flag(args: &[&str]) -> Result<(), Error> {
    let f = flag_args(args)?;
    let Some(word) = f.word else {
        return Err(Error::usage(USAGE));
    };
    let Some(message) = f.message else {
        return Err(Error::usage(format!(
            "a flag needs a comment: -m COMMENT\n{USAGE}"
        )));
    };
    // Digits only: `parse` alone would take `+1`.
    let number = |n: &str| {
        (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .then(|| n.parse::<usize>().ok())
            .flatten()
    };
    let (path, lines) = word
        .rsplit_once("#L")
        .and_then(|(p, spec)| {
            let (a, b) = spec
                .split_once("-L")
                .or(spec.split_once('-'))
                .unwrap_or((spec, spec));
            Some((p, number(a)?..=number(b)?))
        })
        .ok_or_else(|| Error::usage(format!("not a span (PATH#L12 or PATH#L12-L14): {word}")))?;
    let by = f.by.unwrap_or_default();
    teeka_cli::flag::check_add(message, &by)?;
    here(Start::Refused)?;
    let added = teeka_cli::flag::add(
        Path::new("."),
        path,
        lines,
        message,
        &f.cites,
        &by,
        f.blocker,
    )?;
    println!("{}", added.id);
    Ok(())
}

/// `teeka flag dismiss FLAG -m REASON [--by NAME]`.
fn dismiss_flag(args: &[&str]) -> Result<(), Error> {
    let f = flag_args(args)?;
    let (Some(id), [], false) = (f.word, &f.cites[..], f.blocker) else {
        return Err(Error::usage(USAGE));
    };
    let Some(reason) = f.message else {
        return Err(Error::usage(format!(
            "a dismissal needs a reason: -m REASON\n{USAGE}"
        )));
    };
    let by = f.by.unwrap_or_default();
    teeka_cli::flag::check_dismiss(id, &by, reason)?;
    here(Start::Refused)?;
    teeka_cli::flag::dismiss(Path::new("."), id, &by, reason)
}

/// `teeka flags [PATH]`: the open flags, by span; with `json`, every
/// flag with where it stands.
fn list_flags(path: Option<&str>, json: bool) -> Result<(), Error> {
    use teeka_cli::flag::State;
    here(Start::Refused)?;
    let all = teeka_cli::flag::list(Path::new("."), path)?;
    unreadable_flags(&all.unreadable);
    let listed = &all.listed;
    if json {
        let flags: Vec<_> = listed
            .iter()
            .map(|l| {
                let mut v = json!({
                    "id": l.flag.id,
                    "path": l.flag.path,
                    "lines": l.lines.as_ref().map(|r| [*r.start(), *r.end()]),
                    "state": l.state.key(),
                    "blocker": l.flag.blocker,
                    "by": l.flag.by,
                    "at": l.flag.at,
                    "comment": l.flag.comment,
                    "cites": l.flag.cites,
                    "quote": l.flag.quote,
                });
                if let State::Dismissed { by, reason } = &l.state {
                    v["dismissed"] = json!({"by": by, "reason": reason});
                }
                v
            })
            .collect();
        println!(
            "{}",
            json!({ "flags": flags, "unreadable": all.unreadable })
        );
        return Ok(());
    }
    // One group per span, in the order spans first appear; flags on
    // a span count together whatever was flagged between them.
    let mut groups: Vec<Vec<&teeka_cli::flag::Listed>> = Vec::new();
    for l in listed.iter().filter(|l| l.state == State::Open) {
        match groups
            .iter_mut()
            .find(|g| g[0].flag.path == l.flag.path && g[0].lines == l.lines)
        {
            Some(g) => g.push(l),
            None => groups.push(vec![l]),
        }
    }
    for group in &groups {
        let path = &group[0].flag.path;
        let mut by: Vec<&str> = Vec::new();
        for l in group {
            if !by.contains(&l.flag.by.as_str()) {
                by.push(&l.flag.by);
            }
        }
        let r = group[0].lines.clone().expect("an open flag has lines");
        let blocker = if group.iter().any(|l| l.flag.blocker) {
            ", blocker"
        } else {
            ""
        };
        let s = if group.len() == 1 { "" } else { "s" };
        println!(
            "{}#L{}-L{}  {} flag{s} ({}){blocker}",
            one_line(path),
            r.start(),
            r.end(),
            group.len(),
            one_line(&by.join(", "))
        );
        for l in group {
            let mark = if l.flag.blocker { " (blocker)" } else { "" };
            println!(
                "  {} {}{mark}: {}",
                l.flag.id,
                one_line(&l.flag.by),
                one_line(&l.flag.comment)
            );
            for c in &l.flag.cites {
                println!("    cites {}", one_line(c));
            }
        }
    }
    Ok(())
}

/// How a check that ran ends: 1 if any citation is broken or a flag file
/// is unreadable (it may have been a blocker), whatever else; else 5 if
/// a source could not be read, since the citations into it went
/// unchecked and that is not a pass; else 0. A source it could not read
/// is named on stderr either way.
fn outcome(report: &teeka_cli::check::Report, json: bool) -> ExitCode {
    let breaks =
        report.findings.iter().any(|f| f.problem.breaks()) || !report.unreadable_flags.is_empty();
    let unread: Vec<String> = report
        .unchecked
        .iter()
        .map(|s| format!("source {s} could not be read; references into it were not checked"))
        .collect();
    if json {
        // The report on stdout already lists both; stderr carries an
        // error object only when it is what the exit code says.
        if !breaks && !unread.is_empty() {
            return fail(&Error::from(unread.join("\n")), true);
        }
    } else {
        for line in &unread {
            eprintln!("teeka: {}", one_line(line));
        }
    }
    if breaks {
        ExitCode::FAILURE
    } else if !unread.is_empty() {
        ExitCode::from(teeka_cli::error::Class::Failed.exit_code())
    } else {
        ExitCode::SUCCESS
    }
}

/// Check that the current folder can be the workspace: see
/// [`teeka_cli::workspace::locate`].
fn here(start: Start) -> Result<(), Error> {
    teeka_cli::workspace::locate(Path::new("."), start)
}

/// `p<n>` as a proposal id.
fn proposal_id(p: &str) -> Result<teeka_store::ProposalId, Error> {
    p.strip_prefix('p')
        .and_then(|n| n.parse().ok())
        .map(teeka_store::ProposalId)
        .ok_or_else(|| Error::usage(format!("not a proposal id: {p}")))
}

/// `teeka approve P`, in the current directory as the workspace.
fn approve(p: &str) -> Result<(), Error> {
    let id = proposal_id(p)?;
    here(Start::Refused)?;
    let written = teeka_cli::workspace::approve(Path::new("."), id)?;
    println!(
        "approved {id}; wrote {}, read-only",
        count_files(written.len())
    );
    Ok(())
}

/// `teeka deny P`: close a proposal without approving it.
fn deny(p: &str) -> Result<(), Error> {
    let id = proposal_id(p)?;
    here(Start::Refused)?;
    teeka_cli::workspace::deny(Path::new("."), id)?;
    println!("denied {id}");
    Ok(())
}

/// `teeka write`: write approved files not on disk yet.
fn write() -> Result<(), Error> {
    here(Start::Refused)?;
    let written = teeka_cli::workspace::write(Path::new("."))?;
    println!("wrote {}, read-only", count_files(written.len()));
    Ok(())
}

/// `teeka status`: open proposals, then files not as approved; with
/// `json`, as one JSON document.
fn status(json: bool) -> Result<(), Error> {
    use teeka_cli::workspace::FileState;
    here(Start::Refused)?;
    let s = teeka_cli::workspace::status(Path::new("."))?;
    if json {
        let proposals: Vec<_> = s
            .proposals
            .iter()
            .map(|(p, intent)| json!({"id": p.to_string(), "intent": intent}))
            .collect();
        let files: Vec<_> = s
            .files
            .iter()
            .map(|(path, state)| {
                let state = match state {
                    FileState::Clean => "clean",
                    FileState::Unbaked => "unwritten",
                    FileState::External => "changed_outside",
                    FileState::Missing => "missing",
                };
                json!({"path": path, "state": state})
            })
            .collect();
        println!("{}", json!({"proposals": proposals, "files": files}));
        return Ok(());
    }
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
) -> Result<([&'a str; N], Option<&'a str>), Error> {
    let mut rest = Vec::new();
    let mut why = None;
    let mut args = args.iter();
    while let Some(&a) = args.next() {
        if a == "-m" {
            let reason = args
                .next()
                .ok_or_else(|| Error::usage("-m needs a reason after it"))?;
            if why.replace(*reason).is_some() {
                return Err(Error::usage("give -m once"));
            }
        } else {
            rest.push(a);
        }
    }
    let rest: [&str; N] = rest.try_into().map_err(|_| Error::usage(USAGE))?;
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
fn settings(args: &[&str]) -> Result<(), Error> {
    use teeka_cli::settings::{read, record};
    use teeka_settings::{Change, KEYS, Layer, Source, resolve};
    let workspace = Path::new(".");
    // Every check that needs no workspace comes first, so a bad call is
    // a usage error wherever it runs.
    let known = |name: &str| {
        teeka_settings::key(name)
            .map(|_| ())
            .ok_or_else(|| Error::usage(format!("unknown setting {name}")))
    };
    match args {
        ["show"] => {}
        ["show", name] | ["get", name] | ["history", name] => known(name)?,
        ["set", rest @ ..] => {
            let ([name, value], why) = with_reason(rest)?;
            known(name)?;
            why.ok_or_else(|| Error::usage(format!("{name}: a change needs a reason (-m WHY)")))?;
            let value: f64 = value
                .parse()
                .map_err(|_| Error::usage(format!("{name}: not a number: {value}")))?;
            if let Some(k) = teeka_settings::key(name) {
                k.check(value).map_err(Error::usage)?;
            }
        }
        ["unset", rest @ ..] => {
            let ([name], why) = with_reason(rest)?;
            known(name)?;
            why.ok_or_else(|| Error::usage(format!("{name}: a change needs a reason (-m WHY)")))?;
        }
        _ => return Err(Error::usage(USAGE)),
    }
    // Settings may start a workspace, and show defaults outside one, but
    // never a second workspace inside another.
    here(Start::Allowed)?;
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
        ["show", rest @ ..] => {
            let log = read(workspace)?;
            let names: Vec<&str> = match rest {
                [name] => vec![name],
                _ => KEYS.iter().map(|k| k.name).collect(),
            };
            for name in names {
                let r = resolve(&log, name, None).map_err(Error::usage)?;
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
            let r = resolve(&read(workspace)?, name, None).map_err(Error::usage)?;
            for note in &r.ignored {
                eprintln!("teeka: {note}");
            }
            println!("{}", r.value);
        }
        ["set", rest @ ..] => {
            let ([name, value], why) = with_reason(rest)?;
            let why = why
                .ok_or_else(|| Error::usage(format!("{name}: a change needs a reason (-m WHY)")))?;
            let value: f64 = value
                .parse()
                .map_err(|_| Error::usage(format!("{name}: not a number: {value}")))?;
            record(workspace, user(name, Some(value), why))?;
        }
        ["unset", rest @ ..] => {
            let ([name], why) = with_reason(rest)?;
            let why = why
                .ok_or_else(|| Error::usage(format!("{name}: a change needs a reason (-m WHY)")))?;
            record(workspace, user(name, None, why))?;
        }
        ["history", name] => {
            let log = read(workspace)?;
            // Refuses a name teeka doesn't know, rather than print nothing.
            resolve(&log, name, None).map_err(Error::usage)?;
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
        _ => return Err(Error::usage(USAGE)),
    }
    Ok(())
}

/// `teeka install`: `--project` or `--user`, and `--agents-md` with
/// `--project`, each once, in any order.
fn install(args: &[&str]) -> Result<(), Error> {
    use teeka_cli::install::Outcome;
    const HOW: &str = "say where to install: teeka install --project (this folder, \
                       to commit with it) or teeka install --user (your home folder)";
    let mut seen = std::collections::HashSet::new();
    for a in args {
        if !["--project", "--user", "--agents-md"].contains(a) {
            return Err(Error::usage(format!("{a}: not an install option; {HOW}")));
        }
        if !seen.insert(*a) {
            return Err(Error::usage(format!("give {a} once")));
        }
    }
    let (base, shown) = match (seen.contains("--project"), seen.contains("--user")) {
        (true, false) => (std::path::PathBuf::from("."), ""),
        (false, true) if seen.contains("--agents-md") => {
            return Err(Error::usage(
                "--agents-md is for --project: AGENTS.md is read in a project",
            ));
        }
        (false, true) => {
            let (var, home) = ["HOME", "USERPROFILE"]
                .into_iter()
                .find_map(|v| {
                    std::env::var_os(v)
                        .filter(|h| !h.is_empty())
                        .map(|h| (v, h))
                })
                .unwrap_or(("HOME", Default::default()));
            let home = std::path::PathBuf::from(home);
            // A relative one would install into the current folder while
            // saying `~/`.
            if !home.is_absolute() {
                return Err(Error::from(format!(
                    "no usable home folder: {var} is {:?}; set it, or use --project",
                    home.display().to_string()
                )));
            }
            (home, "~/")
        }
        _ => return Err(Error::usage(HOW)),
    };
    for done in teeka_cli::install::install(&base, seen.contains("--agents-md"))? {
        let what = match done.outcome {
            Outcome::Wrote => "wrote",
            Outcome::Updated => "updated",
            Outcome::Unchanged => "unchanged",
        };
        println!("{what} {shown}{} ({})", done.path, done.agents);
    }
    Ok(())
}

/// Report `e` on stderr: its message, then the command to run next if
/// there is one; with `json`, as one JSON object. Returns its class's
/// exit code.
fn fail(e: &Error, json: bool) -> ExitCode {
    if json {
        let mut error = json!({"class": e.class.name(), "message": e.message});
        if let Some(next) = &e.next {
            error["next"] = json!(next);
        }
        eprintln!("{}", json!({ "error": error }));
    } else {
        eprintln!("teeka: {}", safe_lines(&e.message));
        // Printed as it is, so it runs as shown; one that would need
        // escaping to print safely is left out rather than shown wrong.
        let printable = |n: &&String| {
            !n.chars()
                .any(|c| c.is_control() || teeka_cli::show::hidden(c))
        };
        if let Some(next) = e.next.as_ref().filter(printable) {
            eprintln!("next: {next}");
        }
    }
    ExitCode::from(e.class.exit_code())
}

/// The commands that take `--json`.
const JSON_COMMANDS: [&str; 4] = ["check", "flags", "show", "status"];

fn main() -> ExitCode {
    // Output piped into `head` ends the run quietly, as other Unix tools
    // do, rather than panicking on the closed pipe.
    #[cfg(unix)]
    // SAFETY: called first, before any thread or output exists.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--json` may stand anywhere, except as the value of an option.
    let mut flags = 0;
    let mut kept = Vec::new();
    for (i, a) in args.iter().enumerate() {
        let is_value = i > 0 && ["-m", "--cite", "--by"].contains(&args[i - 1].as_str());
        if a == "--json" && !is_value {
            flags += 1;
        } else {
            kept.push(a.as_str());
        }
    }
    let json = flags > 0;
    let args = kept;
    if flags > 1 {
        return fail(&Error::usage("give --json once"), true);
    }
    if json && !args.first().is_some_and(|c| JSON_COMMANDS.contains(c)) {
        let message = format!("--json is for teeka {}", JSON_COMMANDS.join(", teeka "));
        return fail(&Error::usage(message), true);
    }
    let result = match args.as_slice() {
        ["--help" | "-h" | "help"] if !json => {
            println!("{USAGE}");
            Ok(())
        }
        ["--version" | "-V"] if !json => {
            println!("teeka {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["reanchor"] => run(),
        ["import", rest @ ..] => import(rest),
        ["propose", "-m", intent, from] | ["propose", from, "-m", intent] => propose(intent, from),
        ["edit", "-m", intent, path] | ["edit", path, "-m", intent] => {
            edit(teeka_cli::edit::Target::New(intent), path)
        }
        ["edit", p, path] if !p.starts_with('-') && !path.starts_with('-') => {
            proposal_id(p).and_then(|p| edit(teeka_cli::edit::Target::Open(p), path))
        }
        ["show", p] => show(p, None, json),
        ["show", p, path] => show(p, Some(path), json),
        ["check"] => return check(json),
        ["flag", "dismiss", rest @ ..] => dismiss_flag(rest),
        ["flag", rest @ ..] => flag(rest),
        ["flags"] => list_flags(None, json),
        ["flags", path] => list_flags(Some(path), json),
        ["approve", p] => approve(p),
        ["deny", p] => deny(p),
        ["write"] => write(),
        ["status"] => status(json),
        ["settings", rest @ ..] => settings(rest),
        ["install", rest @ ..] => install(rest),
        // Scaffolding: #13 refits tuned settings from logged cases here.
        ["tune"] => Err(Error::from(
            "teeka tune is not implemented yet (d3banjan/teeka#13)",
        )),
        _ => Err(Error::usage(USAGE)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e, json),
    }
}
