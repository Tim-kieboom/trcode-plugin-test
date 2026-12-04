use trcode_test_protocol::Status;

use super::fixture;
use crate::output::{Outcome, RunParser, Step, result_line};

fn ended(steps: &[Step]) -> Vec<&Outcome> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Ended(outcome) => Some(outcome),
            Step::Started { .. } => None,
        })
        .collect()
}

fn whole() -> (RunParser, Vec<Step>) {
    let mut parser = RunParser::new("/p");
    let mut steps = parser.feed(&fixture("run.txt"));
    steps.extend(parser.finish());
    (parser, steps)
}

fn by_id<'a>(outcomes: &[&'a Outcome], id: &str) -> &'a Outcome {
    outcomes
        .iter()
        .find(|outcome| outcome.id == id)
        .copied()
        .unwrap_or_else(|| panic!("{id}"))
}

#[test]
fn every_test_of_the_run_is_told_once_with_how_it_ended() {
    let (parser, steps) = whole();

    let told = ended(&steps);

    assert_eq!(told.len(), 7);
    assert_eq!(parser.results(), 7);
    let status = |id: &str| by_id(&told, id).status;
    assert_eq!(status("Fx.Tests.Inner+Deeper.Nested_works"), Status::Passed);
    assert_eq!(status("Fx.Tests.CalcTests.Add_works"), Status::Passed);
    assert_eq!(
        status("Fx.Tests.CalcTests.Add_theory(a: 1, b: 1, want: 2)"),
        Status::Passed
    );
    assert_eq!(
        status("Fx.Tests.CalcTests.Add_theory(a: 2, b: 2, want: 5)"),
        Status::Failed
    );
    assert_eq!(status("Fx.Tests.CalcTests.Add_fails"), Status::Failed);
    assert_eq!(status("Fx.Tests.CalcTests.Throws_one"), Status::Failed);
    assert_eq!(status("Fx.Tests.CalcTests.Skipped_one"), Status::Skipped);
    // Each is started before it ends.
    for outcome in &told {
        let started = steps
            .iter()
            .position(|step| matches!(step, Step::Started { id } if *id == outcome.id))
            .unwrap();
        let ended_at = steps
            .iter()
            .position(|step| matches!(step, Step::Ended(o) if o.id == outcome.id))
            .unwrap();
        assert!(started < ended_at);
    }
}

#[test]
fn a_test_that_failed_has_its_message_and_the_place_its_trace_names() {
    let (_, steps) = whole();
    let told = ended(&steps);

    let failed = by_id(&told, "Fx.Tests.CalcTests.Add_fails");

    assert!(
        failed
            .message
            .contains("Assert.Equal() Failure: Values differ"),
        "{}",
        failed.message
    );
    assert!(failed.message.contains("Expected: 4") && failed.message.contains("Actual:   3"));
    assert!(
        !failed.message.starts_with("Error Message:"),
        "{}",
        failed.message
    );
    let place = failed.location.as_ref().unwrap();
    assert_eq!((place.path.as_str(), place.line), ("CalcTests.cs", 14));
    // The fixture says `[< 1 ms]` for it.
    assert_eq!(failed.duration_ms, 0);
    // An exception has its own words and place.
    let thrown = by_id(&told, "Fx.Tests.CalcTests.Throws_one");
    assert!(
        thrown
            .message
            .contains("System.InvalidOperationException : boom")
    );
    assert_eq!(thrown.location.as_ref().unwrap().line, 33);
}

#[test]
fn what_one_failure_wrote_is_not_in_the_next_and_the_summary_is_not_in_the_last() {
    let (_, steps) = whole();
    let told = ended(&steps);

    for outcome in &told {
        assert!(
            !outcome.message.contains("Total tests"),
            "{}",
            outcome.message
        );
        assert!(
            !outcome.message.contains("Test Run Failed"),
            "{}",
            outcome.message
        );
    }
    let first = by_id(&told, "Fx.Tests.CalcTests.Add_fails");
    assert!(!first.message.contains("boom"), "{}", first.message);
    assert!(
        by_id(&told, "Fx.Tests.CalcTests.Add_works")
            .message
            .is_empty()
    );
}

#[test]
fn the_lines_the_framework_writes_itself_are_not_part_of_anything() {
    let (parser, steps) = whole();

    assert!(
        ended(&steps)
            .iter()
            .all(|outcome| !outcome.message.contains("[xUnit.net"))
    );
    assert!(!parser.other_output().contains("[xUnit.net"));
}

