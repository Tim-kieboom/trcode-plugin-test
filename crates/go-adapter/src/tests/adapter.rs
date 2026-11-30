use trcode_plugin_api::{FromPlugin, Plugin, Refusal, RunStream, ToPlugin};
use trcode_test_protocol::{
    DebugArgs, DebugReply, DiscoverArgs, LocateArgs, LocateReply, Location, Page, RunArgs,
    RunEvent, Status, from_payload, method, to_payload,
};

use super::fixture;
use crate::GoAdapter;

const PANE: &str = "test-ui";

fn call(adapter: &mut GoAdapter, request: u64, name: &str, payload: String) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::Call {
        from: PANE.into(),
        request,
        method: name.into(),
        payload,
    })
}

fn discover(adapter: &mut GoAdapter, request: u64, offset: usize, limit: usize) -> Vec<FromPlugin> {
    let args = DiscoverArgs { offset, limit };
    call(adapter, request, method::DISCOVER, to_payload(&args))
}

fn run(
    adapter: &mut GoAdapter,
    request: u64,
    run_id: u64,
    ids: Option<&[&str]>,
) -> Vec<FromPlugin> {
    let args = RunArgs {
        run_id,
        ids: ids.map(|ids| ids.iter().map(|id| (*id).to_owned()).collect()),
    };
    call(adapter, request, method::RUN, to_payload(&args))
}

fn output(adapter: &mut GoAdapter, command: u64, stream: RunStream, text: &str) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::RunOutput {
        request: command,
        stream,
        text: text.into(),
    })
}

fn done(adapter: &mut GoAdapter, command: u64, code: Option<i32>) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::RunDone {
        request: command,
        code,
        cancelled: false,
        truncated: false,
    })
}

/// The command a message asks the editor to run: its number, the program and the arguments.
fn command(said: &[FromPlugin]) -> (u64, &str, Vec<&str>) {
    match said {
        [
            FromPlugin::Run {
                request,
                program,
                args,
                cwd,
            },
        ] => {
            assert_eq!(cwd, "", "in the project");
            (*request, program, args.iter().map(String::as_str).collect())
        }
        other => panic!("not one command: {other:?}"),
    }
}

fn payloads(said: &[FromPlugin]) -> Vec<(u64, String, bool)> {
    said.iter()
        .map(|message| match message {
            FromPlugin::Reply {
                to,
                request,
                payload,
                last,
            } => {
                assert_eq!(to, PANE);
                (*request, payload.clone(), *last)
            }
            other => panic!("not a reply: {other:?}"),
        })
        .collect()
}

fn page(said: &[FromPlugin]) -> Page {
    match payloads(said).as_slice() {
        [(_, payload, true)] => from_payload(payload).expect("a page"),
        other => panic!("not one last reply: {other:?}"),
    }
}

fn run_events(said: &[FromPlugin]) -> Vec<RunEvent> {
    payloads(said)
        .into_iter()
        .map(|(_, payload, _)| from_payload(&payload).expect("a run event"))
        .collect()
}

/// An adapter that has listed the fixture project: the two commands run and answered.
fn listed() -> GoAdapter {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);
    output(
        &mut adapter,
        packages,
        RunStream::Stdout,
        &fixture("go_list.txt"),
    );
    let said = done(&mut adapter, packages, Some(0));
    let (tests, ..) = command(&said);
    output(
        &mut adapter,
        tests,
        RunStream::Stdout,
        &fixture("test_list.txt"),
    );
    let said = done(&mut adapter, tests, Some(0));
    assert_eq!(page(&said).total, 6);
    adapter
}

// --- discovery ---

#[test]
fn the_first_page_asks_go_where_the_packages_are_and_says_nothing_until_it_has_the_tests() {
    let mut adapter = GoAdapter::default();

    let said = discover(&mut adapter, 1, 0, 100);

    let (packages, program, args) = command(&said);
    assert_eq!(program, "go");
    assert_eq!(&args[..2], ["list", "-f"]);
    assert_eq!(args[3], "./...");

    // The packages are known: the tests are asked for, and still nothing is said.
    output(
        &mut adapter,
        packages,
        RunStream::Stdout,
        &fixture("go_list.txt"),
    );
    let said = done(&mut adapter, packages, Some(0));
    let (_, program, args) = command(&said);
    assert_eq!(program, "go");
    assert_eq!(args, ["test", "-list", "^Test", "./..."]);
}

