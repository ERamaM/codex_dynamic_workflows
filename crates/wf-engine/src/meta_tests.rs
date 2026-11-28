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

#[test]
fn typescript_syntax_error_reports_accurate_line_number() {
    let source = "export const meta={name:'a',description:'b'};\ntype Result = string;\nconst value: Result = ;";
    assert_eq!(parse_script(source).unwrap_err().line, Some(3));
}

#[test]
fn rejects_typescript_with_runtime_emission_or_module_dependencies() {
    let head = "export const meta={name:'a',description:'b'};\n";
    for body in [
        "enum Value { One }",
        "namespace Value { export const one = 1; }",
        "class Value { constructor(public one: number) {} }",
        "import type { Value } from 'x';",
        "export type Value = number;",
    ] {
        let error = parse_script(&format!("{head}{body}")).unwrap_err();
        assert_eq!(error.line, Some(2), "{error}");
        assert!(
            error.message.contains("type-stripping")
                || error.message.contains("additional exports"),
            "{error}"
        );
    }
}

#[test]
fn args_schema_rejects_external_schemas_and_non_schema_values() {
    let head = "export const meta={name:'a',description:'b',argsSchema:";
    for schema in [
        "{'$ref':'https://example.invalid/schema'}",
        "{type:'unknown'}",
        "[]",
        "false",
        "null",
    ] {
        let result = parse_script(&format!("{head}{schema}}};"));
        assert!(result.is_err(), "{schema}");
    }
    assert!(parse_script(&format!("{head}{{type:'object'}}}};")).is_ok());
}

#[test]
fn parse_script_reuses_syntax_runtime_without_leaking_state_between_scripts() {
    let count = crate::meta::syntax_runtime_allocations();
    for _ in 0..3 {
        assert!(
            parse_script("export const meta={name:'a',description:'b'}; const x = 1; return x;")
                .is_ok()
        );
        assert!(parse_script("export const meta={name:'a',description:'b'}; const x = ;").is_err());
    }
    assert!(crate::meta::syntax_runtime_allocations() - count <= 1);
}
#[test]
fn ts_file_with_single_generic_call_strips_types_cleanly() {
    let source =
        "export const meta={name:'generic',description:'test'}; return Array<number>(3).length;";
    let parsed = super::parse_script_with_hint(source, true).unwrap();
    assert!(parsed.is_typescript());
    assert!(!parsed.body.contains("<number>"));
}
