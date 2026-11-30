use super::java_code_name_spans;

#[test]
fn candidate_spans_skip_literals_and_comments_for_later_physical_proof() {
    let source = r#"class C { String text = "dt13.NestedShape$Major"; // dt13.NestedShape$Major
/* dt13.NestedShape$Major */ Object value = dt13.NestedShape$Major.FIRST; }"#;
    let spans = java_code_name_spans(source, "dt13.NestedShape$Major").unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!(&source[spans[0].0..spans[0].1], "dt13.NestedShape$Major");
    let source = "𐐀Root$Node$Part.FIRST; 𐐀𐐀Root$Node$Part; 𐐀Root$Node$Part𐐀;";
    let spans = java_code_name_spans(source, "𐐀Root$Node$Part").unwrap();
    assert_eq!(spans, vec![(0, "𐐀Root$Node$Part".len())]);
    assert!(
        java_code_name_spans(source, "𐐀Root$Node")
            .unwrap()
            .is_empty()
    );
}