#[test]
fn when_the_list_is_there_the_caller_gets_the_first_page_and_the_pages_after_come_from_it() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 7, 0, 4);
    let (packages, ..) = command(&said);
    output(
        &mut adapter,
        packages,
        RunStream::Stdout,
        &fixture("go_list.txt"),
    );
    let said = done(&mut adapter, packages, Some(0));
    let (tests, ..) = command(&said);
    output(
        &mut adapter,
        tests,
        RunStream::Stdout,
        &fixture("test_list.txt"),
    );

    let said = done(&mut adapter, tests, Some(0));

    assert_eq!(payloads(&said)[0].0, 7, "the answer is to its call");
    let first = page(&said);
    assert_eq!((first.offset, first.total, first.tests.len()), (0, 6, 4));
    assert_eq!(first.error, None);
    assert_eq!(first.tests[0].id, "example.com/fx TestAdd");
    assert_eq!(first.tests[0].name, "TestAdd");
    assert_eq!(first.tests[0].group, "fx");

    let second = page(&discover(&mut adapter, 8, 4, 4));
    assert_eq!((second.offset, second.tests.len()), (4, 2));
    assert_eq!(second.tests[1].id, "example.com/fx/inner TestAdd");
    assert_eq!(second.tests[1].group, "inner");
}

#[test]
fn two_tests_of_one_name_in_two_packages_are_two_tests() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);
    output(
        &mut adapter,
        packages,
        RunStream::Stdout,
        &fixture("go_list.txt"),
    );
    let said = done(&mut adapter, packages, Some(0));
    let (tests, ..) = command(&said);
    output(
        &mut adapter,
        tests,
        RunStream::Stdout,
        &fixture("test_list.txt"),
    );

    let all = page(&done(&mut adapter, tests, Some(0))).tests;

    let adds: Vec<_> = all.iter().filter(|test| test.name == "TestAdd").collect();
    assert_eq!(adds.len(), 2);
    assert_ne!(adds[0].id, adds[1].id);
    assert_ne!(adds[0].group, adds[1].group);
}

#[test]
fn a_second_first_page_while_the_list_is_made_waits_for_the_same_list() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);

    assert_eq!(discover(&mut adapter, 2, 0, 100), []);
    output(
        &mut adapter,
        packages,
        RunStream::Stdout,
        &fixture("go_list.txt"),
    );
    let said = done(&mut adapter, packages, Some(0));
    let (tests, ..) = command(&said);
    output(
        &mut adapter,
        tests,
        RunStream::Stdout,
        &fixture("test_list.txt"),
    );
    let said = done(&mut adapter, tests, Some(0));

    let answers = payloads(&said);
    assert_eq!(answers.iter().map(|a| a.0).collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn go_list_that_fails_says_why_there_are_no_tests() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);
    output(
        &mut adapter,
        packages,
        RunStream::Stderr,
        "go: go.mod file not found in current directory or any parent directory\n",
    );

    let said = done(&mut adapter, packages, Some(1));

    let page = page(&said);
    assert_eq!(page.total, 0);
    let error = page.error.expect("why");
    assert!(error.contains("go list ended with 1"), "{error}");
    assert!(error.contains("go.mod file not found"), "{error}");
}

#[test]
fn a_package_that_does_not_build_leaves_the_tests_of_the_others() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);
    output(
        &mut adapter,
        packages,
        RunStream::Stdout,
        &fixture("go_list.txt"),
    );
    let said = done(&mut adapter, packages, Some(0));
    let (tests, ..) = command(&said);
    output(
        &mut adapter,
        tests,
        RunStream::Stdout,
        &fixture("test_list_build_failed.txt"),
    );

    let said = done(&mut adapter, tests, Some(1));

    let page = page(&said);
    assert_eq!(page.error, None);
    assert_eq!(page.total, 1);
    assert_eq!(page.tests[0].id, "example.com/fx/inner TestAdd");
}

#[test]
fn when_every_package_fails_to_build_the_error_is_what_go_wrote() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);
    output(
        &mut adapter,
        packages,
        RunStream::Stdout,
        &fixture("go_list.txt"),
    );
    let said = done(&mut adapter, packages, Some(0));
    let (tests, ..) = command(&said);
    output(
        &mut adapter,
        tests,
        RunStream::Stdout,
        "FAIL\texample.com/fx [build failed]\n",
    );
    output(
        &mut adapter,
        tests,
        RunStream::Stderr,
        "# example.com/fx\nfx.go:3:1: syntax error\n",
    );

    let said = done(&mut adapter, tests, Some(1));

    let error = page(&said).error.expect("why");
    assert!(error.contains("syntax error"), "{error}");
}

