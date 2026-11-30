//! The adapter against `go` itself, on the project in `tests/fixture-project`: what the adapter
//! asks the editor to run is run, and what it writes is given back, so the commands and the
//! parsers are tried on the real thing. Skipped when `go` is not installed.

use std::path::{Path, PathBuf};
use std::process::Command;

use trcode_plugin_api::{FromPlugin, Plugin, RunStream, ToPlugin};
use trcode_test_protocol::{
    DiscoverArgs, LocateArgs, LocateReply, Page, RunArgs, RunEvent, Status, from_payload, method,
    to_payload,
};

use crate::GoAdapter;

fn go_is_installed() -> bool {
    Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn project() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixture-project")
}

/// A copy of the fixture project with the `go` line of its `go.mod` changed, so that the build of
/// the tests fails (they use `for range` over an integer, which Go 1.21 does not have).
fn project_that_does_not_build() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in ["fx.go", "fx_test.go"] {
        std::fs::copy(project().join(file), dir.path().join(file)).unwrap();
    }
    std::fs::write(
        dir.path().join("go.mod"),
        "module example.com/fx\n\ngo 1.21\n",
    )
    .unwrap();
    dir
}

/// What a command wrote, and how it ended.
struct Ran {
    command: u64,
    stdout: String,
    stderr: String,
    code: Option<i32>,
}

/// Runs the command a `Run` message asks for, in `folder`.
fn execute(said: &[FromPlugin], folder: &Path) -> Ran {
    let [
        FromPlugin::Run {
            request,
            program,
            args,
            cwd,
        },
    ] = said
    else {
        panic!("not one command: {said:?}");
    };
    assert_eq!(cwd, "");
    let output = Command::new(program)
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap_or_else(|error| panic!("{program} does not start: {error}"));
    Ran {
        command: *request,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code: output.status.code(),
    }
}

/// Gives the adapter what the command wrote, in pieces of 4096 bytes as a pipe gives it.
fn feed(adapter: &mut GoAdapter, ran: &Ran) -> Vec<FromPlugin> {
    let mut said = Vec::new();
    for (stream, text) in [
        (RunStream::Stdout, &ran.stdout),
        (RunStream::Stderr, &ran.stderr),
    ] {
        let chars: Vec<char> = text.chars().collect();
        for piece in chars.chunks(4096) {
            said.extend(adapter.handle(ToPlugin::RunOutput {
                request: ran.command,
                stream,
                text: piece.iter().collect(),
            }));
        }
    }
    said.extend(adapter.handle(ToPlugin::RunDone {
        request: ran.command,
        code: ran.code,
        cancelled: false,
        truncated: false,
    }));
    said
}

fn call(adapter: &mut GoAdapter, request: u64, name: &str, payload: String) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::Call {
        from: "pane".into(),
        request,
        method: name.into(),
        payload,
    })
}

fn payloads(said: &[FromPlugin]) -> Vec<String> {
    said.iter()
        .filter_map(|message| match message {
            FromPlugin::Reply { payload, .. } => Some(payload.clone()),
            _ => None,
        })
        .collect()
}

fn events(said: &[FromPlugin]) -> Vec<RunEvent> {
    payloads(said)
        .iter()
        .map(|payload| from_payload(payload).expect("an event"))
        .collect()
}

