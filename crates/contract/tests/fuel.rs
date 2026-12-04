//! What the real modules cost in the editor's fuel. The editor gives each message a plugin
//! handles a flat budget (`CALLBACK_FUEL` in TerminalCode's `src/plugins/mod.rs`), and a
//! plugin that goes over it is stopped as a runaway, so the size of a page and the work
//! the pane does for twenty thousand tests have to fit in it.
//!
//! These need the modules built, so they are ignored unless asked for:
//!
//! ```text
//! cargo build --target wasm32-unknown-unknown --release
//! cargo test -p trcode-test-contract --test fuel -- --ignored --nocapture
//! ```

use trcode_plugin_api::{FromPlugin, ToPlugin};
use trcode_test_protocol::{
    AdvanceArgs, DiscoverArgs, PAGE, Page, RunArgs, RunEvent, Scenario, Status, method, to_payload,
};
use wasmi::{Caller, Config, Engine, Extern, Linker, Memory, Module, Store, TypedFunc};

/// The budget of one message on the editor's shared thread, and the same on a thread of a
/// plugin's own unless it holds the text of a file.
const BUDGET: u64 = 5_000_000;

struct Sent(Vec<Vec<u8>>);

struct Module_ {
    store: Store<Sent>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    handle: TypedFunc<(i32, i32), ()>,
}

fn load(name: &str) -> Module_ {
    let path = format!(
        "{}/../../target/wasm32-unknown-unknown/release/{name}.wasm",
        env!("CARGO_MANIFEST_DIR")
    );
    let wasm = std::fs::read(&path).unwrap_or_else(|error| {
        panic!("{path}: {error}; build with --target wasm32-unknown-unknown --release")
    });
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, &wasm).unwrap();
    let mut store = Store::new(&engine, Sent(Vec::new()));
    store.set_fuel(u64::MAX).unwrap();
    let mut linker = <Linker<Sent>>::new(&engine);
    linker
        .func_wrap(
            "host",
            "send",
            |mut caller: Caller<'_, Sent>, ptr: i32, len: i32| {
                let memory = caller
                    .get_export("memory")
                    .and_then(Extern::into_memory)
                    .unwrap();
                let mut bytes = vec![0; len as usize];
                memory.read(&caller, ptr as usize, &mut bytes).unwrap();
                caller.data_mut().0.push(bytes);
            },
        )
        .unwrap();
    let instance = linker.instantiate_and_start(&mut store, &module).unwrap();
    Module_ {
        memory: instance.get_memory(&store, "memory").unwrap(),
        alloc: instance.get_typed_func(&store, "alloc").unwrap(),
        handle: instance.get_typed_func(&store, "handle").unwrap(),
        store,
    }
}

impl Module_ {
    /// Hands the module a message; what it said, and the fuel the call took.
    fn deliver(&mut self, message: &ToPlugin) -> (Vec<FromPlugin>, u64) {
        let bytes = message.to_bytes().unwrap();
        let len = bytes.len() as i32;
        self.store.set_fuel(BUDGET * 100).unwrap();
        let ptr = self.alloc.call(&mut self.store, len).unwrap();
        self.memory
            .write(&mut self.store, ptr as usize, &bytes)
            .unwrap();
        self.handle.call(&mut self.store, (ptr, len)).unwrap();
        let used = BUDGET * 100 - self.store.get_fuel().unwrap();
        let said = std::mem::take(&mut self.store.data_mut().0)
            .iter()
            .map(|bytes| FromPlugin::from_bytes(bytes).unwrap())
            .collect();
        (said, used)
    }
}

fn call(request: u64, name: &str, payload: String) -> ToPlugin {
    ToPlugin::Call {
        from: "test-ui".into(),
        request,
        method: name.into(),
        payload,
    }
}

fn replies_of(said: &[FromPlugin]) -> Vec<(u64, String, bool)> {
    said.iter()
        .filter_map(|message| match message {
            FromPlugin::Reply {
                request,
                payload,
                last,
                ..
            } => Some((*request, payload.clone(), *last)),
            _ => None,
        })
        .collect()
}

