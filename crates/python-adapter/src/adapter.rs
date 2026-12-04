use std::collections::HashSet;

use trcode_plugin_api::{FromPlugin, Plugin, Refusal, RunStream, ToPlugin};
use trcode_test_protocol::{
    DebugReply, DiscoverArgs, LocateArgs, LocateReply, Page, RunArgs, RunEvent, Table,
    from_payload, method, to_payload,
};

use crate::list::{Collector, LIST_ARGS};
use crate::locate::{Locator, file_of, function_of};
use crate::output::{Outcome, RUN_ARGS, RUN_MORE, RunParser, Step, cut};

/// How much of what a command wrote to its standard error is kept, to say what went wrong.
const TAIL: usize = 1_500;

/// How much of what pytest wrote is kept, for the user to read in a popup.
const MESSAGE_TAIL: usize = 6_000;

/// The interpreter: the `python3` of the machine, which is the one that has pytest and imports
/// the project.
const PYTHON: &str = "python3";

/// Someone waiting for the first page of the list of tests while it is being made.
#[derive(Debug)]
struct Waiter {
    from: String,
    request: u64,
    limit: usize,
}

/// The list of tests being made.
#[derive(Debug)]
struct Listing {
    command: u64,
    collector: Collector,
    tail: String,
    waiters: Vec<Waiter>,
}

/// A run being made by `pytest -v`: who asked, and what it has told so far.
#[derive(Debug)]
struct ActiveRun {
    from: String,
    request: u64,
    run_id: u64,
    command: u64,
    parser: RunParser,
    tail: String,
    /// The tests asked for, when not all.
    wanted: Option<HashSet<String>>,
}

/// A search for the code of a test, by `grep`: who asked, and what it has found so far.
#[derive(Debug)]
struct ActiveLocate {
    from: String,
    request: u64,
    command: u64,
    locator: Locator,
}

#[derive(Debug, Default)]
pub struct PythonAdapter {
    /// The number the next command is given.
    commands: u64,
    listing: Option<Listing>,
    /// The tests, as the last list made them.
    tests: Table,
    runs: Vec<ActiveRun>,
    locates: Vec<ActiveLocate>,
}

impl Plugin for PythonAdapter {
    fn handle(&mut self, message: ToPlugin) -> Vec<FromPlugin> {
        match message {
            ToPlugin::Call {
                from,
                request,
                method,
                payload,
            } => self.call(&from, request, &method, &payload),
            ToPlugin::CallCancelled { from, request } => self.cancelled(&from, request),
            ToPlugin::RunOutput {
                request,
                stream,
                text,
            } => self.output(request, stream, &text),
            ToPlugin::RunDone {
                request,
                code,
                cancelled,
                truncated,
            } => self.done(request, code, cancelled, truncated),
            ToPlugin::Refused { request, reason } => self.refused(request, &reason),
            _ => Vec::new(),
        }
    }
}

impl PythonAdapter {
    fn call(&mut self, from: &str, request: u64, name: &str, payload: &str) -> Vec<FromPlugin> {
        match name {
            method::DISCOVER => self.discover(from, request, payload),
            method::RUN => self.run(from, request, payload),
            method::LOCATE => self.locate(from, request, payload),
            // Debugging a Python test is not built: said as "cannot", with no reason, which the
            // pane tells the user.
            method::DEBUG => vec![reply(
                from,
                request,
                to_payload(&DebugReply::default()),
                true,
            )],
            // Methods of the fake adapter, and ones that are not known: answered, so that a
            // call is never left open.
            _ => vec![reply(from, request, "{}".to_owned(), true)],
        }
    }

    // --- discovery ---

    /// The first page makes the list (again); the pages after it are of the list that was made.
    fn discover(&mut self, from: &str, request: u64, payload: &str) -> Vec<FromPlugin> {
        let args = from_payload(payload).unwrap_or_else(|| DiscoverArgs::page_at(0));
        if args.offset > 0 {
            return vec![self.page_reply(from, request, args.offset, args.limit)];
        }
        let waiter = Waiter {
            from: from.to_owned(),
            request,
            limit: args.limit,
        };
        if let Some(listing) = &mut self.listing {
            listing.waiters.push(waiter);
            return Vec::new();
        }
        let command = self.next_command();
        self.listing = Some(Listing {
            command,
            collector: Collector::default(),
            tail: String::new(),
            waiters: vec![waiter],
        });
        vec![start(command, &LIST_ARGS, &[])]
    }

    fn page_reply(&self, to: &str, request: u64, offset: usize, limit: usize) -> FromPlugin {
        let total = self.tests.len();
        let start = offset.min(total);
        let end = start.saturating_add(limit).min(total);
        let page = Page {
            offset: start,
            total,
            tests: self.tests.items(start, end - start),
            error: None,
        };
        reply(to, request, to_payload(&page), true)
    }

