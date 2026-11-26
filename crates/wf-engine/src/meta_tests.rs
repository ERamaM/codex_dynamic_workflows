use crate::parse_script;
use wf_core::SandboxMode;

#[test]
fn parses_literal_meta_and_defaults_to_read_only() {
    let parsed = parse_script("export const meta = { name: 'audit', description: 'Review', phases: [{title: 'Scan'}] }; return args;").unwrap();
    assert_eq!(parsed.meta.name, "audit");
    assert_eq!(parsed.meta.sandbox, SandboxMode::ReadOnly);
    assert_eq!(parsed.meta.phases[0].title, "Scan");
    assert!(!parsed.body.contains("export"));
    assert!(parsed.body.contains("const meta"));
}

#[test]
fn rejects_missing_noninitial_and_executable_meta() {
    for source in [
        "return 1;",
        "log('runs'); export const meta = {name:'a', description:'b'};",
        "export const meta = {name: variable, description:'b'};",
        "export const meta = makeMeta();",
        "export const meta = {...other, name:'a', description:'b'};",
        "export const meta = {name: `a${value}`, description:'b'};",
        "export let meta = {name:'a', description:'b'};",
        "export const meta = {name:'a', description:'b', sandbox:'danger-full-access'};",
        "export const meta = {name:'a', description:'b', get phases() { return []; }};",
        "export const meta = {['name']: 'a', description:'b'};",
        "export const meta = {name:'a', name:'b', description:'b'};",
    ] {
        let error = parse_script(source).unwrap_err();
        assert!(error.line.is_some(), "{source}: {error:?}");
    }
}

#[test]
fn reports_line_for_syntax_error() {
    let error =
        parse_script("export const meta={name:'a',description:'b'};\nconst a = ;").unwrap_err();
    assert_eq!(error.line, Some(2));
}

#[test]
fn rejects_static_import() {
    assert!(
        parse_script("export const meta={name:'a',description:'b'}; import x from 'fs';").is_err()
    );
}

#[test]
fn dynamic_import_rejected_at_parse() {
    let source = "export const meta={name:'a',description:'b'};\nasync function load() { return import('example'); }";
    assert_eq!(parse_script(source).unwrap_err().line, Some(2));
}

#[test]
fn preserves_source_and_top_level_await_return() {
    let source = "// header\nexport /* comment */ const meta={name:'a',description:'b'};\nreturn await agent('Review');";
    let parsed = parse_script(source).unwrap();
    assert!(
        parsed
            .body
            .starts_with("// header\n /* comment */ const meta=")
    );
    assert!(parsed.body.ends_with("return await agent('Review');"));
}