fn report(what: &str, used: u64) {
    println!("{what}: {used} fuel, {}% of {BUDGET}", used * 100 / BUDGET);
    assert!(used < BUDGET, "{what} would be stopped as a runaway");
}

/// A pane that has been told about `tests` tests, as pages came from an adapter.
fn pane_with(tests: usize) -> Module_ {
    let mut pane = load("trcode_test_ui");
    pane.deliver(&ToPlugin::Start);
    let mut adapter = load("trcode_test_fake_adapter");
    adapter.deliver(&call(
        0,
        method::CONFIGURE,
        to_payload(&Scenario {
            tests,
            ..Scenario::default()
        }),
    ));
    for (request, offset) in (1..).zip((0..tests).step_by(PAGE)) {
        let (said, _) = adapter.deliver(&call(
            request,
            method::DISCOVER,
            to_payload(&DiscoverArgs::page_at(offset)),
        ));
        let (_, payload, _) = replies_of(&said).remove(0);
        pane.deliver(&ToPlugin::Reply {
            from: "fake-adapter".into(),
            request,
            payload,
            last: true,
        });
    }
    pane
}

#[test]
#[ignore = "needs the modules built"]
fn a_page_of_tests_fits_the_budget_on_both_sides() {
    let mut adapter = load("trcode_test_fake_adapter");
    adapter.deliver(&call(
        0,
        method::CONFIGURE,
        to_payload(&Scenario {
            tests: 20_000,
            ..Scenario::default()
        }),
    ));
    let (said, made) = adapter.deliver(&call(
        1,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    ));
    report("the adapter makes a page", made);

    let (_, payload, _) = replies_of(&said).remove(0);
    let page: Page = serde_json::from_str(&payload).unwrap();
    assert_eq!(page.tests.len(), PAGE);
    let mut pane = load("trcode_test_ui");
    pane.deliver(&ToPlugin::Start);
    let (_, taken) = pane.deliver(&ToPlugin::Reply {
        from: "fake-adapter".into(),
        request: 1,
        payload,
        last: true,
    });
    report("the pane takes a page", taken);
}

#[test]
#[ignore = "needs the modules built"]
fn the_work_of_the_pane_for_twenty_thousand_tests_fits_the_budget() {
    let mut pane = pane_with(20_000);

    let (_, used) = pane.deliver(&ToPlugin::action("run_all"));
    report("run all of 20000 (every test is queued)", used);

    let run = RunArgs {
        run_id: 1,
        ids: None,
    };
    assert_eq!(run.run_id, 1);
    let event = RunEvent::Finished {
        run_id: 1,
        id: "t19999".into(),
        status: Status::Passed,
        duration_ms: 1,
        message: String::new(),
        location: None,
    };
    let (_, used) = pane.deliver(&ToPlugin::Reply {
        from: "fake-adapter".into(),
        request: 21,
        payload: to_payload(&event),
        last: false,
    });
    report("one event while 20000 are loaded", used);

    let (_, used) = pane.deliver(&ToPlugin::action("down"));
    report("a key while 20000 are loaded", used);

    let (_, used) = pane.deliver(&ToPlugin::action("cancel"));
    report("cancel with 20000 queued", used);
}

#[test]
#[ignore = "needs the modules built"]
fn a_turn_of_the_fake_clock_for_a_few_tests_fits_the_budget() {
    let mut adapter = load("trcode_test_fake_adapter");
    adapter.deliver(&call(
        0,
        method::CONFIGURE,
        to_payload(&Scenario {
            tests: 20_000,
            ..Scenario::default()
        }),
    ));
    adapter.deliver(&call(
        1,
        method::RUN,
        to_payload(&RunArgs {
            run_id: 1,
            ids: None,
        }),
    ));

    let (_, used) = adapter.deliver(&call(
        2,
        method::ADVANCE,
        to_payload(&AdvanceArgs { n: 50 }),
    ));

    report("advance 50 of 20000", used);
}

