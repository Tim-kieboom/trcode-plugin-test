use std::collections::HashSet;

use trcode_plugin_api::{FromPlugin, Plugin, Refusal, RunStream, ToPlugin};
use trcode_test_protocol::{
    DebugReply, DiscoverArgs, LocateArgs, LocateReply, Page, RunArgs, RunEvent, Table,
    from_payload, method, to_payload,
};

use crate::list::{LIST_PACKAGES, LIST_TESTS, Package, PackageScanner, TestScanner};
use crate::locate::{Locator, failure_location};
use crate::output::{Outcome, RunParser, Step, cut};

/// How much of what a command wrote to its standard error is kept, to say what went wrong.
const TAIL: usize = 1_500;

/// How much of what the build of the tests wrote is kept, for the user to read in a popup.
const BUILD_TAIL: usize = 6_000;

/// Someone waiting for the first page of the list of tests while it is being made.
#[derive(Debug)]
struct Waiter {
    from: String,
    request: u64,
    limit: usize,
}

/// What the list is waiting for.
#[derive(Debug)]
enum Phase {
    /// `go list`, which says where the packages are.
    Packages(PackageScanner),
    /// `go test -list`, which says what tests they have.
    Tests(TestScanner),
}

/// The list of tests being made: two commands, one after the other.
#[derive(Debug)]
struct Listing {
    command: u64,
    phase: Phase,
    tail: String,
    waiters: Vec<Waiter>,
}

/// A run being made by `go test -json`: who asked, and what it has told so far.
#[derive(Debug)]
struct ActiveRun {
    from: String,
    request: u64,
    run_id: u64,
    command: u64,
    parser: RunParser,
    tail: String,
    /// The tests asked for, when not all; a test of another package with the same name runs too
    /// (`-run` is for every package given) and is not told.
    wanted: Option<HashSet<String>>,
    results: usize,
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
pub struct GoAdapter {
    /// The number the next command is given.
    commands: u64,
    listing: Option<Listing>,
    /// The tests, as the last list made them, and the packages they are in.
    tests: Table,
    packages: Vec<Package>,
    runs: Vec<ActiveRun>,
    locates: Vec<ActiveLocate>,
}

impl Plugin for GoAdapter {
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

impl GoAdapter {
    fn call(&mut self, from: &str, request: u64, name: &str, payload: &str) -> Vec<FromPlugin> {
        match name {
            method::DISCOVER => self.discover(from, request, payload),
            method::RUN => self.run(from, request, payload),
            method::LOCATE => self.locate(from, request, payload),
            // Debugging a Go test needs delve, which the editor does not start: said as
            // "cannot", with no reason, which the pane tells the user.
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
            phase: Phase::Packages(PackageScanner::default()),
            tail: String::new(),
            waiters: vec![waiter],
        });
        vec![start(command, &LIST_PACKAGES, &[])]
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

    /// A command of the list ended. After `go list` comes `go test -list`; after that everyone
    /// who waited gets the first page, or why there is none.
    fn listed(&mut self, code: Option<i32>, truncated: bool) -> Vec<FromPlugin> {
        let Some(mut listing) = self.listing.take() else {
            return Vec::new();
        };
        if truncated {
            return self.list_failed(&listing, "the list of tests is too long to read");
        }
        let phase = std::mem::replace(
            &mut listing.phase,
            Phase::Packages(PackageScanner::default()),
        );
        match phase {
            Phase::Packages(scanner) => {
                if code != Some(0) {
                    let message = failure("go list", code, &listing.tail);
                    return self.list_failed(&listing, &message);
                }
                let command = self.next_command();
                listing.command = command;
                listing.tail.clear();
                listing.phase = Phase::Tests(TestScanner::new(scanner.finish()));
                self.listing = Some(listing);
                vec![start(command, &LIST_TESTS, &[])]
            }
            Phase::Tests(scanner) => {
                let (tests, packages) = scanner.finish();
                // A package that does not build fails the command, and the tests of the others
                // are still worth showing.
                if tests.is_empty() && code != Some(0) {
                    let message = failure("go test -list", code, &listing.tail);
                    return self.list_failed(&listing, &message);
                }
                self.tests = tests;
                self.packages = packages;
                listing
                    .waiters
                    .iter()
                    .map(|waiter| self.page_reply(&waiter.from, waiter.request, 0, waiter.limit))
                    .collect()
            }
        }
    }

    /// The list could not be made: everyone who waited is told why.
    fn list_failed(&mut self, listing: &Listing, message: &str) -> Vec<FromPlugin> {
        self.tests.clear();
        self.packages.clear();
        let page = to_payload(&Page::failed(message));
        listing
            .waiters
            .iter()
            .map(|waiter| reply(&waiter.from, waiter.request, page.clone(), true))
            .collect()
    }

    // --- finding the code of a test ---

    /// Looks for `func Name(` in the test files of the project with `grep`; the test is known
    /// by what the last list made of it.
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
        let Some((package, name)) = self.known(&args.id) else {
            return none(None);
        };
        let package = self
            .packages
            .iter()
            .find(|candidate| candidate.import_path == package);
        let locator = Locator::new(package);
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
            "--exclude-dir=vendor",
            "--exclude-dir=.git",
            "-e",
            &format!("func {name}("),
            ".",
        ];
        vec![FromPlugin::Run {
            request: command,
            program: "grep".to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            cwd: String::new(),
        }]
    }

