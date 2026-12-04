//! The adapter against `dotnet test` itself, on the project in `tests/fixture-project` (xunit): what
//! the adapter asks the editor to run is run, and what it writes is given back, so the commands and
//! the parsers are tried on the real thing. Skipped when `dotnet` is not installed.

use std::path::{Path, PathBuf};
use std::process::Command;

use trcode_plugin_api::{FromPlugin, Plugin, RunStream, ToPlugin};
use trcode_test_protocol::{
    DiscoverArgs, LocateArgs, LocateReply, Page, RunArgs, RunEvent, Status, from_payload, method,
    to_payload,
};

use crate::CSharpAdapter;

fn dotnet_is_installed() -> bool {
    Command::new("dotnet")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn fixture_project() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixture-project")
}

/// A copy of the project in a folder of its own: the tests run at the same time, and two builds
/// of one folder get in each other's way.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in ["Calc.cs", "CalcTests.cs", "Fx.Tests.csproj"] {
        std::fs::copy(fixture_project().join(file), dir.path().join(file)).unwrap();
    }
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
            ..
        },
    ] = said
    else {
        panic!("not one command: {said:?}");
    };
    let output = Command::new(program)
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    Ran {
        command: *request,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code: output.status.code(),
    }
}

/// Gives what a command wrote back to the adapter, and says it ended; everything the adapter said
/// on the way, in order.
fn answer(adapter: &mut CSharpAdapter, ran: Ran) -> Vec<FromPlugin> {
    let mut said = Vec::new();
    for (stream, text) in [
        (RunStream::Stdout, ran.stdout),
        (RunStream::Stderr, ran.stderr),
    ] {
        if !text.is_empty() {
            said.extend(adapter.handle(ToPlugin::RunOutput {
                request: ran.command,
                stream,
                text,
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

fn call(adapter: &mut CSharpAdapter, name: &str, payload: String) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::Call {
        from: "test-ui".into(),
        request: 1,
        method: name.into(),
        payload,
    })
}

/// Lists the tests of the fixture project the way the editor would run the commands: `pwd`, then
/// `dotnet test --list-tests`.
fn list(adapter: &mut CSharpAdapter, folder: &Path) -> Page {
    let said = call(
        adapter,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    );
    let told = answer(adapter, execute(&said, folder));
    let page = match told.as_slice() {
        [FromPlugin::Run { .. }] => answer(adapter, execute(&told, folder)),
        other => other.to_vec(),
    };
    let [FromPlugin::Reply { payload, .. }] = page.as_slice() else {
        panic!("{page:?}");
    };
    from_payload(payload).unwrap()
}

fn listed(folder: &Path) -> CSharpAdapter {
    let mut adapter = CSharpAdapter::default();
    assert!(!list(&mut adapter, folder).tests.is_empty());
    adapter
}

#[test]
fn the_tests_of_a_real_project_are_listed_by_dotnet() {
    if !dotnet_is_installed() {
        return;
    }
    let mut adapter = CSharpAdapter::default();

    let folder = project();
    let page = list(&mut adapter, folder.path());

    assert_eq!(page.error, None);
    assert_eq!(page.total, 7);
    assert!(
        page.tests
            .iter()
            .any(|test| test.id == "Fx.Tests.CalcTests.Add_theory(a: 2, b: 2, want: 5)")
    );
    assert!(
        page.tests
            .iter()
            .any(|test| test.group == "Fx.Tests.Inner+Deeper")
    );
}

#[test]
fn a_real_run_tells_each_test_how_it_ended_with_the_message_and_place_of_those_that_failed() {
    if !dotnet_is_installed() {
        return;
    }
    let folder = project();
    let mut adapter = listed(folder.path());
    let args = RunArgs {
        run_id: 5,
        ids: None,
    };
    let said = call(&mut adapter, method::RUN, to_payload(&args));

    let told = answer(&mut adapter, execute(&said, folder.path()));

    let events: Vec<RunEvent> = told
        .iter()
        .map(|message| match message {
            FromPlugin::Reply { payload, .. } => from_payload(payload).unwrap(),
            other => panic!("{other:?}"),
        })
        .collect();
    let finished = |id: &str| {
        events.iter().find_map(|event| match event {
            RunEvent::Finished {
                id: found,
                status,
                message,
                location,
                ..
            } if found == id => Some((*status, message.clone(), location.clone())),
            _ => None,
        })
    };
    assert_eq!(
        finished("Fx.Tests.CalcTests.Add_works").unwrap().0,
        Status::Passed
    );
    assert_eq!(
        finished("Fx.Tests.Inner+Deeper.Nested_works").unwrap().0,
        Status::Passed
    );
    assert_eq!(
        finished("Fx.Tests.CalcTests.Skipped_one").unwrap().0,
        Status::Skipped
    );
    let (status, message, location) =
        finished("Fx.Tests.CalcTests.Add_theory(a: 2, b: 2, want: 5)").unwrap();
    assert_eq!(status, Status::Failed);
    assert!(message.contains("Expected: 5"), "{message}");
    let place = location.unwrap();
    assert_eq!((place.path.as_str(), place.line), ("CalcTests.cs", 22));
    assert!(
        finished("Fx.Tests.CalcTests.Throws_one")
            .unwrap()
            .1
            .contains("boom")
    );
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, RunEvent::Error { .. })),
        "{events:?}"
    );
    assert!(matches!(events.last(), Some(RunEvent::Done { run_id: 5 })));
}

#[test]
fn a_real_run_of_one_test_by_its_name_runs_only_it() {
    if !dotnet_is_installed() {
        return;
    }
    let folder = project();
    let mut adapter = listed(folder.path());
    let id = "Fx.Tests.CalcTests.Add_works";
    let args = RunArgs {
        run_id: 6,
        ids: Some(vec![id.to_owned()]),
    };
    let said = call(&mut adapter, method::RUN, to_payload(&args));

    let told = answer(&mut adapter, execute(&said, folder.path()));

    let finished: Vec<(String, Status)> = told
        .iter()
        .filter_map(|message| match message {
            FromPlugin::Reply { payload, .. } => match from_payload(payload) {
                Some(RunEvent::Finished { id, status, .. }) => Some((id, status)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(finished, [(id.to_owned(), Status::Passed)]);
}

#[test]
fn a_real_filter_by_the_name_of_a_theory_runs_its_rows_and_tells_the_one_asked_for() {
    if !dotnet_is_installed() {
        return;
    }
    let folder = project();
    let mut adapter = listed(folder.path());
    let id = "Fx.Tests.CalcTests.Add_theory(a: 2, b: 2, want: 5)";
    let args = RunArgs {
        run_id: 6,
        ids: Some(vec![id.to_owned()]),
    };
    let said = call(&mut adapter, method::RUN, to_payload(&args));

    let told = answer(&mut adapter, execute(&said, folder.path()));

    let finished: Vec<(String, Status)> = told
        .iter()
        .filter_map(|message| match message {
            FromPlugin::Reply { payload, .. } => match from_payload(payload) {
                Some(RunEvent::Finished { id, status, .. }) => Some((id, status)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(finished, [(id.to_owned(), Status::Failed)]);
}

#[test]
fn the_code_of_a_real_test_is_found_with_grep() {
    if !dotnet_is_installed() || Command::new("grep").arg("--version").output().is_err() {
        return;
    }
    let folder = project();
    let mut adapter = listed(folder.path());
    let args = LocateArgs {
        id: "Fx.Tests.CalcTests.Add_works".to_owned(),
    };
    let said = call(&mut adapter, method::LOCATE, to_payload(&args));

    let told = answer(&mut adapter, execute(&said, folder.path()));

    let [FromPlugin::Reply { payload, .. }] = told.as_slice() else {
        panic!("{told:?}")
    };
    let reply: LocateReply = from_payload(payload).unwrap();
    let place = reply.location.unwrap();
    assert_eq!((place.path.as_str(), place.line), ("CalcTests.cs", 6));
}
