use trcode_test_protocol::Status;

use super::fixture;
use crate::output::{Outcome, RunParser, Step};

fn read(text: &str) -> (Vec<Step>, RunParser) {
    let mut parser = RunParser::default();
    let mut steps = parser.feed(text);
    steps.extend(parser.finish());
    (steps, parser)
}

fn ended(steps: &[Step]) -> Vec<&Outcome> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Ended(outcome) => Some(outcome),
            Step::Started { .. } => None,
        })
        .collect()
}

fn outcome<'a>(steps: &'a [Step], package: &str, name: &str) -> &'a Outcome {
    ended(steps)
        .into_iter()
        .find(|outcome| outcome.package == package && outcome.name == name)
        .unwrap_or_else(|| panic!("no {package} {name}"))
}

#[test]
fn each_test_of_a_run_is_told_when_it_starts_and_when_it_ends() {
    let (steps, _) = read(&fixture("run.jsonl"));

    assert_eq!(
        steps.first(),
        Some(&Step::Started {
            package: "example.com/fx".into(),
            name: "TestAdd".into()
        })
    );
    let results: Vec<_> = ended(&steps)
        .iter()
        .map(|o| (o.package.as_str(), o.name.as_str(), o.status))
        .collect();
    assert_eq!(
        results,
        [
            ("example.com/fx", "TestAdd", Status::Passed),
            ("example.com/fx", "TestFails", Status::Failed),
            ("example.com/fx", "TestSkipped", Status::Skipped),
            ("example.com/fx", "TestSub", Status::Failed),
            ("example.com/fx/inner", "TestAdd", Status::Passed),
            ("example.com/fx", "TestPanics", Status::Failed),
        ]
    );
}

#[test]
fn a_failed_test_has_what_it_wrote_without_the_lines_every_test_has() {
    let (steps, _) = read(&fixture("run.jsonl"));

    let failed = outcome(&steps, "example.com/fx", "TestFails");

    assert_eq!(
        failed.message,
        "fx_test.go:12: got 2, want 3\n--- FAIL: TestFails (0.00s)"
    );
}

#[test]
fn a_test_that_passed_or_was_skipped_has_no_message() {
    let (steps, _) = read(&fixture("run.jsonl"));

    assert_eq!(outcome(&steps, "example.com/fx", "TestAdd").message, "");
    assert_eq!(outcome(&steps, "example.com/fx", "TestSkipped").message, "");
}

#[test]
fn a_subtest_has_no_row_and_what_it_wrote_is_in_its_test() {
    let (steps, _) = read(&fixture("run.jsonl"));

    let names: Vec<_> = ended(&steps).iter().map(|o| o.name.as_str()).collect();
    assert!(!names.iter().any(|name| name.contains('/')), "{names:?}");
    let parent = outcome(&steps, "example.com/fx", "TestSub");
    assert!(
        parent.message.contains("the subtest broke"),
        "{}",
        parent.message
    );
}

#[test]
fn a_panic_is_the_message_of_the_test_it_stopped() {
    let (steps, _) = read(&fixture("run.jsonl"));

    let panicked = outcome(&steps, "example.com/fx", "TestPanics");

    assert!(
        panicked
            .message
            .contains("index out of range [2] with length 0"),
        "{}",
        panicked.message
    );
    assert!(panicked.message.contains("/work/fx/fx_test.go:28"));
}

#[test]
fn two_packages_may_have_a_test_of_one_name() {
    let (steps, _) = read(&fixture("run.jsonl"));

    let adds = ended(&steps)
        .into_iter()
        .filter(|outcome| outcome.name == "TestAdd")
        .count();
    assert_eq!(adds, 2);
}

#[test]
fn the_time_is_in_milliseconds() {
    let text = r#"{"Action":"run","Package":"p","Test":"TestA"}
{"Action":"pass","Package":"p","Test":"TestA","Elapsed":1.2345}
"#;

    let (steps, _) = read(text);

    assert_eq!(outcome(&steps, "p", "TestA").duration_ms, 1235);
}

#[test]
fn a_package_that_does_not_build_says_what_the_compiler_said() {
    let (steps, parser) = read(&fixture("run_build_failed.jsonl"));

    assert_eq!(parser.packages_not_built(), 1);
    assert!(
        parser.build_errors().contains("cannot range over b.N"),
        "{}",
        parser.build_errors()
    );
    // The package that did build ran its test.
    let names: Vec<_> = ended(&steps).iter().map(|o| o.package.as_str()).collect();
    assert_eq!(names, ["example.com/fx/inner"]);
}

#[test]
fn a_run_where_everything_built_has_no_build_errors() {
    let (_, parser) = read(&fixture("run.jsonl"));

    assert_eq!(parser.packages_not_built(), 0);
    assert_eq!(parser.build_errors(), "");
}

#[test]
fn what_go_printed_that_is_no_event_is_kept_to_say_why_nothing_ran() {
    let (steps, parser) = read("go: go.mod file not found in current directory\n");

    assert!(steps.is_empty());
    assert_eq!(
        parser.other_output(),
        "go: go.mod file not found in current directory"
    );
}

#[test]
fn the_output_can_come_in_any_pieces() {
    let text = fixture("run.jsonl");
    let whole = read(&text).0;
    let mut parser = RunParser::default();
    let mut pieces = Vec::new();

    for piece in text.chars().collect::<Vec<_>>().chunks(7) {
        pieces.extend(parser.feed(&piece.iter().collect::<String>()));
    }
    pieces.extend(parser.finish());

    assert_eq!(pieces, whole);
}

#[test]
fn what_a_test_wrote_is_kept_only_up_to_a_limit() {
    let mut text = String::from("{\"Action\":\"run\",\"Package\":\"p\",\"Test\":\"TestBig\"}\n");
    for _ in 0..2_000 {
        text.push_str("{\"Action\":\"output\",\"Package\":\"p\",\"Test\":\"TestBig\",\"Output\":\"a line of the test's output\\n\"}\n");
    }
    text.push_str("{\"Action\":\"fail\",\"Package\":\"p\",\"Test\":\"TestBig\",\"Elapsed\":0}\n");

    let (steps, _) = read(&text);

    let message = &outcome(&steps, "p", "TestBig").message;
    assert!(message.len() < 5_000, "{}", message.len());
}
