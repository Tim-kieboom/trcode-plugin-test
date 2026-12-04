use trcode_test_protocol::Status;

use super::fixture;
use crate::output::{Outcome, RunParser, Step, location_in_for_tests};

fn ended(steps: &[Step]) -> Vec<&Outcome> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Ended(outcome) => Some(outcome),
            Step::Started { .. } => None,
        })
        .collect()
}

fn whole() -> (RunParser, Vec<Step>, Vec<Step>) {
    let mut parser = RunParser::default();
    let live = parser.feed(&fixture("run.txt"));
    let late = parser.finish();
    (parser, live, late)
}

#[test]
fn a_test_that_passed_or_was_skipped_is_told_when_its_line_comes() {
    let (_, live, _) = whole();

    // The tests that failed are told later, when their blocks end: only these come with the lines.
    let told: Vec<(&str, Status)> = ended(&live)
        .iter()
        .filter(|outcome| outcome.status != Status::Failed)
        .map(|outcome| (outcome.id.as_str(), outcome.status))
        .collect();

    assert_eq!(
        told,
        [
            ("tests/test_calc.py::test_add", Status::Passed),
            ("tests/test_calc.py::test_params[1-1-2]", Status::Passed),
            (
                "tests/test_calc.py::test_params[x y-z-x yz]",
                Status::Passed
            ),
            ("tests/test_calc.py::test_skipped", Status::Skipped),
            ("tests/test_calc.py::test_expected_failure", Status::Skipped),
            ("tests/test_calc.py::TestGroup::test_method", Status::Passed),
        ]
    );
    // Each is started before it ends.
    assert!(matches!(&live[0], Step::Started { id } if id == "tests/test_calc.py::test_add"));
}

#[test]
fn a_skipped_test_says_why() {
    let (_, live, _) = whole();

    let skipped = ended(&live)
        .into_iter()
        .find(|outcome| outcome.id.ends_with("::test_skipped"))
        .unwrap();

    assert_eq!(skipped.message, "not now");
}

#[test]
fn a_test_that_failed_is_told_when_its_block_ends_with_its_own_message_and_place() {
    let (_, live, late) = whole();
    assert!(ended(&late).is_empty(), "every block had ended by then");
    // The tests that ended well come first; the others are told as their blocks end.
    let told: Vec<&Outcome> = ended(&live)
        .into_iter()
        .filter(|outcome| outcome.status == Status::Failed)
        .collect();

    // pytest writes the ERRORS section before FAILURES, and the blocks are told in that order.
    let ids: Vec<&str> = told.iter().map(|outcome| outcome.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "tests/test_calc.py::test_error_in_setup",
            "tests/test_calc.py::test_add_fails",
            "tests/test_calc.py::test_params[2-2-5]",
            "tests/test_calc.py::TestGroup::test_raises",
        ]
    );
    assert!(told.iter().all(|outcome| outcome.status == Status::Failed));
    // A fixture that broke has the message of its block under ERRORS, not another test's.
    assert!(
        told[0].message.contains("fixture broke"),
        "{}",
        told[0].message
    );
    assert!(
        told[1].message.contains("assert 3 == 4"),
        "{}",
        told[1].message
    );
    assert!(
        told[2].message.contains("assert 4 == 5"),
        "{}",
        told[2].message
    );
    assert!(
        told[3].message.contains("ValueError: boom"),
        "{}",
        told[3].message
    );
    let place = told[1].location.as_ref().unwrap();
    assert_eq!(
        (place.path.as_str(), place.line),
        ("tests/test_calc.py", 10)
    );
    assert_eq!(told[0].location.as_ref().unwrap().line, 38);
}

#[test]
fn the_files_that_could_not_be_imported_are_kept_apart_from_the_tests() {
    let (parser, _, _) = whole();

    let said = parser.collection_errors();

    assert!(said.contains("ModuleNotFoundError"), "{said}");
    assert!(said.contains("not_a_module"), "{said}");
    assert!(!said.contains("fixture broke"), "{said}");
    assert_eq!(parser.results(), 10);
}