    /// The list was made: everyone who waited gets the first page, or why there is none.
    fn listed(&mut self, code: Option<i32>, truncated: bool) -> Vec<FromPlugin> {
        let Some(mut listing) = self.listing.take() else {
            return Vec::new();
        };
        if truncated {
            return self.list_failed(&listing, "the list of tests is too long to read");
        }
        let tests = std::mem::take(&mut listing.collector).finish();
        // A file that cannot be imported fails the command, and the tests of the others are
        // still worth showing. No tests, and a failure, is what to tell.
        if tests.is_empty() && code != Some(0) && code != Some(5) {
            let message = not_listed(code, &listing.tail);
            return self.list_failed(&listing, &message);
        }
        self.tests = tests;
        listing
            .waiters
            .iter()
            .map(|waiter| self.page_reply(&waiter.from, waiter.request, 0, waiter.limit))
            .collect()
    }

    /// The list could not be made: everyone who waited is told why.
    fn list_failed(&mut self, listing: &Listing, message: &str) -> Vec<FromPlugin> {
        self.tests.clear();
        let page = to_payload(&Page::failed(message));
        listing
            .waiters
            .iter()
            .map(|waiter| reply(&waiter.from, waiter.request, page.clone(), true))
            .collect()
    }

    // --- finding the code of a test ---

    /// Looks for `def name(` in the project with `grep`; the test is known by what the last
    /// list made of it.
    fn locate(&mut self, from: &str, request: u64, payload: &str) -> Vec<FromPlugin> {
        let none = |error: Option<String>| {
            let answer = LocateReply {
                location: None,
                error,
            };
            vec![reply(from, request, to_payload(&answer), true)]
        };
        let Some(args) = from_payload::<LocateArgs>(payload) else {
            return none(None);
        };
        let (Some(file), Some(name)) = (file_of(&args.id), function_of(&args.id)) else {
            return none(None);
        };
        if self.tests.find(&args.id).is_none() {
            return none(None);
        }
        let locator = Locator::new(file);
        let command = self.next_command();
        self.locates.push(ActiveLocate {
            from: from.to_owned(),
            request,
            command,
            locator,
        });
        let args = [
            "-rnF",
            "-I",
            "--exclude-dir=.git",
            "--exclude-dir=.venv",
            "--exclude-dir=venv",
            "--exclude-dir=node_modules",
            "-e",
            &format!("def {name}("),
            ".",
        ];
        vec![FromPlugin::Run {
            request: command,
            program: "grep".to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            cwd: String::new(),
        }]
    }

    /// The search is over: what it found, or why it could not look.
    fn located(&mut self, at: usize, code: Option<i32>) -> Vec<FromPlugin> {
        let search = self.locates.remove(at);
        let location = search.locator.finish();
        // grep: 0 found, 1 found nothing, 2 trouble (it may still have found some).
        let error = match (&location, code) {
            (None, Some(0 | 1)) => None,
            (None, _) => Some("the search for the test with grep did not work".to_owned()),
            (Some(_), _) => None,
        };
        let answer = LocateReply { location, error };
        vec![reply(
            &search.from,
            search.request,
            to_payload(&answer),
            true,
        )]
    }

    // --- running ---

    fn run(&mut self, from: &str, request: u64, payload: &str) -> Vec<FromPlugin> {
        let Some(args) = from_payload::<RunArgs>(payload) else {
            return vec![reply(from, request, String::new(), true)];
        };
        let (selection, wanted) = match &args.ids {
            None => (Vec::new(), None),
            Some(ids) => match self.selection(ids) {
                Some(selection) => (selection, Some(ids.iter().cloned().collect())),
                None => {
                    let message = "none of the tests asked for is one this adapter listed";
                    return finished_with_error(from, request, args.run_id, message);
                }
            },
        };
        let command = self.next_command();
        self.runs.push(ActiveRun {
            from: from.to_owned(),
            request,
            run_id: args.run_id,
            command,
            parser: RunParser::default(),
            tail: String::new(),
            wanted,
        });
        let mut base: Vec<&str> = RUN_ARGS.to_vec();
        base.extend(RUN_MORE);
        vec![start(command, &base, &selection)]
    }

    /// The arguments that choose the tests of `ids`: the node ids, after `--` so that none is
    /// taken for an option. `None` when none is a test of the last list.
    fn selection(&self, ids: &[String]) -> Option<Vec<String>> {
        let known: Vec<String> = ids
            .iter()
            .filter(|id| self.tests.find(id).is_some())
            .cloned()
            .collect();
        if known.is_empty() {
            return None;
        }
        let mut arguments = vec!["--".to_owned()];
        arguments.extend(known);
        Some(arguments)
    }

