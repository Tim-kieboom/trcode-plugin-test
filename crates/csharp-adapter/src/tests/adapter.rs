use trcode_plugin_api::{FromPlugin, Plugin, Refusal, RunStream, ToPlugin};
use trcode_test_protocol::{
    DebugArgs, DebugReply, DiscoverArgs, LocateArgs, LocateReply, Page, RunArgs, RunEvent, Status,
    from_payload, method, to_payload,
};

use super::fixture;
use crate::CSharpAdapter;

const PANE: &str = "test-ui";

fn call(adapter: &mut CSharpAdapter, request: u64, name: &str, payload: String) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::Call {
        from: PANE.into(),
        request,
        method: name.into(),
        payload,
    })
}

fn discover(
    adapter: &mut CSharpAdapter,
    request: u64,
    offset: usize,
    limit: usize,
) -> Vec<FromPlugin> {
    let args = DiscoverArgs { offset, limit };
    call(adapter, request, method::DISCOVER, to_payload(&args))
}

fn run(
    adapter: &mut CSharpAdapter,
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
    adapter: &mut CSharpAdapter,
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

fn done(adapter: &mut CSharpAdapter, command: u64, code: Option<i32>) -> Vec<FromPlugin> {
    adapter.handle(ToPlugin::RunDone {
        request: command,
        code,
        cancelled: false,
        truncated: false,
    })
}

/// The command a `Run` message asks for.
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

/// An adapter that has listed the tests of the fixture project, which is in `/p`.
fn listed() -> CSharpAdapter {
    let mut adapter = CSharpAdapter::default();
    let pwd = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(&mut adapter, pwd, RunStream::Stdout, "/p\n");
    let said = done(&mut adapter, pwd, Some(0));
    let list = command_of(&said).0;
    output(&mut adapter, list, RunStream::Stdout, &fixture("list.txt"));
    done(&mut adapter, list, Some(0));
    adapter
}

#[test]
fn discovering_first_asks_where_the_project_is_and_then_lists_with_dotnet() {
    let mut adapter = CSharpAdapter::default();

    let said = discover(&mut adapter, 1, 0, 100);
    let (pwd, program, args) = command_of(&said);
    assert_eq!((program, args), ("pwd", &[][..]));
    output(&mut adapter, pwd, RunStream::Stdout, "/work/proj\n");
    let said = done(&mut adapter, pwd, Some(0));

    let (_, program, args) = command_of(&said);
    assert_eq!(program, "dotnet");
    assert_eq!(args, ["test", "--list-tests"]);
}

#[test]
fn the_tests_come_in_pages() {
    let mut adapter = CSharpAdapter::default();
    let pwd = command_of(&discover(&mut adapter, 1, 0, 3)).0;
    output(&mut adapter, pwd, RunStream::Stdout, "/p\n");
    let list = command_of(&done(&mut adapter, pwd, Some(0))).0;
    output(&mut adapter, list, RunStream::Stdout, &fixture("list.txt"));

    let first = page_of(&done(&mut adapter, list, Some(0)));
    let second = page_of(&discover(&mut adapter, 2, 3, 3));

    assert_eq!((first.offset, first.total, first.tests.len()), (0, 7, 3));
    assert_eq!(first.error, None);
    assert_eq!(first.tests[0].id, "Fx.Tests.CalcTests.Add_works");
    assert_eq!(first.tests[0].group, "Fx.Tests.CalcTests");
    assert_eq!((second.offset, second.tests.len()), (3, 3));
}

#[test]
fn a_project_with_no_tests_is_an_empty_list_not_an_error() {
    let mut adapter = CSharpAdapter::default();
    let pwd = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(&mut adapter, pwd, RunStream::Stdout, "/p\n");
    let list = command_of(&done(&mut adapter, pwd, Some(0))).0;
    output(
        &mut adapter,
        list,
        RunStream::Stdout,
        "No test is available in /p/x.dll.\n",
    );

    let page = page_of(&done(&mut adapter, list, Some(0)));

    assert_eq!((page.total, page.error), (0, None));
}

#[test]
fn a_folder_with_no_project_says_so() {
    let mut adapter = CSharpAdapter::default();
    let pwd = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(&mut adapter, pwd, RunStream::Stdout, "/p\n");
    let list = command_of(&done(&mut adapter, pwd, Some(0))).0;
    output(
        &mut adapter,
        list,
        RunStream::Stdout,
        &fixture("no_project.txt"),
    );

    let error = page_of(&done(&mut adapter, list, Some(1))).error.unwrap();

    assert!(error.contains("no C# project or solution"), "{error}");
}

#[test]
fn a_project_that_does_not_build_is_a_list_with_the_compilers_words() {
    let mut adapter = CSharpAdapter::default();
    let pwd = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(&mut adapter, pwd, RunStream::Stdout, "/p\n");
    let list = command_of(&done(&mut adapter, pwd, Some(0))).0;
    output(
        &mut adapter,
        list,
        RunStream::Stdout,
        &fixture("build_error.txt"),
    );

    let error = page_of(&done(&mut adapter, list, Some(1))).error.unwrap();

    assert!(
        error.contains("does not build") && error.contains("CS0116"),
        "{error}"
    );
}

#[test]
fn a_pwd_that_fails_ends_the_list_with_why() {
    let mut adapter = CSharpAdapter::default();
    let pwd = command_of(&discover(&mut adapter, 1, 0, 100)).0;
    output(&mut adapter, pwd, RunStream::Stderr, "pwd: no such thing\n");

    let error = page_of(&done(&mut adapter, pwd, Some(1))).error.unwrap();

    assert!(error.contains("pwd ended with 1"), "{error}");
}

#[test]
fn two_asks_while_the_list_is_made_share_the_commands() {
    let mut adapter = CSharpAdapter::default();
    let pwd = command_of(&discover(&mut adapter, 1, 0, 100)).0;

    assert!(discover(&mut adapter, 2, 0, 100).is_empty());
    output(&mut adapter, pwd, RunStream::Stdout, "/p\n");
    let list = command_of(&done(&mut adapter, pwd, Some(0))).0;
    output(&mut adapter, list, RunStream::Stdout, &fixture("list.txt"));
    let said = done(&mut adapter, list, Some(0));

    assert_eq!(said.len(), 2);
}

#[test]
fn running_all_tells_each_test_and_the_failures_with_their_messages() {
    let mut adapter = listed();
    let command = command_of(&run(&mut adapter, 3, 7, None)).0;

    let mut events = events_of(&output(
        &mut adapter,
        command,
        RunStream::Stdout,
        &fixture("run.txt"),
    ));
    events.extend(events_of(&done(&mut adapter, command, Some(1))));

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
    let (status, message, location) = finished("Fx.Tests.CalcTests.Add_fails").unwrap();
    assert_eq!(status, Status::Failed);
    assert!(message.contains("Values differ"), "{message}");
    assert_eq!(location.unwrap().path, "CalcTests.cs");
    assert_eq!(
        finished("Fx.Tests.CalcTests.Skipped_one").unwrap().0,
        Status::Skipped
    );
    let finished_count = events
        .iter()
        .filter(|e| matches!(e, RunEvent::Finished { .. }))
        .count();
    assert_eq!(finished_count, 7);
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, RunEvent::Error { .. }))
    );
    assert!(matches!(events.last(), Some(RunEvent::Done { run_id: 7 })));
}

