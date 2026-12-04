use super::fixture;
use crate::list::{Collector, method_name, split};

fn collected(text: &str) -> Vec<(String, String, String)> {
    let mut collector = Collector::default();
    collector.feed(text);
    let table = collector.finish();
    (0..table.len())
        .map(|row| {
            (
                table.id(row).to_owned(),
                table.name(row).to_owned(),
                table.group(row).to_owned(),
            )
        })
        .collect()
}

#[test]
fn the_names_after_the_marker_are_the_tests_with_the_class_as_their_group() {
    let tests = collected(&fixture("list.txt"));

    assert_eq!(tests.len(), 7);
    assert_eq!(
        tests[0],
        (
            "Fx.Tests.CalcTests.Add_works".to_owned(),
            "Add_works".to_owned(),
            "Fx.Tests.CalcTests".to_owned()
        )
    );
    // The arguments of a theory's row are part of the name, and its dots do not make a class.
    assert_eq!(
        tests[2].0,
        "Fx.Tests.CalcTests.Add_theory(a: 1, b: 1, want: 2)"
    );
    assert_eq!(tests[2].1, "Add_theory(a: 1, b: 1, want: 2)");
    assert_eq!(tests[2].2, "Fx.Tests.CalcTests");
    // A class inside a class has a plus in its name.
    assert_eq!(tests[6].2, "Fx.Tests.Inner+Deeper");
    assert_eq!(tests[6].1, "Nested_works");
}

#[test]
fn what_the_build_and_the_runner_say_is_not_a_test() {
    let tests = collected(&fixture("list.txt"));

    assert!(tests.iter().all(|(id, _, _)| id.starts_with("Fx.Tests.")));
    assert!(
        collected("  Determining projects to restore...\nVSTest version 17.11.2 (x64)\n")
            .is_empty()
    );
}

#[test]
fn a_list_with_the_tests_of_two_projects_has_them_all() {
    let tests = collected(
        "The following Tests are available:\n    A.T1\n    A.T2\n\nTest run for b.dll\nThe following Tests are available:\n    B.T1\n",
    );

    let ids: Vec<&str> = tests.iter().map(|(id, _, _)| id.as_str()).collect();
    assert_eq!(ids, ["A.T1", "A.T2", "B.T1"]);
}

#[test]
fn a_project_with_no_tests_has_an_empty_list() {
    assert!(
        collected(
            "No test is available in /p/x.dll. Make sure that test discoverers are registered.\n"
        )
        .is_empty()
    );
}

#[test]
fn the_list_is_the_same_however_the_text_is_cut() {
    let text = fixture("list.txt");
    let whole = collected(&text);
    for size in [1, 5, 33] {
        let mut collector = Collector::default();
        let characters: Vec<char> = text.chars().collect();
        for piece in characters.chunks(size) {
            collector.feed(&piece.iter().collect::<String>());
        }
        assert_eq!(collector.finish().len(), whole.len(), "pieces of {size}");
    }
}

#[test]
fn a_last_line_with_no_newline_is_read() {
    let tests = collected("The following Tests are available:\n    A.B.C");
    assert_eq!(tests.len(), 1);
}

#[test]
fn splitting_a_name_is_by_the_last_dot_before_the_arguments() {
    assert_eq!(split("A.B.C"), ("A.B", "C"));
    assert_eq!(split("A.B.C(x: 1.5, y: a.b)"), ("A.B", "C(x: 1.5, y: a.b)"));
    assert_eq!(split("Alone"), ("", "Alone"));
    assert_eq!(method_name("A.B.C(x: 1)"), "A.B.C");
    assert_eq!(method_name("A.B.C"), "A.B.C");
}