    /// What pytest wrote: the list is read as it comes, and so is a run.
    fn output(&mut self, command: u64, stream: RunStream, text: &str) -> Vec<FromPlugin> {
        if let Some(search) = self.locates.iter_mut().find(|l| l.command == command) {
            if stream == RunStream::Stdout {
                search.locator.feed(text);
            }
            return Vec::new();
        }
        if let Some(listing) = self.listing.as_mut().filter(|l| l.command == command) {
            match stream {
                RunStream::Stdout => listing.collector.feed(text),
                _ => keep_tail(&mut listing.tail, text, MESSAGE_TAIL),
            }
            return Vec::new();
        }
        let Some(at) = self.runs.iter().position(|run| run.command == command) else {
            return Vec::new();
        };
        match stream {
            RunStream::Stdout => {
                let steps = self.runs[at].parser.feed(text);
                self.tell(at, &steps)
            }
            _ => {
                keep_tail(&mut self.runs[at].tail, text, MESSAGE_TAIL);
                Vec::new()
            }
        }
    }

    fn done(
        &mut self,
        command: u64,
        code: Option<i32>,
        cancelled: bool,
        truncated: bool,
    ) -> Vec<FromPlugin> {
        if let Some(at) = self.locates.iter().position(|l| l.command == command) {
            return self.located(at, code);
        }
        if self.listing.as_ref().is_some_and(|l| l.command == command) {
            return self.listed(code, truncated && !cancelled);
        }
        let Some(at) = self.runs.iter().position(|run| run.command == command) else {
            return Vec::new();
        };
        let steps = self.runs[at].parser.finish();
        let mut said = self.tell(at, &steps);
        let run = self.runs.remove(at);
        if let Some(message) = problem(&run, code) {
            said.push(event(
                &run,
                &RunEvent::Error {
                    run_id: run.run_id,
                    message,
                },
                false,
            ));
        }
        said.push(event(&run, &RunEvent::Done { run_id: run.run_id }, true));
        said
    }

    /// The events for what a run's output said: a test starts and ends.
    fn tell(&mut self, at: usize, steps: &[Step]) -> Vec<FromPlugin> {
        let mut said = Vec::new();
        for step in steps {
            let run = &self.runs[at];
            let id = match step {
                Step::Started { id } => id,
                Step::Ended(outcome) => &outcome.id,
            };
            if run
                .wanted
                .as_ref()
                .is_some_and(|wanted| !wanted.contains(id))
            {
                continue;
            }
            let told = match step {
                Step::Started { id } => RunEvent::Started {
                    run_id: run.run_id,
                    id: id.clone(),
                },
                Step::Ended(outcome) => finished(run.run_id, outcome),
            };
            said.push(event(run, &told, false));
        }
        said
    }

    /// The editor would not run a command: the listing or the run says why.
    fn refused(&mut self, command: u64, reason: &Refusal) -> Vec<FromPlugin> {
        let message = refusal(reason);
        if let Some(at) = self.locates.iter().position(|l| l.command == command) {
            let search = self.locates.remove(at);
            let answer = LocateReply {
                location: None,
                error: Some(match reason {
                    Refusal::Failed { .. } => {
                        "searching the code needs grep, which is not here".to_owned()
                    }
                    _ => message,
                }),
            };
            return vec![reply(
                &search.from,
                search.request,
                to_payload(&answer),
                true,
            )];
        }
        if self.listing.as_ref().is_some_and(|l| l.command == command) {
            let Some(listing) = self.listing.take() else {
                return Vec::new();
            };
            return self.list_failed(&listing, &message);
        }
        let Some(at) = self.runs.iter().position(|run| run.command == command) else {
            return Vec::new();
        };
        let run = self.runs.remove(at);
        vec![
            event(
                &run,
                &RunEvent::Error {
                    run_id: run.run_id,
                    message,
                },
                false,
            ),
            event(&run, &RunEvent::Done { run_id: run.run_id }, true),
        ]
    }

    /// The caller gave a call up: what it asked for stops, so no more output is read for it.
    fn cancelled(&mut self, from: &str, request: u64) -> Vec<FromPlugin> {
        let mut said = Vec::new();
        if let Some(at) = self
            .locates
            .iter()
            .position(|search| search.from == from && search.request == request)
        {
            let search = self.locates.remove(at);
            said.push(FromPlugin::RunCancel {
                request: search.command,
            });
        }
        if let Some(at) = self
            .runs
            .iter()
            .position(|run| run.from == from && run.request == request)
        {
            let run = self.runs.remove(at);
            said.push(FromPlugin::RunCancel {
                request: run.command,
            });
        }
        if let Some(listing) = &mut self.listing {
            listing
                .waiters
                .retain(|waiter| !(waiter.from == from && waiter.request == request));
            if listing.waiters.is_empty() {
                said.push(FromPlugin::RunCancel {
                    request: listing.command,
                });
                self.listing = None;
            }
        }
        said
    }

