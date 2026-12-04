//! The adapter against `pytest` itself, on the project in `tests/fixture-project`: what the adapter
//! asks the editor to run is run, and what it writes is given back, so the commands and the parsers
//! are tried on the real thing. Skipped when `python3 -m pytest` is not there (`TRCODE_TEST_PYTHON`
//! names another interpreter, such as one of a virtualenv).

use std::path::{Path, PathBuf};
use std::process::Command;

use trcode_plugin_api::{FromPlugin, Plugin, RunStream, ToPlugin};
use trcode_test_protocol::{
    DiscoverArgs, LocateArgs, LocateReply, Page, RunArgs, RunEvent, Status, from_payload, method,
    to_payload,
};

use crate::PythonAdapter;

fn python() -> String {
    std::env::var("TRCODE_TEST_PYTHON").unwrap_or_else(|_| "python3".to_owned())
}

fn pytest_is_installed() -> bool {
    Command::new(python())
        .args(["-m", "pytest", "--version"])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn project() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixture-project")
}

/// What a command wrote, and how it ended.
struct Ran {
    command: u64,
    stdout: String,
    stderr: String,
    code: Option<i32>,
}

/// Runs the command a `Run` message asks for, in `folder`, with the interpreter of this machine.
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
    let program = match program.as_str() {
        "python3" => python(),
        other => other.to_owned(),
    };
    let output = Command::new(program)
        .args(args)
        .current_dir(folder)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .unwrap();
    Ran {
        command: *request,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code: output.status.code(),
    }
}

/// Gives what a command wrote back to the adapter, and says it ended; everything the adapter
/// said on the way, in order.
fn answer(adapter: &mut PythonAdapter, ran: Ran) -> Vec<FromPlugin> {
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

fn call(adapter: &mut PythonAdapter, name: &str, payload: String) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::Call {
        from: "test-ui".into(),
        request: 1,
        method: name.into(),
        payload,
    })
}

fn page(said: &[FromPlugin]) -> Page {
    let [FromPlugin::Reply { payload, .. }] = said else {
        panic!("{said:?}")
    };
    from_payload(payload).unwrap()
}

fn listed() -> PythonAdapter {
    let mut adapter = PythonAdapter::default();
    let said = call(
        &mut adapter,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    );
    let ran = execute(&said, &project());
    assert!(!page(&answer(&mut adapter, ran)).tests.is_empty());
    adapter
}

#[test]
fn the_tests_of_a_real_project_are_listed_by_pytest_even_with_a_file_that_does_not_import() {
    if !pytest_is_installed() {
        return;
    }
    let mut adapter = PythonAdapter::default();
    let said = call(
        &mut adapter,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    );

    let listed = page(&answer(&mut adapter, execute(&said, &project())));

    assert_eq!(listed.error, None);
    assert_eq!(listed.total, 10);
    assert!(
        listed
            .tests
            .iter()
            .any(|test| test.name == "test_params[x y-z-x yz]")
    );
    assert!(
        listed
            .tests
            .iter()
            .any(|test| test.name == "TestGroup::test_raises")
    );
}

#[test]
fn a_real_run_tells_each_test_how_it_ended_with_the_message_of_those_that_failed() {
    if !pytest_is_installed() {
        return;
    }
    let mut adapter = listed();
    let args = RunArgs {
        run_id: 5,
        ids: None,
    };
    let said = call(&mut adapter, method::RUN, to_payload(&args));

    let told = answer(&mut adapter, execute(&said, &project()));

    let events: Vec<RunEvent> = told
        .iter()
        .map(|message| match message {
            FromPlugin::Reply { payload, .. } => from_payload(payload).unwrap(),
            other => panic!("{other:?}"),
        })
        .collect();
    let status_of = |id: &str| {
        events.iter().find_map(|event| match event {
            RunEvent::Finished {
                id: found, status, ..
            } if found == id => Some(*status),
            _ => None,
        })
    };
    assert_eq!(
        status_of("tests/test_calc.py::test_add"),
        Some(Status::Passed)
    );
    assert_eq!(
        status_of("tests/test_calc.py::test_add_fails"),
        Some(Status::Failed)
    );
    assert_eq!(
        status_of("tests/test_calc.py::test_params[x y-z-x yz]"),
        Some(Status::Passed)
    );
    assert_eq!(
        status_of("tests/test_calc.py::test_skipped"),
        Some(Status::Skipped)
    );
    assert_eq!(
        status_of("tests/test_calc.py::test_error_in_setup"),
        Some(Status::Failed)
    );
    let message = events.iter().find_map(|event| match event {
        RunEvent::Finished {
            id,
            message,
            location,
            ..
        } if id.ends_with("::test_add_fails") => Some((message.clone(), location.clone())),
        _ => None,
    });
    let (message, location) = message.unwrap();
    assert!(message.contains("assert 3 == 4"), "{message}");
    assert_eq!(location.unwrap().line, 10);
    // The file that does not import is said, and the others ran.
    assert!(events.iter().any(
        |event| matches!(event, RunEvent::Error { message, .. } if message.contains("not_a_module"))
    ));
    assert!(matches!(events.last(), Some(RunEvent::Done { run_id: 5 })));
}

#[test]
fn a_real_run_of_one_test_by_its_node_id_runs_only_it() {
    if !pytest_is_installed() {
        return;
    }
    let mut adapter = listed();
    let id = "tests/test_calc.py::test_params[x y-z-x yz]";
    let args = RunArgs {
        run_id: 6,
        ids: Some(vec![id.to_owned()]),
    };
    let said = call(&mut adapter, method::RUN, to_payload(&args));

    let told = answer(&mut adapter, execute(&said, &project()));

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
fn the_code_of_a_real_test_is_found_with_grep() {
    if !pytest_is_installed() || Command::new("grep").arg("--version").output().is_err() {
        return;
    }
    let mut adapter = listed();
    let args = LocateArgs {
        id: "tests/test_calc.py::TestGroup::test_method".to_owned(),
    };
    let said = call(&mut adapter, method::LOCATE, to_payload(&args));

    let told = answer(&mut adapter, execute(&said, &project()));

    let [FromPlugin::Reply { payload, .. }] = told.as_slice() else {
        panic!("{told:?}")
    };
    let reply: LocateReply = from_payload(payload).unwrap();
    let place = reply.location.unwrap();
    assert_eq!(
        (place.path.as_str(), place.line),
        ("tests/test_calc.py", 29)
    );
}