#[test]
fn a_cancelled_list_stops_the_command_when_nobody_waits_for_it_any_more() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);

    let said = adapter.handle(ToPlugin::CallCancelled {
        from: PANE.into(),
        request: 1,
    });

    assert!(matches!(said.as_slice(), [FromPlugin::RunCancel { request }] if *request == packages));
    assert_eq!(done(&mut adapter, packages, None), []);
}

#[test]
fn an_untrusted_folder_is_the_reason_the_list_is_empty() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);

    let said = adapter.handle(ToPlugin::Refused {
        request: packages,
        reason: Refusal::Untrusted,
    });

    let error = page(&said).error.expect("why");
    assert!(error.contains("not trusted"), "{error}");
}

#[test]
fn go_that_cannot_be_started_is_said() {
    let mut adapter = GoAdapter::default();
    let said = discover(&mut adapter, 1, 0, 100);
    let (packages, ..) = command(&said);

    let said = adapter.handle(ToPlugin::Refused {
        request: packages,
        reason: Refusal::Failed {
            detail: "No such file".into(),
        },
    });

    let error = page(&said).error.expect("why");
    assert!(error.contains("go could not be started"), "{error}");
}

// --- running ---

fn started(events: &[RunEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            RunEvent::Started { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect()
}

fn finished(events: &[RunEvent]) -> Vec<(String, Status)> {
    events
        .iter()
        .filter_map(|event| match event {
            RunEvent::Finished { id, status, .. } => Some((id.clone(), *status)),
            _ => None,
        })
        .collect()
}

#[test]
fn run_all_runs_every_package_with_no_cache_and_tells_each_test_as_it_ends() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 3, None);
    let (go, program, args) = command(&said);
    assert_eq!(program, "go");
    assert_eq!(args, ["test", "-json", "-count=1", "./..."]);

    let said = output(&mut adapter, go, RunStream::Stdout, &fixture("run.jsonl"));
    let mut events = run_events(&said);
    events.extend(run_events(&done(&mut adapter, go, Some(1))));

    assert!(events.iter().all(|event| event.run_id() == Some(3)));
    assert_eq!(
        finished(&events),
        [
            ("example.com/fx TestAdd".to_owned(), Status::Passed),
            ("example.com/fx TestFails".to_owned(), Status::Failed),
            ("example.com/fx TestSkipped".to_owned(), Status::Skipped),
            ("example.com/fx TestSub".to_owned(), Status::Failed),
            ("example.com/fx/inner TestAdd".to_owned(), Status::Passed),
            ("example.com/fx TestPanics".to_owned(), Status::Failed),
        ]
    );
    assert_eq!(started(&events).len(), 6);
    assert_eq!(events.last(), Some(&RunEvent::Done { run_id: 3 }));
    // Tests that failed are no error of the run.
    assert!(!events.iter().any(|e| matches!(e, RunEvent::Error { .. })));
}

#[test]
fn only_the_last_reply_of_a_run_is_the_last() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 1, None);
    let (go, ..) = command(&said);
    let mut said = output(&mut adapter, go, RunStream::Stdout, &fixture("run.jsonl"));
    said.extend(done(&mut adapter, go, Some(1)));

    let lasts: Vec<bool> = payloads(&said).iter().map(|reply| reply.2).collect();

    assert_eq!(lasts.iter().filter(|last| **last).count(), 1);
    assert_eq!(lasts.last(), Some(&true));
}

#[test]
fn a_test_that_failed_says_where_in_its_file() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 1, None);
    let (go, ..) = command(&said);

    let said = output(&mut adapter, go, RunStream::Stdout, &fixture("run.jsonl"));

    let events = run_events(&said);
    let failed = events
        .iter()
        .find_map(|event| match event {
            RunEvent::Finished {
                id,
                location,
                message,
                ..
            } if id == "example.com/fx TestFails" => Some((location.clone(), message.clone())),
            _ => None,
        })
        .expect("the test ended");
    assert_eq!(
        failed.0,
        Some(Location {
            path: "fx_test.go".into(),
            line: 12,
            column: 0
        })
    );
    assert!(failed.1.contains("got 2, want 3"), "{}", failed.1);
}