    /// The package and the name of a test that the last list made.
    fn known(&self, id: &str) -> Option<(String, String)> {
        self.tests.find(id)?;
        let (package, name) = id.split_once(' ')?;
        Some((package.to_owned(), name.to_owned()))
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
            results: 0,
        });
        let args: Vec<&str> = ["test", "-json", "-count=1"].into();
        vec![start(command, &args, &selection)]
    }

    /// The arguments that choose the tests of `ids`: `-run` with their names, and the packages
    /// they are in. `None` when none is a test of the last list.
    fn selection(&self, ids: &[String]) -> Option<Vec<String>> {
        let mut packages: Vec<&str> = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        for id in ids {
            let Some((package, name)) = id.split_once(' ') else {
                continue;
            };
            if self.tests.find(id).is_none() || !is_name(name) {
                continue;
            }
            if !packages.contains(&package) {
                packages.push(package);
            }
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if names.is_empty() {
            return None;
        }
        let mut arguments = vec!["-run".to_owned(), format!("^({})$", names.join("|"))];
        arguments.extend(packages.into_iter().map(str::to_owned));
        Some(arguments)
    }

    /// What `go` wrote: a run is told as the tests end; the list is read as it comes.
    fn output(&mut self, command: u64, stream: RunStream, text: &str) -> Vec<FromPlugin> {
        if let Some(search) = self.locates.iter_mut().find(|l| l.command == command) {
            if stream == RunStream::Stdout {
                search.locator.feed(text);
            }
            return Vec::new();
        }
        if let Some(listing) = self.listing.as_mut().filter(|l| l.command == command) {
            match (stream, &mut listing.phase) {
                (RunStream::Stdout, Phase::Packages(scanner)) => scanner.feed(text),
                (RunStream::Stdout, Phase::Tests(scanner)) => scanner.feed(text),
                _ => keep_tail(&mut listing.tail, text, BUILD_TAIL),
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
                keep_tail(&mut self.runs[at].tail, text, BUILD_TAIL);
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
            let run = &mut self.runs[at];
            let (package, name) = match step {
                Step::Started { package, name } => (package, name),
                Step::Ended(outcome) => (&outcome.package, &outcome.name),
            };
            let id = format!("{package} {name}");
            if run
                .wanted
                .as_ref()
                .is_some_and(|wanted| !wanted.contains(&id))
            {
                continue;
            }
            let told = match step {
                Step::Started { .. } => RunEvent::Started {
                    run_id: run.run_id,
                    id,
                },
                Step::Ended(outcome) => {
                    run.results += 1;
                    finished(run.run_id, id, outcome, &self.packages)
                }
            };
            said.push(event(&self.runs[at], &told, false));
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

/// What is wrong with a run that has ended, if anything: packages that did not build (their
/// errors are the message), or nothing ran and `go` said why. A run in which tests failed is not
/// a problem.
fn problem(run: &ActiveRun, code: Option<i32>) -> Option<String> {
    if run.parser.packages_not_built() > 0 {
        let errors = run.parser.build_errors();
        let count = run.parser.packages_not_built();
        let how = match count {
            1 => "a package does not build".to_owned(),
            count => format!("{count} packages do not build"),
        };
        return Some(match errors.as_str() {
            "" => how,
            errors => format!(
                "the project does not build ({how})\n\n{}",
                cut(errors, BUILD_TAIL)
            ),
        });
    }
    if run.results > 0 {
        return None;
    }
    match code {
        Some(0) => Some("no test matched".to_owned()),
        _ => {
            let other = run.parser.other_output();
            let tail = match (run.tail.trim(), other) {
                ("", other) => other.to_owned(),
                (tail, "") => tail.to_owned(),
                (tail, other) => format!("{tail}\n{other}"),
            };
            Some(failure("go test", code, &tail))
        }
    }
}

/// The command to run: `go` with `args` and then `more`, in the project.
fn start(command: u64, args: &[&str], more: &[String]) -> FromPlugin {
    let mut all: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    all.extend(more.iter().cloned());
    // Without a package, `go test` runs the one in the folder: every package of the project.
    if more.is_empty() && args.first() == Some(&"test") && !args.contains(&"./...") {
        all.push("./...".to_owned());
    }
    FromPlugin::Run {
        request: command,
        program: "go".to_owned(),
        args: all,
        cwd: String::new(),
    }
}

/// The event for a test that ended.
fn finished(run_id: u64, id: String, outcome: &Outcome, packages: &[Package]) -> RunEvent {
    let location = packages
        .iter()
        .find(|package| package.import_path == outcome.package)
        .and_then(|package| failure_location(&outcome.message, package));
    RunEvent::Finished {
        run_id,
        id,
        status: outcome.status,
        duration_ms: outcome.duration_ms,
        message: outcome.message.clone(),
        location,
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

/// Whether `name` is made of what a Go function name is (so it needs no escaping in the
/// regular expression of `-run`).
fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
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
        Refusal::Failed { detail } => format!("go could not be started: {detail}"),
        Refusal::Busy => "too many commands are running".to_owned(),
        Refusal::Denied { capability } => format!("the editor denied {}", capability.name()),
        other => format!("the editor refused: {other:?}"),
    }
}