#[test]
fn the_same_tests_are_told_however_the_text_is_cut() {
    let text = fixture("run.txt");
    let (_, steps) = whole();
    let expected: Vec<String> = ended(&steps)
        .iter()
        .map(|o| format!("{} {:?} {} {:?}", o.id, o.status, o.message, o.location))
        .collect();
    for size in [1, 7, 64] {
        let mut parser = RunParser::new("/p");
        let mut told = Vec::new();
        let characters: Vec<char> = text.chars().collect();
        for piece in characters.chunks(size) {
            told.extend(parser.feed(&piece.iter().collect::<String>()));
        }
        told.extend(parser.finish());
        let got: Vec<String> = ended(&told)
            .iter()
            .map(|o| format!("{} {:?} {} {:?}", o.id, o.status, o.message, o.location))
            .collect();
        assert_eq!(got, expected, "pieces of {size}");
    }
}

#[test]
fn a_project_that_does_not_build_has_its_errors_and_no_tests() {
    let mut parser = RunParser::new("/p");
    parser.feed(&fixture("build_error.txt"));
    parser.finish();

    assert_eq!(parser.results(), 0);
    let errors = parser.build_errors();
    assert!(errors.contains("error CS0116"), "{errors}");
    assert_eq!(errors.lines().count(), 1);
}

#[test]
fn the_lines_of_a_result_are_read_with_names_that_have_brackets_and_other_durations() {
    assert_eq!(
        result_line("  Passed A.B.C(a: [1, 2], b: x) [3 ms]"),
        Some(("Passed", "A.B.C(a: [1, 2], b: x)", 3))
    );
    assert_eq!(
        result_line("  Failed A.B.C [< 1 ms]"),
        Some(("Failed", "A.B.C", 0))
    );
    assert_eq!(
        result_line("  Passed A.B.C [1.5 s]"),
        Some(("Passed", "A.B.C", 1500))
    );
    assert_eq!(
        result_line("  Skipped A.B.C [2 m]"),
        Some(("Skipped", "A.B.C", 120_000))
    );
    assert_eq!(result_line("  Passed A.B.C"), Some(("Passed", "A.B.C", 0)));
    // What is not a result: a message that starts like one is indented more, and so are traces.
    assert_eq!(result_line("   Passed is a word"), None);
    assert_eq!(result_line("Passed A.B.C [1 ms]"), None);
    assert_eq!(result_line("  Error Message:"), None);
    assert_eq!(result_line("  Passed "), None);
}

#[test]
fn a_message_line_that_starts_like_a_result_after_the_text_is_still_part_of_the_failure() {
    let mut parser = RunParser::new("/p");
    let mut steps = parser.feed("  Failed A.B.C [1 ms]\n  Error Message:\n   Expected Passed\n  Stack Trace:\n     at A.B.C() in /p/A.cs:line 5\n");
    steps.extend(parser.finish());

    let told = ended(&steps);
    assert_eq!(told.len(), 1);
    assert!(told[0].message.contains("Expected Passed"));
    assert_eq!(told[0].location.as_ref().unwrap().line, 5);
}

#[test]
fn a_failure_in_the_last_lines_with_no_summary_is_told_at_the_end() {
    let mut parser = RunParser::new("/p");
    let live = parser.feed("  Failed A.B.C [1 ms]\n  Error Message:\n   boom\n");
    let late = parser.finish();

    assert!(ended(&live).is_empty());
    assert_eq!(ended(&late).len(), 1);
}

#[test]
fn many_failures_are_told_as_their_blocks_end_and_not_all_at_the_end() {
    let mut parser = RunParser::new("/p");
    let mut text = String::new();
    for n in 0..300 {
        text.push_str(&format!(
            "  Failed A.B.T{n} [1 ms]\n  Error Message:\n   boom {n}\n  Stack Trace:\n     at A.B.T{n}() in /p/A.cs:line {}\n",
            n + 1
        ));
    }
    text.push_str("\nTest Run Failed.\nTotal tests: 300\n");

    let live = parser.feed(&text);
    let late = parser.finish();

    assert_eq!(ended(&live).len(), 300);
    assert!(ended(&late).is_empty());
    assert!(ended(&live)[299].message.contains("boom 299"));
}
