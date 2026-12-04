use super::fixture;
use crate::list::{Collector, node};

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
fn the_node_ids_of_pytest_are_the_tests_with_the_file_as_their_group() {
    let tests = collected(&fixture("collect.txt"));

    assert_eq!(tests.len(), 10);
    assert_eq!(
        tests[0],
        (
            "tests/test_calc.py::test_add".to_owned(),
            "test_add".to_owned(),
            "tests/test_calc.py".to_owned()
        )
    );
    // A class is part of the name, and so are the parameters, spaces and all.
    assert_eq!(tests[4].1, "test_params[x y-z-x yz]");
    assert_eq!(tests[7].1, "TestGroup::test_method");
    assert_eq!(tests[7].0, "tests/test_calc.py::TestGroup::test_method");
}

#[test]
fn what_is_not_a_test_in_the_list_is_left_out() {
    let tests = collected(&fixture("collect.txt"));

    // The errors section, the summary and the interruption have no node ids.
    assert!(tests.iter().all(|(id, _, _)| !id.contains("ERROR")));
    assert!(tests.iter().all(|(id, _, _)| id.starts_with("tests/")));
    assert!(node("10 tests collected, 1 error in 0.05s").is_none());
    assert!(node("ERROR tests/test_bad.py::x - boom").is_none());
    assert!(node("FAILED tests/a.py::t - assert 1").is_none());
    assert!(node("==== ERRORS ====").is_none());
    assert!(node("    return a::b").is_none());
    assert!(node("").is_none());
}

#[test]
fn a_file_that_is_named_like_an_option_is_not_a_test() {
    assert!(node("--rootdir=/x::test").is_none());
    assert_eq!(node("a.py::t"), Some(("a.py", "t")));
}

#[test]
fn the_list_is_the_same_however_the_text_is_cut() {
    let text = fixture("collect.txt");
    let whole = collected(&text);
    for size in [1, 3, 17] {
        let mut collector = Collector::default();
        let characters: Vec<char> = text.chars().collect();
        for piece in characters.chunks(size) {
            collector.feed(&piece.iter().collect::<String>());
        }
        let table = collector.finish();
        assert_eq!(table.len(), whole.len(), "pieces of {size}");
    }
}

#[test]
fn a_last_line_with_no_newline_is_read() {
    let tests = collected("a.py::one\nb.py::two");
    assert_eq!(tests.len(), 2);
}