// --- the Rust adapter: parsing what nextest writes ---

/// What a thread of its own is given for a message with this many bytes to work on (the rate
/// and the ceiling of TerminalCode's `src/plugins/mod.rs`).
fn budget_for(bytes: usize) -> u64 {
    (BUDGET + 16_600 * bytes as u64).min(2_200_000_000)
}

fn report_within(what: &str, used: u64, allowed: u64) {
    println!(
        "{what}: {used} fuel, {}% of the {allowed} it is given",
        used * 100 / allowed
    );
    assert!(used < allowed, "{what} would be stopped as a runaway");
}

fn run_output(command: u64, stream: trcode_plugin_api::RunStream, text: String) -> ToPlugin {
    ToPlugin::RunOutput {
        request: command,
        stream,
        text,
    }
}

#[test]
#[ignore = "needs the modules built"]
fn a_piece_of_a_big_listing_fits_what_the_editor_gives_for_it() {
    let mut adapter = load("trcode_test_rust_adapter");
    adapter.deliver(&call(
        1,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    ));
    // Twenty thousand tests, written as nextest writes them, and cut in the pieces of a pipe.
    let tests: Vec<String> = (0..20_000)
        .map(|n| {
            format!(
                r#""module::deeper::case_{n}":{{"kind":"test","ignored":false,"filter-match":{{"status":"matches"}}}}"#
            )
        })
        .collect();
    let document = format!(
        r#"{{"rust-suites":{{"big":{{"binary-id":"big","kind":"lib","testcases":{{{}}}}}}}}}"#,
        tests.join(",")
    );
    let piece: String = document.chars().skip(1_000_000).take(64 * 1024).collect();

    let (_, used) = adapter.deliver(&run_output(1, trcode_plugin_api::RunStream::Stdout, piece));

    report_within(
        "a piece of 64 KiB of a listing",
        used,
        budget_for(64 * 1024),
    );
}

#[test]
#[ignore = "needs the modules built"]
fn the_end_of_a_big_listing_and_its_first_page_fit_the_flat_budget() {
    let mut adapter = load("trcode_test_rust_adapter");
    adapter.deliver(&call(
        1,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    ));
    let tests: Vec<String> = (0..20_000)
        .map(|n| {
            format!(
                r#""module::deeper::case_{n}":{{"kind":"test","ignored":false,"filter-match":{{"status":"matches"}}}}"#
            )
        })
        .collect();
    let document = format!(
        r#"{{"rust-suites":{{"big":{{"binary-id":"big","kind":"lib","testcases":{{{}}}}}}}}}"#,
        tests.join(",")
    );
    let chars: Vec<char> = document.chars().collect();
    for piece in chars.chunks(64 * 1024) {
        adapter.deliver(&run_output(
            1,
            trcode_plugin_api::RunStream::Stdout,
            piece.iter().collect(),
        ));
    }

    let (said, used) = adapter.deliver(&ToPlugin::RunDone {
        request: 1,
        code: Some(0),
        cancelled: false,
        truncated: false,
    });

    report("the end of a listing of 20000, with the first page", used);
    assert_eq!(replies_of(&said).len(), 1);
    let (_, used) = adapter.deliver(&call(
        2,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(PAGE)),
    ));
    report("a page of the list that was made", used);
}

#[test]
#[ignore = "needs the modules built"]
fn a_piece_of_run_output_fits_what_the_editor_gives_for_it() {
    let mut adapter = load("trcode_test_rust_adapter");
    adapter.deliver(&call(
        1,
        method::RUN,
        to_payload(&RunArgs {
            run_id: 1,
            ids: None,
        }),
    ));
    let lines: String = (0..1_000)
        .map(|n| {
            format!("        PASS [   0.003s] ({n}/1000) big::binary module::deeper::case_{n}\n")
        })
        .collect();
    let piece: String = lines.chars().take(64 * 1024).collect();

    let (said, used) = adapter.deliver(&run_output(1, trcode_plugin_api::RunStream::Stderr, piece));

    report_within(
        "a piece of 64 KiB of run output",
        used,
        budget_for(64 * 1024),
    );
    println!("it told {} events", replies_of(&said).len());
}

