use crate::locate::{Locator, file_of, function_of};

#[test]
fn the_function_of_a_node_id_is_its_last_name_without_the_parameters() {
    assert_eq!(function_of("tests/a.py::test_x"), Some("test_x"));
    assert_eq!(function_of("tests/a.py::TestG::test_y"), Some("test_y"));
    assert_eq!(function_of("tests/a.py::test_p[1-2]"), Some("test_p"));
    assert_eq!(function_of("tests/a.py::test_p[a::b]"), Some("test_p"));
    assert_eq!(function_of("tests/a.py"), None);
    assert_eq!(function_of("tests/a.py::weird name"), None);
    assert_eq!(file_of("tests/a.py::TestG::test_y"), Some("tests/a.py"));
}

#[test]
fn the_first_line_in_the_file_of_the_test_is_where_it_is() {
    let mut locator = Locator::new("tests/test_a.py");
    locator
        .feed("./other/test_a.py:3:def test_one():\n./tests/test_a.py:7:    def test_one(self):\n");
    locator.feed("./tests/test_a.py:30:def test_one(");

    let found = locator.finish().unwrap();

    assert_eq!(found.path, "tests/test_a.py");
    assert_eq!(found.line, 7);
    assert_eq!(
        found.column, 9,
        "the name, from 1, after the indent and `def `"
    );
}

#[test]
fn a_search_that_found_it_in_no_such_file_has_no_place() {
    let mut locator = Locator::new("tests/test_a.py");
    locator.feed("./elsewhere.py:3:def test_one():\n");
    assert!(locator.finish().is_none());
}
