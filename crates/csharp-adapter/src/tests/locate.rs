use crate::locate::{Locator, failure_location, filterable, method_of};

#[test]
fn the_name_a_filter_takes_is_the_name_without_the_arguments_and_made_of_what_a_name_is() {
    assert_eq!(filterable("Fx.Tests.A.B"), Some("Fx.Tests.A.B"));
    assert_eq!(filterable("Fx.Tests.A.B(a: 1, b: 2)"), Some("Fx.Tests.A.B"));
    assert_eq!(
        filterable("Fx.Tests.Inner+Deeper.C"),
        Some("Fx.Tests.Inner+Deeper.C")
    );
    // Nothing that could be part of the filter's own language is let through.
    assert_eq!(filterable("A.B&C"), None);
    assert_eq!(filterable("A.B|C"), None);
    assert_eq!(filterable("A.B(c)~D"), Some("A.B"));
    assert_eq!(filterable("A.B`1.C"), None);
    assert_eq!(filterable("NoDots"), None);
    assert_eq!(filterable(""), None);
    assert_eq!(method_of("Fx.Tests.A.B(a: 1)"), Some("B"));
    assert_eq!(
        method_of("Fx.Tests.Inner+Deeper.Nested_works"),
        Some("Nested_works")
    );
}

#[test]
fn the_first_frame_in_the_project_is_the_place_of_a_failure() {
    let trace = "Stack Trace:\n   at Lib.Thing() in /usr/lib/x/Thing.cs:line 3\n   at Fx.Tests.A.B() in /p/Tests/A.cs:line 14\n   at System.X()\n";

    let place = failure_location(trace, "/p").unwrap();

    assert_eq!((place.path.as_str(), place.line), ("Tests/A.cs", 14));
}

#[test]
fn a_frame_outside_the_project_or_with_no_file_is_no_place() {
    assert!(failure_location("   at A.B() in /elsewhere/A.cs:line 3\n", "/p").is_none());
    assert!(failure_location("   at A.B() in /p/../x/A.cs:line 3\n", "/p").is_none());
    assert!(failure_location("   at System.Reflection.X(Object a)\n", "/p").is_none());
    assert!(failure_location("   at A.B() in /p:line 3\n", "/p").is_none());
    // A folder that only starts like the root is not in it.
    assert!(failure_location("   at A.B() in /pp/A.cs:line 3\n", "/p").is_none());
}

#[test]
fn windows_paths_are_places_too() {
    let place = failure_location(
        "   at A.B() in C:\\work\\p\\Tests\\A.cs:line 7\n",
        "C:\\work\\p",
    )
    .unwrap();
    assert_eq!((place.path.as_str(), place.line), ("Tests/A.cs", 7));
}

#[test]
fn the_declaration_of_the_method_is_where_the_code_is_and_not_a_call_of_it() {
    let mut locator = Locator::new("Add_works");
    locator.feed(
        "./Tests/Other.cs:4:        Add_works();\n./Tests/Notes.txt:1:public void Add_works()\n",
    );
    locator.feed("./Tests/Helper.cs:9:        var x = Run(this, Add_works(1));\n");
    locator.feed("./Tests/CalcTests.cs:12:    public void Add_works()\n./Tests/CalcTests.cs:40:    public void Add_works(int a)\n");

    let found = locator.finish().unwrap();

    assert_eq!(
        (found.path.as_str(), found.line),
        ("Tests/CalcTests.cs", 12)
    );
    assert_eq!(found.column, 17, "the name, from 1");
}

#[test]
fn a_search_that_found_only_calls_has_no_place() {
    let mut locator = Locator::new("Add_works");
    locator.feed("./A.cs:3:    Add_works();\n");
    assert!(locator.finish().is_none());
}