// --- the Go adapter ---

/// `go test -json` as it writes a run of many tests: each test starts, writes two lines and ends.
fn go_run_output(tests: usize) -> String {
    let mut text = String::new();
    for n in 0..tests {
        text.push_str(&format!(
            "{{\"Time\":\"2026-11-30T15:17:43.441131381+01:00\",\"Action\":\"run\",\"Package\":\"example.com/big/pkg\",\"Test\":\"TestCase{n}\"}}\n\
             {{\"Time\":\"2026-11-30T15:17:43.441141530+01:00\",\"Action\":\"output\",\"Package\":\"example.com/big/pkg\",\"Test\":\"TestCase{n}\",\"Output\":\"=== RUN   TestCase{n}\\n\"}}\n\
             {{\"Time\":\"2026-11-30T15:17:43.441158682+01:00\",\"Action\":\"output\",\"Package\":\"example.com/big/pkg\",\"Test\":\"TestCase{n}\",\"Output\":\"--- PASS: TestCase{n} (0.00s)\\n\"}}\n\
             {{\"Time\":\"2026-11-30T15:17:43.441173731+01:00\",\"Action\":\"pass\",\"Package\":\"example.com/big/pkg\",\"Test\":\"TestCase{n}\",\"Elapsed\":0}}\n"
        ));
    }
    text
}

#[test]
#[ignore = "needs the modules built"]
fn a_piece_of_go_run_output_fits_what_the_editor_gives_for_it() {
    let mut adapter = load("trcode_test_go_adapter");
    adapter.deliver(&call(
        1,
        method::RUN,
        to_payload(&RunArgs {
            run_id: 1,
            ids: None,
        }),
    ));
    let piece: String = go_run_output(1_000).chars().take(64 * 1024).collect();

    let (said, used) = adapter.deliver(&run_output(1, trcode_plugin_api::RunStream::Stdout, piece));

    report_within(
        "a piece of 64 KiB of go test -json",
        used,
        budget_for(64 * 1024),
    );
    println!("it told {} events", replies_of(&said).len());
}

#[test]
#[ignore = "needs the modules built"]
fn the_end_of_a_big_go_listing_and_its_first_page_fit_the_flat_budget() {
    let mut adapter = load("trcode_test_go_adapter");
    adapter.deliver(&call(
        1,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    ));
    // `go list` says where the package is, and then `go test -list` names 20,000 tests in it.
    adapter.deliver(&run_output(
        1,
        trcode_plugin_api::RunStream::Stdout,
        "example.com/big\t/work/big\t/work/big\texample.com/big\n".to_owned(),
    ));
    let (said, _) = adapter.deliver(&ToPlugin::RunDone {
        request: 1,
        code: Some(0),
        cancelled: false,
        truncated: false,
    });
    assert!(
        matches!(said.as_slice(), [FromPlugin::Run { .. }]),
        "{said:?}"
    );
    let mut listing: String = (0..20_000).map(|n| format!("TestCase{n}\n")).collect();
    listing.push_str("ok  \texample.com/big\t0.5s\n");
    let chars: Vec<char> = listing.chars().collect();
    let mut most = 0;
    for piece in chars.chunks(64 * 1024) {
        let (_, used) = adapter.deliver(&run_output(
            2,
            trcode_plugin_api::RunStream::Stdout,
            piece.iter().collect(),
        ));
        most = most.max(used);
    }
    report_within(
        "a piece of 64 KiB of go test -list",
        most,
        budget_for(64 * 1024),
    );

    let (said, used) = adapter.deliver(&ToPlugin::RunDone {
        request: 2,
        code: Some(0),
        cancelled: false,
        truncated: false,
    });

    report(
        "the end of a go listing of 20000, with the first page",
        used,
    );
    assert_eq!(replies_of(&said).len(), 1);
    let (_, used) = adapter.deliver(&call(
        3,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(PAGE)),
    ));
    report("a page of the go list that was made", used);
}