fn finished(events: &[RunEvent]) -> Vec<(String, Status)> {
    let mut found: Vec<(String, Status)> = events
        .iter()
        .filter_map(|event| match event {
            RunEvent::Finished { id, status, .. } => Some((id.clone(), *status)),
            _ => None,
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Discovers the tests of `folder` with the real commands: the page the pane gets.
fn discovered(adapter: &mut GoAdapter, folder: &Path) -> Page {
    let args = DiscoverArgs {
        offset: 0,
        limit: 100,
    };
    let said = call(adapter, 1, method::DISCOVER, to_payload(&args));
    let said = feed(adapter, &execute(&said, folder));
    // `go list` has ended; `go test -list` is next (unless `go list` failed, which is the answer).
    let said = match said.as_slice() {
        [FromPlugin::Run { .. }] => feed(adapter, &execute(&said, folder)),
        _ => said,
    };
    from_payload(&payloads(&said)[0]).expect("a page")
}

#[test]
fn the_adapter_lists_and_runs_a_real_project_with_go() {
    if !go_is_installed() {
        eprintln!("go is not installed: skipped");
        return;
    }
    let mut adapter = GoAdapter::default();

    let page = discovered(&mut adapter, &project());

    assert_eq!(page.error, None);
    let ids: Vec<_> = page.tests.iter().map(|test| test.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "example.com/fx TestAdd",
            "example.com/fx TestFails",
            "example.com/fx TestSkipped",
            "example.com/fx TestSub",
            "example.com/fx TestPanics",
            "example.com/fx/inner TestAdd",
        ]
    );
    assert_eq!(page.tests[0].group, "fx");
    assert_eq!(page.tests[5].group, "inner");

    // Run all.
    let args = RunArgs {
        run_id: 1,
        ids: None,
    };
    let said = call(&mut adapter, 2, method::RUN, to_payload(&args));
    let said = feed(&mut adapter, &execute(&said, &project()));
    let told = events(&said);
    assert_eq!(
        finished(&told),
        [
            ("example.com/fx TestAdd".to_owned(), Status::Passed),
            ("example.com/fx TestFails".to_owned(), Status::Failed),
            ("example.com/fx TestPanics".to_owned(), Status::Failed),
            ("example.com/fx TestSkipped".to_owned(), Status::Skipped),
            ("example.com/fx TestSub".to_owned(), Status::Failed),
            ("example.com/fx/inner TestAdd".to_owned(), Status::Passed),
        ]
    );
    assert_eq!(told.last(), Some(&RunEvent::Done { run_id: 1 }));
    let failure = told.iter().find_map(|event| match event {
        RunEvent::Finished {
            id,
            message,
            location,
            ..
        } if id == "example.com/fx TestFails" => Some((message.clone(), location.clone())),
        _ => None,
    });
    let (message, location) = failure.expect("TestFails ended");
    assert!(message.contains("got 2, want 3"), "{message}");
    let location = location.expect("where it failed");
    assert_eq!((location.path.as_str(), location.line), ("fx_test.go", 12));
    // The panic goes to the line of the test in the trace, not to the standard library.
    let panic = told.iter().find_map(|event| match event {
        RunEvent::Finished { id, location, .. } if id == "example.com/fx TestPanics" => {
            location.clone()
        }
        _ => None,
    });
    assert_eq!(
        panic.map(|place| (place.path, place.line)),
        Some(("fx_test.go".to_owned(), 28))
    );

    // Run one test: the one of the same name in the other package runs too and is not told.
    let args = RunArgs {
        run_id: 2,
        ids: Some(vec!["example.com/fx/inner TestAdd".to_owned()]),
    };
    let said = call(&mut adapter, 3, method::RUN, to_payload(&args));
    let said = feed(&mut adapter, &execute(&said, &project()));
    assert_eq!(
        finished(&events(&said)),
        [("example.com/fx/inner TestAdd".to_owned(), Status::Passed)]
    );
}

#[test]
fn a_project_that_does_not_build_is_told_with_the_words_of_the_compiler() {
    if !go_is_installed() {
        eprintln!("go is not installed: skipped");
        return;
    }
    let broken = project_that_does_not_build();
    let mut adapter = GoAdapter::default();

    // The list has no tests, and says why.
    let page = discovered(&mut adapter, broken.path());
    assert_eq!(page.total, 0);
    let error = page.error.expect("why the list is empty");
    assert!(error.contains("go test -list ended with 1"), "{error}");

    // A run says the project does not build.
    let args = RunArgs {
        run_id: 1,
        ids: None,
    };
    let said = call(&mut adapter, 2, method::RUN, to_payload(&args));
    let said = feed(&mut adapter, &execute(&said, broken.path()));
    let told = events(&said);
    let message = told
        .iter()
        .find_map(|event| match event {
            RunEvent::Error { message, .. } => Some(message.clone()),
            _ => None,
        })
        .expect("an error");
    assert!(
        message.starts_with("the project does not build"),
        "{message}"
    );
    assert!(message.contains("go1.22"), "{message}");
}

#[test]
fn a_folder_that_is_no_go_project_says_so() {
    if !go_is_installed() {
        eprintln!("go is not installed: skipped");
        return;
    }
    let empty = tempfile::tempdir().unwrap();
    let mut adapter = GoAdapter::default();

    let page = discovered(&mut adapter, empty.path());

    let error = page.error.expect("why");
    assert!(error.contains("go list ended with 1"), "{error}");
    assert!(error.contains("main module"), "{error}");
}

#[test]
fn the_code_of_a_test_is_found_by_grep_in_the_real_project() {
    let grep_works = Command::new("grep")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if !go_is_installed() || !grep_works {
        eprintln!("go or grep is not installed: skipped");
        return;
    }
    let mut adapter = GoAdapter::default();
    discovered(&mut adapter, &project());

    let args = LocateArgs {
        id: "example.com/fx/inner TestAdd".into(),
    };
    let said = call(&mut adapter, 9, method::LOCATE, to_payload(&args));
    let said = feed(&mut adapter, &execute(&said, &project()));

    let reply: LocateReply = from_payload(&payloads(&said)[0]).expect("a reply");
    let place = reply.location.expect("found");
    assert_eq!(place.path, "inner/inner_test.go");
    assert_eq!(place.line, 6);
}
