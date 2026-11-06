#![allow(clippy::unwrap_used)] // Parse checked-in documentation fixtures only.
#[test]
fn every_documented_example_parses() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut count = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "js") {
            let source = std::fs::read_to_string(&path).unwrap();
            wf_engine::parse_script(&source).unwrap();
            count += 1;
        }
    }
    assert!(count >= 2);
}