#[test]
fn a_panic_goes_to_the_line_of_the_test_in_the_trace() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 1, None);
    let (go, ..) = command(&said);

    let said = output(&mut adapter, go, RunStream::Stdout, &fixture("run.jsonl"));

    let place = run_events(&said).into_iter().find_map(|event| match event {
        RunEvent::Finished { id, location, .. } if id == "example.com/fx TestPanics" => location,
        _ => None,
    });
    assert_eq!(
        place.map(|place| (place.path, place.line)),
        Some(("fx_test.go".into(), 28))
    );
}

#[test]
fn a_selected_test_is_run_by_name_in_its_package_and_only_it_is_told() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 4, Some(&["example.com/fx TestAdd"]));
    let (go, program, args) = command(&said);
    assert_eq!(program, "go");
    assert_eq!(
        args,
        [
            "test",
            "-json",
            "-count=1",
            "-run",
            "^(TestAdd)$",
            "example.com/fx"
        ]
    );

    // The test of the same name in the other package runs too (`-run` is for every package)
    // and is not told.
    let said = output(&mut adapter, go, RunStream::Stdout, &fixture("run.jsonl"));
    let events = run_events(&said);

    assert_eq!(started(&events), ["example.com/fx TestAdd"]);
    assert_eq!(
        finished(&events),
        [("example.com/fx TestAdd".to_owned(), Status::Passed)]
    );
}

#[test]
fn several_selected_tests_share_one_command() {
    let mut adapter = listed();
    let ids = [
        "example.com/fx TestAdd",
        "example.com/fx TestFails",
        "example.com/fx/inner TestAdd",
    ];

    let said = run(&mut adapter, 10, 4, Some(&ids));

    let (_, _, args) = command(&said);
    assert_eq!(
        args,
        [
            "test",
            "-json",
            "-count=1",
            "-run",
            "^(TestAdd|TestFails)$",
            "example.com/fx",
            "example.com/fx/inner"
        ]
    );
}

#[test]
fn a_test_the_last_list_did_not_make_is_not_run() {
    let mut adapter = listed();

    let said = run(
        &mut adapter,
        10,
        4,
        Some(&["example.com/fx TestGone", "nonsense"]),
    );

    let events = run_events(&said);
    assert!(
        matches!(&events[0], RunEvent::Error { message, .. } if message.contains("none of the tests"))
    );
    assert_eq!(events[1], RunEvent::Done { run_id: 4 });
}

#[test]
fn a_run_where_a_package_does_not_build_says_what_the_compiler_said() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 5, None);
    let (go, ..) = command(&said);
    output(
        &mut adapter,
        go,
        RunStream::Stdout,
        &fixture("run_build_failed.jsonl"),
    );

    let said = done(&mut adapter, go, Some(1));

    let events = run_events(&said);
    let RunEvent::Error { message, .. } = &events[0] else {
        panic!("not an error: {events:?}");
    };
    assert!(
        message.starts_with("the project does not build"),
        "{message}"
    );
    assert!(message.contains("cannot range over b.N"), "{message}");
    assert_eq!(events.last(), Some(&RunEvent::Done { run_id: 5 }));
}

#[test]
fn a_run_that_ran_nothing_and_ended_well_says_no_test_matched() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 5, None);
    let (go, ..) = command(&said);
    output(
        &mut adapter,
        go,
        RunStream::Stdout,
        "{\"Action\":\"start\",\"Package\":\"p\"}\n",
    );

    let said = done(&mut adapter, go, Some(0));

    let events = run_events(&said);
    assert!(matches!(&events[0], RunEvent::Error { message, .. } if message == "no test matched"));
}

#[test]
fn a_run_that_ran_nothing_says_what_go_wrote() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 5, None);
    let (go, ..) = command(&said);
    output(
        &mut adapter,
        go,
        RunStream::Stderr,
        "go: updates to go.mod needed\n",
    );

    let said = done(&mut adapter, go, Some(1));

    let events = run_events(&said);
    let RunEvent::Error { message, .. } = &events[0] else {
        panic!("not an error: {events:?}");
    };
    assert!(message.contains("go test ended with 1"), "{message}");
    assert!(message.contains("updates to go.mod needed"), "{message}");
}

#[test]
fn a_cancelled_run_stops_the_command_and_what_it_still_writes_is_dropped() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 6, None);
    let (go, ..) = command(&said);

    let said = adapter.handle(ToPlugin::CallCancelled {
        from: PANE.into(),
        request: 10,
    });

    assert!(matches!(said.as_slice(), [FromPlugin::RunCancel { request }] if *request == go));
    assert_eq!(
        output(&mut adapter, go, RunStream::Stdout, &fixture("run.jsonl")),
        []
    );
    assert_eq!(done(&mut adapter, go, None), []);
}