#[test]
fn the_command_of_a_run_is_dotnet_test_with_the_console_logger_that_names_each_test() {
    let mut adapter = listed();

    let said = run(&mut adapter, 3, 7, None);

    let (_, program, args) = command_of(&said);
    assert_eq!(program, "dotnet");
    assert_eq!(args, ["test", "--logger", "console;verbosity=normal"]);
}

#[test]
fn running_some_tests_filters_on_their_names_and_tells_only_those() {
    let mut adapter = listed();
    let ids = [
        "Fx.Tests.CalcTests.Add_works",
        "Fx.Tests.CalcTests.Add_theory(a: 1, b: 1, want: 2)",
    ];

    let said = run(&mut adapter, 3, 7, Some(&ids));

    let (command, _, args) = command_of(&said);
    assert_eq!(args[3], "--filter");
    // The rows of a theory are one name to the filter.
    assert_eq!(
        args[4],
        "FullyQualifiedName~Fx.Tests.CalcTests.Add_works|FullyQualifiedName~Fx.Tests.CalcTests.Add_theory"
    );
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
    assert_eq!(finished.len(), 2, "{finished:?}");
    assert!(finished.iter().all(|id| ids.contains(id)));
}

#[test]
fn a_test_that_is_not_in_the_list_is_not_run_and_nothing_can_be_put_in_the_filter() {
    let mut adapter = listed();

    for ids in [
        &["nothing.here"][..],
        &["A.B&FullyQualifiedName~C"][..],
        &["A.B|C"][..],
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
fn a_run_where_the_project_does_not_build_says_so_with_the_errors() {
    let mut adapter = listed();
    let command = command_of(&run(&mut adapter, 3, 7, None)).0;
    output(
        &mut adapter,
        command,
        RunStream::Stdout,
        &fixture("build_error.txt"),
    );

    let end = events_of(&done(&mut adapter, command, Some(1)));

    assert!(
        matches!(&end[0], RunEvent::Error { message, .. } if message.contains("does not build") && message.contains("CS0116"))
    );
    assert!(matches!(end.last(), Some(RunEvent::Done { .. })));
}

#[test]
fn a_run_that_ran_nothing_says_why() {
    let mut adapter = listed();
    let command = command_of(&run(&mut adapter, 3, 7, None)).0;
    output(
        &mut adapter,
        command,
        RunStream::Stderr,
        "something broke badly\n",
    );

    let end = events_of(&done(&mut adapter, command, Some(3)));
    assert!(
        matches!(&end[0], RunEvent::Error { message, .. } if message.contains("something broke badly"))
    );

    let command = command_of(&run(&mut adapter, 4, 8, None)).0;
    let end = events_of(&done(&mut adapter, command, Some(0)));
    assert!(matches!(&end[0], RunEvent::Error { message, .. } if message == "no test matched"));
}

#[test]
fn the_code_of_a_test_is_found_with_grep_for_its_method_in_a_file_of_c_sharp() {
    let mut adapter = listed();
    let args = LocateArgs {
        id: "Fx.Tests.CalcTests.Add_theory(a: 1, b: 1, want: 2)".to_owned(),
    };

    let said = call(&mut adapter, 4, method::LOCATE, to_payload(&args));

    let (command, program, grep) = command_of(&said);
    assert_eq!(program, "grep");
    assert!(grep.contains(&"Add_theory(".to_owned()), "{grep:?}");
    assert!(
        grep.contains(&"--exclude-dir=bin".to_owned())
            && grep.contains(&"--exclude-dir=obj".to_owned())
    );
    output(
        &mut adapter,
        command,
        RunStream::Stdout,
        "./notes.md:1:public void Add_theory()\n./CalcTests.cs:20:    public void Add_theory(int a, int b, int want)\n",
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
    assert_eq!((place.path.as_str(), place.line), ("CalcTests.cs", 20));
}

#[test]
fn a_test_that_is_not_in_the_list_is_not_looked_for() {
    let mut adapter = listed();
    let args = LocateArgs {
        id: "X.Y.Z".to_owned(),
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
fn debugging_a_c_sharp_test_is_answered_as_not_possible() {
    let mut adapter = listed();
    let args = DebugArgs {
        id: "Fx.Tests.CalcTests.Add_works".to_owned(),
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
    let mut adapter = CSharpAdapter::default();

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
    let mut adapter = CSharpAdapter::default();
    let pwd = command_of(&discover(&mut adapter, 1, 0, 100)).0;

    let said = adapter.handle(ToPlugin::Refused {
        request: pwd,
        reason: Refusal::Untrusted,
    });

    assert!(page_of(&said).error.unwrap().contains("not trusted"));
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
    let asked = format!("{program} {}", args.join(" "));

    assert!(allowed.contains(&"pwd"));
    assert!(
        allowed
            .iter()
            .any(|pattern| asked.starts_with(pattern.trim_end_matches(" *"))),
        "{asked} is not in {allowed:?}"
    );
}