// --- the Python adapter ---

/// `pytest -v` as it writes a run of many tests that pass: a line for each.
fn python_run_output(tests: usize) -> String {
    let mut text = String::from("=== test session starts ===\n");
    for n in 0..tests {
        text.push_str(&format!(
            "tests/test_module_{}.py::TestClass{}::test_case_{n}[param-{n}] PASSED{:>30}[ {}%]\n",
            n % 50,
            n % 7,
            "",
            n * 100 / tests.max(1)
        ));
    }
    text
}

#[test]
#[ignore = "needs the modules built"]
fn a_piece_of_python_run_output_fits_what_the_editor_gives_for_it() {
    let mut adapter = load("trcode_test_python_adapter");
    adapter.deliver(&call(
        1,
        method::RUN,
        to_payload(&RunArgs {
            run_id: 1,
            ids: None,
        }),
    ));
    let piece: String = python_run_output(2_000).chars().take(64 * 1024).collect();

    let (said, used) = adapter.deliver(&run_output(1, trcode_plugin_api::RunStream::Stdout, piece));

    report_within(
        "a piece of 64 KiB of pytest -v",
        used,
        budget_for(64 * 1024),
    );
    println!("it told {} events", replies_of(&said).len());
}

#[test]
#[ignore = "needs the modules built"]
fn the_end_of_a_python_run_in_which_many_tests_failed_fits_the_flat_budget() {
    let mut adapter = load("trcode_test_python_adapter");
    adapter.deliver(&call(
        1,
        method::RUN,
        to_payload(&RunArgs {
            run_id: 1,
            ids: None,
        }),
    ));
    let failures = 1_000;
    let mut text = String::from("=== test session starts ===\n");
    for n in 0..failures {
        text.push_str(&format!("tests/test_a.py::test_case_{n} FAILED   [ 50%]\n"));
    }
    text.push_str("=== FAILURES ===\n");
    for n in 0..failures {
        text.push_str(&format!(
            "____ test_case_{n} ____\ntests/test_a.py:{}: in test_case_{n}\n    assert {n} == 0\nE   assert {n} == 0\n",
            n + 1
        ));
    }
    text.push_str("=== short test summary info ===\n");
    let chars: Vec<char> = text.chars().collect();
    let mut most = 0;
    for piece in chars.chunks(64 * 1024) {
        let (_, used) = adapter.deliver(&run_output(
            1,
            trcode_plugin_api::RunStream::Stdout,
            piece.iter().collect(),
        ));
        most = most.max(used);
    }
    report_within(
        "a piece of 64 KiB of failures of pytest -v",
        most,
        budget_for(64 * 1024),
    );

    let (said, used) = adapter.deliver(&ToPlugin::RunDone {
        request: 1,
        code: Some(1),
        cancelled: false,
        truncated: false,
    });

    report("the end of a run of 1000 failed tests", used);
    println!("it told {} events", replies_of(&said).len());
}

#[test]
#[ignore = "needs the modules built"]
fn the_end_of_a_big_python_listing_and_its_first_page_fit_the_flat_budget() {
    let mut adapter = load("trcode_test_python_adapter");
    adapter.deliver(&call(
        1,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    ));
    let mut listing: String = (0..20_000)
        .map(|n| {
            format!(
                "tests/test_module_{}.py::TestClass::test_case_{n}[a-{n}]\n",
                n % 100
            )
        })
        .collect();
    listing.push_str("\n20000 tests collected in 1.2s\n");
    let chars: Vec<char> = listing.chars().collect();
    let mut most = 0;
    for piece in chars.chunks(64 * 1024) {
        let (_, used) = adapter.deliver(&run_output(
            1,
            trcode_plugin_api::RunStream::Stdout,
            piece.iter().collect(),
        ));
        most = most.max(used);
    }
    report_within(
        "a piece of 64 KiB of pytest --collect-only",
        most,
        budget_for(64 * 1024),
    );

    let (said, used) = adapter.deliver(&ToPlugin::RunDone {
        request: 1,
        code: Some(0),
        cancelled: false,
        truncated: false,
    });

    report(
        "the end of a python listing of 20000, with the first page",
        used,
    );
    assert_eq!(replies_of(&said).len(), 1);
    let (_, used) = adapter.deliver(&call(
        2,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(PAGE)),
    ));
    report("a page of the python list that was made", used);
}