#[test]
fn the_same_tests_are_told_however_the_text_is_cut() {
    let text = fixture("run.txt");
    let (_, live, late) = whole();
    let expected: Vec<String> = ended(&live)
        .iter()
        .chain(ended(&late).iter())
        .map(|outcome| format!("{} {:?} {}", outcome.id, outcome.status, outcome.message))
        .collect();
    for size in [1, 7, 64] {
        let mut parser = RunParser::default();
        let mut steps = Vec::new();
        let characters: Vec<char> = text.chars().collect();
        for piece in characters.chunks(size) {
            steps.extend(parser.feed(&piece.iter().collect::<String>()));
        }
        steps.extend(parser.finish());
        let got: Vec<String> = ended(&steps)
            .iter()
            .map(|outcome| format!("{} {:?} {}", outcome.id, outcome.status, outcome.message))
            .collect();
        assert_eq!(got, expected, "pieces of {size}");
    }
}

#[test]
fn a_fixture_that_breaks_after_a_test_passed_makes_it_one_that_failed() {
    let mut parser = RunParser::default();
    let live = parser.feed(
        "=== test session starts ===\na.py::t PASSED   [ 50%]\na.py::t ERROR   [ 50%]\n=== ERRORS ===\n___ ERROR at teardown of t ___\na.py:3: in fx\nE   boom\n=== short test summary info ===\n",
    );
    let late = parser.finish();

    // The pass was told, and then the failure of the same test when its block ended (at the
    // next section).
    let all: Vec<&Outcome> = ended(&live).into_iter().chain(ended(&late)).collect();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].status, Status::Passed);
    assert_eq!(all[1].status, Status::Failed);
    assert!(all[1].message.contains("boom"));
}

#[test]
fn a_run_with_nothing_in_it_says_what_pytest_wrote_before_the_session() {
    let mut parser = RunParser::default();
    parser.feed("ERROR: usage: pytest [options]\npytest: error: unrecognized arguments: --nope\n");
    parser.finish();

    assert_eq!(parser.results(), 0);
    assert!(parser.other_output().contains("unrecognized arguments"));
}

#[test]
fn only_a_frame_of_the_project_is_a_place() {
    let message = "/usr/lib/python3/site.py:88: in helper\n    x\ntests/test_a.py:12: in test_a\n    assert 1\nE   assert 0\n";
    let place = location_in_for_tests(message).unwrap();
    assert_eq!((place.path.as_str(), place.line), ("tests/test_a.py", 12));
    assert!(location_in_for_tests("/abs/only.py:1: in x\n").is_none());
    assert!(location_in_for_tests("../up.py:1: in x\n").is_none());
    assert!(location_in_for_tests("E   ValueError: boom\n").is_none());
}

#[test]
fn a_test_whose_block_never_came_is_told_at_the_end_with_no_message_but_not_a_thousand() {
    let mut parser = RunParser::default();
    let mut text = String::from("=== test session starts ===\n");
    for n in 0..1_000 {
        text.push_str(&format!("a.py::t{n} FAILED   [ 50%]\n"));
    }
    let live = parser.feed(&text);
    let late = parser.finish();

    assert!(ended(&live).is_empty());
    assert_eq!(ended(&late).len(), 25);
    assert!(
        ended(&late)
            .iter()
            .all(|outcome| outcome.message.is_empty())
    );
}

#[test]
fn the_blocks_of_many_failures_are_told_as_they_end_and_not_all_at_the_end() {
    let mut parser = RunParser::default();
    let mut text = String::from("=== test session starts ===\n");
    for n in 0..200 {
        text.push_str(&format!("a.py::t{n} FAILED   [ 50%]\n"));
    }
    text.push_str("=== FAILURES ===\n");
    for n in 0..200 {
        text.push_str(&format!(
            "___ t{n} ___\na.py:{}: in t{n}\nE   boom {n}\n",
            n + 1
        ));
    }
    text.push_str("=== short test summary info ===\n");

    let live = parser.feed(&text);
    let late = parser.finish();

    assert_eq!(ended(&live).len(), 200);
    assert!(ended(&late).is_empty());
    assert!(ended(&live)[199].message.contains("boom 199"));
    assert_eq!(ended(&live)[199].location.as_ref().unwrap().line, 200);
}