    fn next_command(&mut self) -> u64 {
        self.commands += 1;
        self.commands
    }
}

/// What is wrong with a run that has ended, if anything: files that could not be imported, pytest
/// itself missing, or nothing ran and pytest said why. A run in which tests failed is not a
/// problem.
fn problem(run: &ActiveRun, code: Option<i32>) -> Option<String> {
    let broken = run.parser.collection_errors();
    let tail = run.tail.trim();
    if let Some(missing) = pytest_missing(tail, run.parser.other_output()) {
        return Some(missing);
    }
    if !broken.is_empty() {
        let how = match run.parser.results() {
            0 => "no test could be run",
            _ => "some files could not be imported, and their tests were not run",
        };
        return Some(format!("{how}\n\n{}", cut(&broken, MESSAGE_TAIL)));
    }
    if run.parser.results() > 0 {
        return None;
    }
    match code {
        // Pytest's code for "no tests were collected".
        Some(0 | 5) => Some("no test matched".to_owned()),
        _ => {
            let other = run.parser.other_output();
            let said = match (tail, other) {
                ("", other) => other.to_owned(),
                (tail, "") => tail.to_owned(),
                (tail, other) => format!("{tail}\n{other}"),
            };
            Some(failure("pytest", code, &said))
        }
    }
}

/// What to say when pytest is not installed for the `python3` that was run, which pytest and
/// Python say in their own words.
fn pytest_missing(tail: &str, other: &str) -> Option<String> {
    let said = format!("{tail}\n{other}");
    said.contains("No module named pytest").then(|| {
        "pytest is not installed for the python3 on the PATH (pip install pytest)".to_owned()
    })
}

/// A list that could not be made, for the user.
fn not_listed(code: Option<i32>, tail: &str) -> String {
    pytest_missing(tail, "").unwrap_or_else(|| failure("pytest", code, tail))
}

/// The command to run: python with `args` and then `more`, in the project.
fn start(command: u64, args: &[&str], more: &[String]) -> FromPlugin {
    let mut all: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    all.extend(more.iter().cloned());
    FromPlugin::Run {
        request: command,
        program: PYTHON.to_owned(),
        args: all,
        cwd: String::new(),
    }
}

/// The event for a test that ended.
fn finished(run_id: u64, outcome: &Outcome) -> RunEvent {
    RunEvent::Finished {
        run_id,
        id: outcome.id.clone(),
        status: outcome.status,
        duration_ms: 0,
        message: outcome.message.clone(),
        location: outcome.location.clone(),
    }
}

fn event(run: &ActiveRun, event: &RunEvent, last: bool) -> FromPlugin {
    reply(&run.from, run.request, to_payload(event), last)
}

/// A run that cannot be made: said, and over.
fn finished_with_error(from: &str, request: u64, run_id: u64, message: &str) -> Vec<FromPlugin> {
    let error = RunEvent::Error {
        run_id,
        message: message.to_owned(),
    };
    vec![
        reply(from, request, to_payload(&error), false),
        reply(from, request, to_payload(&RunEvent::Done { run_id }), true),
    ]
}

fn reply(to: &str, request: u64, payload: String, last: bool) -> FromPlugin {
    FromPlugin::Reply {
        to: to.to_owned(),
        request,
        payload,
        last,
    }
}

/// Keeps the last `most` characters of what a command wrote.
fn keep_tail(tail: &mut String, text: &str, most: usize) {
    tail.push_str(text);
    let extra = tail.chars().count().saturating_sub(most);
    if extra > 0 {
        let at = tail
            .char_indices()
            .nth(extra)
            .map_or(tail.len(), |(at, _)| at);
        tail.drain(..at);
    }
}

/// What to tell the user of a command that did not work: how it ended and the end of what it said.
fn failure(command: &str, code: Option<i32>, tail: &str) -> String {
    let how = match code {
        Some(code) => format!("{command} ended with {code}"),
        None => format!("{command} was stopped"),
    };
    match tail.trim() {
        "" => how,
        tail => format!("{how}: {}", cut(tail, TAIL)),
    }
}

/// Why the editor did not run a command, for the user.
fn refusal(reason: &Refusal) -> String {
    match reason {
        Refusal::Untrusted => {
            "the folder is not trusted, so no command may run in it (Plugins: Trust This Folder)"
                .to_owned()
        }
        Refusal::NotAllowed { detail } => detail.clone(),
        Refusal::Failed { detail } => format!("python3 could not be started: {detail}"),
        Refusal::Busy => "too many commands are running".to_owned(),
        Refusal::Denied { capability } => format!("the editor denied {}", capability.name()),
        other => format!("the editor refused: {other:?}"),
    }
}
