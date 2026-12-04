use trcode_plugin_api::{FromPlugin, Plugin, Refusal, RunStream, ToPlugin};
use trcode_test_protocol::{
    DebugArgs, DebugReply, DiscoverArgs, LocateArgs, LocateReply, Page, RunArgs, RunEvent, Status,
    from_payload, method, to_payload,
};

use super::fixture;
use crate::PythonAdapter;

const PANE: &str = "test-ui";

fn call(adapter: &mut PythonAdapter, request: u64, name: &str, payload: String) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::Call {
        from: PANE.into(),
        request,
        method: name.into(),
        payload,
    })
}

fn discover(
    adapter: &mut PythonAdapter,
    request: u64,
    offset: usize,
    limit: usize,
) -> Vec<FromPlugin> {
    let args = DiscoverArgs { offset, limit };
    call(adapter, request, method::DISCOVER, to_payload(&args))
}

fn run(
    adapter: &mut PythonAdapter,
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

fn output(
    adapter: &mut PythonAdapter,
    command: u64,
    stream: RunStream,
    text: &str,
) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::RunOutput {
        request: command,
        stream,
        text: text.into(),
    })
}

fn done(adapter: &mut PythonAdapter, command: u64, code: Option<i32>) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::RunDone {
        request: command,
        code,
        cancelled: false,
        truncated: false,
    })
}

/// The command a `Run` message asks the editor for.
fn command_of(said: &[FromPlugin]) -> (u64, &str, &[String]) {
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
    (*request, program, args)
}

fn page_of(said: &[FromPlugin]) -> Page {
    let [
        FromPlugin::Reply {
            payload,
            last: true,
            ..
        },
    ] = said
    else {
        panic!("not one last reply: {said:?}");
    };
    from_payload(payload).unwrap()
}

fn events_of(said: &[FromPlugin]) -> Vec<RunEvent> {
    said.iter()
        .map(|message| match message {
            FromPlugin::Reply { payload, .. } => from_payload(payload).unwrap(),
            other => panic!("not a reply: {other:?}"),
        })
        .collect()
}

/// An adapter that has listed the tests of the fixture project.
fn listed() -> PythonAdapter {
    let mut adapter = PythonAdapter::default();
    let command = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(
        &mut adapter,
        command,
        RunStream::Stdout,
        &fixture("collect.txt"),
    );
    done(&mut adapter, command, Some(2));
    adapter
}

#[test]
fn discovering_runs_pytest_to_collect_without_a_cache_or_colors() {
    let mut adapter = PythonAdapter::default();

    let said = discover(&mut adapter, 1, 0, 100);

    let (_, program, args) = command_of(&said);
    assert_eq!(program, "python3");
    assert_eq!(
        args,
        [
            "-m",
            "pytest",
            "--collect-only",
            "-q",
            "-p",
            "no:cacheprovider",
            "--color=no"
        ]
    );
}

#[test]
fn the_tests_come_in_pages_even_though_a_file_could_not_be_imported() {
    let mut adapter = PythonAdapter::default();
    let command = command_of(&discover(&mut adapter, 1, 0, 4)).0;
    output(
        &mut adapter,
        command,
        RunStream::Stdout,
        &fixture("collect.txt"),
    );

    // pytest ends with 2 when a file does not import, and its tests are still worth showing.
    let first = page_of(&done(&mut adapter, command, Some(2)));
    let second = page_of(&discover(&mut adapter, 2, 4, 4));

    assert_eq!((first.offset, first.total, first.tests.len()), (0, 10, 4));
    assert_eq!(first.error, None);
    assert_eq!(first.tests[0].id, "tests/test_calc.py::test_add");
    assert_eq!(first.tests[0].group, "tests/test_calc.py");
    assert_eq!((second.offset, second.tests.len()), (4, 4));
}

#[test]
fn a_project_with_no_tests_is_an_empty_list_not_an_error() {
    let mut adapter = PythonAdapter::default();
    let command = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(
        &mut adapter,
        command,
        RunStream::Stdout,
        "\nno tests collected in 0.01s\n",
    );

    // Pytest's code 5 says that no tests were collected.
    let page = page_of(&done(&mut adapter, command, Some(5)));

    assert_eq!((page.total, page.error), (0, None));
}

#[test]
fn a_list_that_cannot_be_made_says_why() {
    let mut adapter = PythonAdapter::default();
    let command = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(&mut adapter, command, RunStream::Stderr, "boom: it broke\n");

    let page = page_of(&done(&mut adapter, command, Some(4)));

    assert_eq!(page.total, 0);
    let error = page.error.unwrap();
    assert!(
        error.contains("pytest ended with 4") && error.contains("boom: it broke"),
        "{error}"
    );
}

#[test]
fn pytest_that_is_not_installed_is_said_in_a_way_to_fix_it() {
    let mut adapter = PythonAdapter::default();
    let command = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(
        &mut adapter,
        command,
        RunStream::Stderr,
        "/usr/bin/python3: No module named pytest\n",
    );

    let error = page_of(&done(&mut adapter, command, Some(1)))
        .error
        .unwrap();

    assert!(error.contains("pip install pytest"), "{error}");
}

