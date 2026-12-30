use etchy_core::warnings_of_both;

#[test]
fn a_warning_about_both_revisions_is_given_once() {
    let list = |all: &[&str]| all.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
    let said = |old: &[&str], new: &[&str]| warnings_of_both(&list(old), &list(new));
    assert_eq!(
        said(&["a: x", "b: y"], &["c: z", "b: y"]),
        ["old a: x", "old and new b: y", "new c: z"]
    );
    // None of them gets lost if one side has it more often.
    assert_eq!(said(&["a"], &["a", "a"]), ["old and new a", "new a"]);
    assert_eq!(said(&["a", "a"], &["a"]), ["old and new a", "old a"]);
    assert_eq!(said(&[], &[]), [""; 0]);
}