#[test]
fn an_untrusted_folder_ends_a_run_with_the_reason() {
    let mut adapter = listed();
    let said = run(&mut adapter, 10, 7, None);
    let (go, ..) = command(&said);

    let said = adapter.handle(ToPlugin::Refused {
        request: go,
        reason: Refusal::Untrusted,
    });

    let events = run_events(&said);
    assert!(
        matches!(&events[0], RunEvent::Error { message, .. } if message.contains("not trusted"))
    );
    assert_eq!(events[1], RunEvent::Done { run_id: 7 });
}

// --- the code of a test, and debugging ---

fn located(said: &[FromPlugin]) -> LocateReply {
    match payloads(said).as_slice() {
        [(_, payload, true)] => from_payload(payload).expect("a locate reply"),
        other => panic!("not one last reply: {other:?}"),
    }
}

#[test]
fn the_code_of_a_test_is_found_with_grep_and_the_file_in_its_package_is_best() {
    let mut adapter = listed();
    let args = LocateArgs {
        id: "example.com/fx/inner TestAdd".into(),
    };
    let said = call(&mut adapter, 20, method::LOCATE, to_payload(&args));
    let (grep, program, args) = command(&said);
    assert_eq!(program, "grep");
    assert_eq!(
        args,
        [
            "-rnF",
            "-I",
            "--exclude-dir=vendor",
            "--exclude-dir=.git",
            "-e",
            "func TestAdd(",
            "."
        ]
    );

    output(
        &mut adapter,
        grep,
        RunStream::Stdout,
        "./fx_test.go:5:func TestAdd(t *testing.T) {\n./inner/inner_test.go:6:func TestAdd(t *testing.T) {\n",
    );
    let said = done(&mut adapter, grep, Some(0));

    let reply = located(&said);
    assert_eq!(
        reply.location,
        Some(Location {
            path: "inner/inner_test.go".into(),
            line: 6,
            column: 0
        })
    );
    assert_eq!(reply.error, None);
}

#[test]
fn a_test_that_is_not_found_has_no_place_and_no_error() {
    let mut adapter = listed();
    let args = LocateArgs {
        id: "example.com/fx TestAdd".into(),
    };
    let said = call(&mut adapter, 20, method::LOCATE, to_payload(&args));
    let (grep, ..) = command(&said);

    let said = done(&mut adapter, grep, Some(1));

    assert_eq!(located(&said), LocateReply::default());
}

#[test]
fn a_test_the_list_did_not_make_is_not_looked_for() {
    let mut adapter = listed();
    let args = LocateArgs {
        id: "example.com/fx TestGone".into(),
    };

    let said = call(&mut adapter, 20, method::LOCATE, to_payload(&args));

    assert_eq!(located(&said), LocateReply::default());
}

#[test]
fn a_system_without_grep_says_so() {
    let mut adapter = listed();
    let args = LocateArgs {
        id: "example.com/fx TestAdd".into(),
    };
    let said = call(&mut adapter, 20, method::LOCATE, to_payload(&args));
    let (grep, ..) = command(&said);

    let said = adapter.handle(ToPlugin::Refused {
        request: grep,
        reason: Refusal::Failed {
            detail: "not found".into(),
        },
    });

    let error = located(&said).error.expect("why");
    assert!(error.contains("needs grep"), "{error}");
}

#[test]
fn a_go_test_cannot_be_debugged_and_the_answer_says_so_without_a_reason() {
    let mut adapter = listed();
    let args = DebugArgs {
        id: "example.com/fx TestAdd".into(),
    };

    let said = call(&mut adapter, 30, method::DEBUG, to_payload(&args));

    let answer: DebugReply = match payloads(&said).as_slice() {
        [(_, payload, true)] => from_payload(payload).expect("a debug reply"),
        other => panic!("not one last reply: {other:?}"),
    };
    assert_eq!(answer, DebugReply::default());
}

#[test]
fn a_method_that_is_not_known_is_answered_so_no_call_is_left_open() {
    let mut adapter = GoAdapter::default();

    let said = call(&mut adapter, 40, "advance", "{}".into());

    assert_eq!(payloads(&said), [(40, "{}".to_owned(), true)]);
}