#[test]
fn two_asks_while_the_list_is_made_share_one_command() {
    let mut adapter = PythonAdapter::default();
    let command = command_of(&discover(&mut adapter, 1, 0, 100)).0;

    assert!(discover(&mut adapter, 2, 0, 100).is_empty());
    output(
        &mut adapter,
        command,
        RunStream::Stdout,
        &fixture("collect.txt"),
    );
    let said = done(&mut adapter, command, Some(2));

    assert_eq!(said.len(), 2);
}

#[test]
fn running_all_tells_the_passes_as_they_come_and_the_failures_as_their_messages_end() {
    let mut adapter = listed();
    let command = command_of(&run(&mut adapter, 3, 7, None)).0;
    let text = fixture("run.txt");
    let (before, after) = text.split_once("=== ERRORS").unwrap();

    let live = events_of(&output(&mut adapter, command, RunStream::Stdout, before));
    let rest = format!("=== ERRORS{after}");
    let blocks = events_of(&output(&mut adapter, command, RunStream::Stdout, &rest));
    let mut end = blocks;
    end.extend(events_of(&done(&mut adapter, command, Some(1))));

    // Six tests ended well (a start and an end each) and nothing about the others yet.
    assert_eq!(live.len(), 12, "{live:?}");
    assert!(
        matches!(&live[0], RunEvent::Started { run_id: 7, id } if id == "tests/test_calc.py::test_add")
    );
    assert!(matches!(
        &live[1],
        RunEvent::Finished {
            status: Status::Passed,
            ..
        }
    ));
    let failed: Vec<&str> = end
        .iter()
        .filter_map(|event| match event {
            RunEvent::Finished {
                id,
                status: Status::Failed,
                message,
                ..
            } => {
                assert!(!message.is_empty(), "{id}");
                Some(id.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 4);
    // The file that did not import is said, and the run is over.
    assert!(
        matches!(&end[end.len() - 2], RunEvent::Error { message, .. } if message.contains("ModuleNotFoundError"))
    );
    assert!(matches!(end.last(), Some(RunEvent::Done { run_id: 7 })));
}

#[test]
fn the_command_of_a_run_has_a_line_for_each_test_and_goes_on_past_a_file_that_does_not_import() {
    let mut adapter = listed();

    let said = run(&mut adapter, 3, 7, None);

    let (_, program, args) = command_of(&said);
    assert_eq!(program, "python3");
    assert_eq!(
        args,
        [
            "-m",
            "pytest",
            "-v",
            "--tb=short",
            "-p",
            "no:cacheprovider",
            "--color=no",
            "--continue-on-collection-errors"
        ]
    );
}

#[test]
fn running_some_tests_names_their_node_ids_after_two_dashes_and_tells_only_those() {
    let mut adapter = listed();
    let ids = [
        "tests/test_calc.py::test_add",
        "tests/test_calc.py::test_params[x y-z-x yz]",
    ];

    let said = run(&mut adapter, 3, 7, Some(&ids));

    let (command, _, args) = command_of(&said);
    assert_eq!(args[args.len() - 3..], ["--", ids[0], ids[1]]);
    let told = events_of(&output(
        &mut adapter,
        command,
        RunStream::Stdout,
        &fixture("run.txt"),
    ));
    let finished: Vec<&str> = told
        .iter()
        .filter_map(|event| match event {
            RunEvent::Finished { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(finished, ids, "tests that were not asked for are not told");
}

#[test]
fn a_test_that_is_not_in_the_list_is_not_run_and_cannot_be_an_option() {
    let mut adapter = listed();

    for ids in [
        &["nothing::here"][..],
        &["--rootdir=/etc::x"][..],
        &["-p evil::x"][..],
    ] {
        let events = events_of(&run(&mut adapter, 3, 7, Some(ids)));

        assert!(matches!(&events[0], RunEvent::Error { .. }), "{ids:?}");
        assert!(
            matches!(&events[1], RunEvent::Done { run_id: 7 }),
            "{ids:?}"
        );
    }
}

#[test]
fn a_run_with_only_passes_has_no_error() {
    let mut adapter = listed();
    let command = command_of(&run(&mut adapter, 3, 7, None)).0;
    output(
        &mut adapter,
        command,
        RunStream::Stdout,
        "=== test session starts ===\ntests/test_calc.py::test_add PASSED  [100%]\n=== 1 passed in 0.01s ===\n",
    );

    let end = events_of(&done(&mut adapter, command, Some(0)));

    assert!(
        end.iter()
            .all(|event| !matches!(event, RunEvent::Error { .. }))
    );
    assert!(matches!(end.last(), Some(RunEvent::Done { .. })));
}

#[test]
fn a_run_that_runs_nothing_says_why() {
    let mut adapter = listed();
    let command = command_of(&run(&mut adapter, 3, 7, None)).0;
    output(
        &mut adapter,
        command,
        RunStream::Stderr,
        "INTERNALERROR> boom\n",
    );

    let end = events_of(&done(&mut adapter, command, Some(3)));

    assert!(matches!(&end[0], RunEvent::Error { message, .. } if message.contains("boom")));
}

#[test]
fn a_run_where_no_test_matched_says_so() {
    let mut adapter = listed();
    let command = command_of(&run(&mut adapter, 3, 7, None)).0;

    let end = events_of(&done(&mut adapter, command, Some(5)));

    assert!(matches!(&end[0], RunEvent::Error { message, .. } if message == "no test matched"));
}

#[test]
fn the_code_of_a_test_is_found_with_grep_in_the_file_of_its_node_id() {
    let mut adapter = listed();
    let args = LocateArgs {
        id: "tests/test_calc.py::TestGroup::test_method".to_owned(),
    };

    let said = call(&mut adapter, 4, method::LOCATE, to_payload(&args));

    let (command, program, grep) = command_of(&said);
    assert_eq!(program, "grep");
    assert!(grep.contains(&"def test_method(".to_owned()), "{grep:?}");
    output(
        &mut adapter,
        command,
        RunStream::Stdout,
        "./pkg/other.py:1:def test_method():\n./tests/test_calc.py:29:    def test_method(self):\n",
    );
    let answer = done(&mut adapter, command, Some(0));
    let [
        FromPlugin::Reply {
            payload,
            last: true,
            ..
        },
    ] = answer.as_slice()
    else {
        panic!("{answer:?}");
    };
    let reply: LocateReply = from_payload(payload).unwrap();
    let place = reply.location.unwrap();
    assert_eq!(
        (place.path.as_str(), place.line),
        ("tests/test_calc.py", 29)
    );
}

#[test]
fn a_test_that_is_not_in_the_list_is_not_looked_for() {
    let mut adapter = listed();
    let args = LocateArgs {
        id: "x.py::t".to_owned(),
    };

    let said = call(&mut adapter, 4, method::LOCATE, to_payload(&args));

    let [
        FromPlugin::Reply {
            payload,
            last: true,
            ..
        },
    ] = said.as_slice()
    else {
        panic!("{said:?}");
    };
    assert_eq!(
        from_payload::<LocateReply>(payload).unwrap(),
        LocateReply::default()
    );
}

#[test]
fn debugging_a_python_test_is_answered_as_not_possible() {
    let mut adapter = listed();
    let args = DebugArgs {
        id: "tests/test_calc.py::test_add".to_owned(),
    };

    let said = call(&mut adapter, 5, method::DEBUG, to_payload(&args));

    let [
        FromPlugin::Reply {
            payload,
            last: true,
            ..
        },
    ] = said.as_slice()
    else {
        panic!("{said:?}");
    };
    assert_eq!(
        from_payload::<DebugReply>(payload).unwrap(),
        DebugReply::default()
    );
}

#[test]
fn a_method_that_is_not_known_is_answered_so_no_call_stays_open() {
    let mut adapter = PythonAdapter::default();

    let said = call(&mut adapter, 9, "advance", "{}".to_owned());

    assert!(matches!(
        said.as_slice(),
        [FromPlugin::Reply { last: true, .. }]
    ));
}

#[test]
fn a_call_that_is_given_up_cancels_its_command() {
    let mut adapter = listed();
    let command = command_of(&run(&mut adapter, 3, 7, None)).0;

    let said = adapter.handle(ToPlugin::CallCancelled {
        from: PANE.into(),
        request: 3,
    });

    assert_eq!(said, [FromPlugin::RunCancel { request: command }]);
    // What it writes after that is nobody's.
    assert!(
        output(
            &mut adapter,
            command,
            RunStream::Stdout,
            &fixture("run.txt")
        )
        .is_empty()
    );
}

#[test]
fn a_command_the_editor_refuses_is_told_in_words_for_the_user() {
    let mut adapter = PythonAdapter::default();
    let command = command_of(&discover(&mut adapter, 1, 0, 100)).0;

    let said = adapter.handle(ToPlugin::Refused {
        request: command,
        reason: Refusal::Untrusted,
    });

    let page = page_of(&said);
    assert!(page.error.unwrap().contains("not trusted"));
}

#[test]
fn what_the_adapter_runs_is_what_its_manifest_allows() {
    let manifest: toml::Table = include_str!("../../manifest.toml").parse().unwrap();
    let allowed: Vec<&str> = manifest["run"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pattern| pattern.as_str().unwrap())
        .collect();
    let mut adapter = listed();
    let said = run(&mut adapter, 3, 7, None);
    let (_, program, args) = command_of(&said);

    assert!(
        allowed.iter().any(|pattern| {
            let head = pattern.trim_end_matches(" *");
            format!("{program} {}", args.join(" ")).starts_with(head)
        }),
        "{program} {args:?} is not in {allowed:?}"
    );
}