// --- the C# adapter ---

/// `dotnet test` with the console logger as it writes the results of a run of many tests that
/// passed: a line for each.
fn csharp_run_output(tests: usize) -> String {
    let mut text = String::new();
    for n in 0..tests {
        text.push_str(&format!(
            "  Passed Company.Product.Module{}.Tests.ClassName{}.TestCase_{n}(a: {n}, b: \"text {n}\") [{} ms]\n",
            n % 50,
            n % 7,
            n % 40
        ));
    }
    text
}

#[test]
#[ignore = "needs the modules built"]
fn a_piece_of_csharp_run_output_fits_what_the_editor_gives_for_it() {
    let mut adapter = load("trcode_test_csharp_adapter");
    adapter.deliver(&call(
        1,
        method::RUN,
        to_payload(&RunArgs {
            run_id: 1,
            ids: None,
        }),
    ));
    let piece: String = csharp_run_output(2_000).chars().take(64 * 1024).collect();

    let (said, used) = adapter.deliver(&run_output(1, trcode_plugin_api::RunStream::Stdout, piece));

    report_within(
        "a piece of 64 KiB of dotnet test",
        used,
        budget_for(64 * 1024),
    );
    println!("it told {} events", replies_of(&said).len());
}

#[test]
#[ignore = "needs the modules built"]
fn the_end_of_a_csharp_run_in_which_many_tests_failed_fits_the_flat_budget() {
    let mut adapter = load("trcode_test_csharp_adapter");
    adapter.deliver(&call(
        1,
        method::RUN,
        to_payload(&RunArgs {
            run_id: 1,
            ids: None,
        }),
    ));
    let failures = 1_000;
    let mut text = String::new();
    for n in 0..failures {
        text.push_str(&format!(
            "  Failed Ns.Tests.Case{n} [1 ms]\n  Error Message:\n   Assert.Equal() Failure: Values differ\nExpected: {n}\nActual:   0\n  Stack Trace:\n     at Ns.Tests.Case{n}() in /p/Tests.cs:line {}\n",
            n + 1
        ));
    }
    text.push_str("\nTest Run Failed.\nTotal tests: 1000\n");
    let chars: Vec<char> = text.chars().collect();
    let mut most = 0;
    for piece in chars.chunks(64 * 1024) {
        let (_, used) = adapter.deliver(&run_output(
            1,
            trcode_plugin_api::RunStream::Stdout,
            piece.iter().collect(),
        ));
        most = most.max(used);
    }
    report_within(
        "a piece of 64 KiB of failures of dotnet test",
        most,
        budget_for(64 * 1024),
    );

    let (said, used) = adapter.deliver(&ToPlugin::RunDone {
        request: 1,
        code: Some(1),
        cancelled: false,
        truncated: false,
    });

    report("the end of a run of 1000 failed tests", used);
    println!("it told {} events", replies_of(&said).len());
}

#[test]
#[ignore = "needs the modules built"]
fn the_end_of_a_big_csharp_listing_and_its_first_page_fit_the_flat_budget() {
    let mut adapter = load("trcode_test_csharp_adapter");
    adapter.deliver(&call(
        1,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(0)),
    ));
    // `pwd` says where the project is, and then `dotnet test --list-tests` names 20,000 tests.
    adapter.deliver(&run_output(
        1,
        trcode_plugin_api::RunStream::Stdout,
        "/work/big\n".to_owned(),
    ));
    let (said, _) = adapter.deliver(&ToPlugin::RunDone {
        request: 1,
        code: Some(0),
        cancelled: false,
        truncated: false,
    });
    assert!(
        matches!(said.as_slice(), [FromPlugin::Run { .. }]),
        "{said:?}"
    );
    let mut listing = String::from("The following Tests are available:\n");
    for n in 0..20_000 {
        listing.push_str(&format!(
            "    Company.Product.Module{}.Tests.ClassName.TestCase_{n}(a: {n}, b: \"text\")\n",
            n % 100
        ));
    }
    let chars: Vec<char> = listing.chars().collect();
    let mut most = 0;
    for piece in chars.chunks(64 * 1024) {
        let (_, used) = adapter.deliver(&run_output(
            2,
            trcode_plugin_api::RunStream::Stdout,
            piece.iter().collect(),
        ));
        most = most.max(used);
    }
    report_within(
        "a piece of 64 KiB of dotnet test --list-tests",
        most,
        budget_for(64 * 1024),
    );

    let (said, used) = adapter.deliver(&ToPlugin::RunDone {
        request: 2,
        code: Some(0),
        cancelled: false,
        truncated: false,
    });

    report(
        "the end of a csharp listing of 20000, with the first page",
        used,
    );
    assert_eq!(replies_of(&said).len(), 1);
    let (_, used) = adapter.deliver(&call(
        3,
        method::DISCOVER,
        to_payload(&DiscoverArgs::page_at(PAGE)),
    ));
    report("a page of the csharp list that was made", used);
}

// --- asking again: what the first answer built is dropped ---

#[test]
#[ignore = "needs the modules built"]
fn find_tests_again_on_a_pane_that_has_the_tests_fits_the_budget() {
    for tests in [3_000, 20_000] {
        let mut pane = pane_with(tests);

        let (_, used) = pane.deliver(&ToPlugin::Press {
            button: "find".into(),
        });

        report(&format!("find tests again with {tests} known"), used);
    }
}

#[test]
#[ignore = "needs the modules built"]
fn the_second_listing_of_a_big_project_ends_within_the_flat_budget() {
    for tests in [3_000, 20_000] {
        let mut adapter = load("trcode_test_rust_adapter");
        let document = listing_of(tests);
        let chars: Vec<char> = document.chars().collect();
        let list_it = |adapter: &mut Module_, request: u64| {
            adapter.deliver(&call(
                request,
                method::DISCOVER,
                to_payload(&DiscoverArgs::page_at(0)),
            ));
            for piece in chars.chunks(64 * 1024) {
                adapter.deliver(&run_output(
                    request,
                    trcode_plugin_api::RunStream::Stdout,
                    piece.iter().collect(),
                ));
            }
            adapter.deliver(&ToPlugin::RunDone {
                request,
                code: Some(0),
                cancelled: false,
                truncated: false,
            })
        };
        // The commands of the adapter are numbered from 1.
        let (_, first) = list_it(&mut adapter, 1);
        let (_, second) = list_it(&mut adapter, 2);

        report(&format!("the end of the first listing of {tests}"), first);
        report(&format!("the end of the second listing of {tests}"), second);
    }
}

/// The JSON of a listing of `tests` tests in a few binaries, as nextest writes it.
fn listing_of(tests: usize) -> String {
    let binaries = 20;
    let suites: Vec<String> = (0..binaries)
        .map(|binary| {
            let cases: Vec<String> = (0..tests / binaries)
                .map(|n| {
                    format!(
                        r#""module::deeper::case_{n}":{{"kind":"test","ignored":false,"filter-match":{{"status":"matches"}}}}"#
                    )
                })
                .collect();
            format!(
                r#""crate-{binary}::bin/tool":{{"binary-id":"crate-{binary}::bin/tool","kind":"bin","testcases":{{{}}}}}"#,
                cases.join(",")
            )
        })
        .collect();
    format!(r#"{{"rust-suites":{{{}}}}}"#, suites.join(","))
}
