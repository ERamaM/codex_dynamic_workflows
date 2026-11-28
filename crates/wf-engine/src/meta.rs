//! Extract metadata from the AST without evaluating any script code.

use std::{fmt, sync::Arc};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Declaration, Expression, ImportExpression, ObjectPropertyKind, PropertyKey,
    PropertyKind, Statement, UnaryOperator, VariableDeclarationKind,
};
use oxc_ast_visit::Visit;
use oxc_parser::{ParseOptions, Parser, ParserReturn};
use oxc_span::{GetSpan, SourceType};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use wf_core::SandboxMode;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhaseMeta {
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowMeta {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub sandbox: SandboxMode,
    #[serde(default)]
    pub phases: Vec<PhaseMeta>,
    #[serde(default, alias = "when_to_use")]
    pub when_to_use: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cache_by_repo_state: bool,
}

impl WorkflowMeta {
    /// # Errors
    /// Reports an invalid schema or argument value with the failing JSON pointer.
    pub fn validate_args(&self, arguments: &Value) -> Result<(), String> {
        let Some(schema) = &self.args_schema else {
            return Ok(());
        };
        let validator = crate::schema::compile(schema)?;
        if let Err(mut errors) = validator.validate(arguments)
            && let Some(error) = errors.next()
        {
            let path = error.instance_path.to_string();
            let path = if path.is_empty() { "/" } else { &path };
            return Err(format!("invalid workflow args at {path}: {error}"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedScript {
    pub meta: WorkflowMeta,
    pub body: String,
    pub(crate) source_map: Option<Arc<crate::typescript::SourceMap>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    pub message: String,
    pub line: Option<u32>,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(line) = self.line {
            write!(f, "line {line}: {}", self.message)
        } else {
            f.write_str(&self.message)
        }
    }
}

impl std::error::Error for ScriptError {}

#[cfg(test)]
thread_local! { static SYNTAX_ALLOCATIONS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
pub(crate) fn syntax_runtime_allocations() -> u32 {
    SYNTAX_ALLOCATIONS.with(std::cell::Cell::get)
}

fn new_syntax_runtime() -> Result<rquickjs::Runtime, rquickjs::Error> {
    #[cfg(test)]
    SYNTAX_ALLOCATIONS.with(|count| count.set(count.get() + 1));
    let runtime = rquickjs::Runtime::new()?;
    runtime.set_memory_limit(64 * 1024 * 1024);
    Ok(runtime)
}

thread_local! {
    static SYNTAX_RUNTIME: std::cell::OnceCell<rquickjs::Runtime> = const { std::cell::OnceCell::new() };
}

fn syntax_runtime() -> Result<rquickjs::Runtime, rquickjs::Error> {
    SYNTAX_RUNTIME.with(|cached| {
        if let Some(runtime) = cached.get() {
            return Ok(runtime.clone());
        }
        let runtime = new_syntax_runtime()?;
        let _ = cached.set(runtime.clone());
        Ok(runtime)
    })
}

fn check_runtime_syntax(source: &str, script: &ParsedScript) -> Result<(), ScriptError> {
    let runtime = syntax_runtime().map_err(|cause| error(source, 0, cause.to_string()))?;
    let context =
        rquickjs::Context::full(&runtime).map_err(|cause| error(source, 0, cause.to_string()))?;
    let body = &script.body;
    let result = context.with(|ctx| {
        // Module::declare compiles but does not evaluate the function or its body.
        rquickjs::Module::declare(
            ctx.clone(),
            "workflow.js",
            format!("async function __workflow(){{{body}\n}}"),
        )
        .map(|_| ())
        .map_err(|cause| {
            let message = rquickjs::CaughtError::from_error(&ctx, cause).to_string();
            let line = message
                .lines()
                .find_map(|text| {
                    text.split("workflow.js:")
                        .nth(1)?
                        .split(':')
                        .next()?
                        .parse()
                        .ok()
                })
                .or(Some(1));
            let line = line.map(|line| script.source_line(line, 1));
            let message = script.map_error(&message, 0, "workflow.js:");
            ScriptError { message, line }
        })
    });
    drop(context);
    runtime.run_gc();
    result
}

pub(crate) fn error(source: &str, offset: usize, message: impl Into<String>) -> ScriptError {
    let line = source
        .as_bytes()
        .iter()
        .take(offset)
        .filter(|byte| **byte == b'\n')
        .count()
        .saturating_add(1);
    ScriptError {
        message: message.into(),
        line: u32::try_from(line).ok(),
    }
}

#[derive(Default)]
struct DynamicImport(Option<usize>);

impl<'a> Visit<'a> for DynamicImport {
    fn visit_import_expression(&mut self, expression: &ImportExpression<'a>) {
        self.0.get_or_insert(expression.span.start as usize);
    }
}

fn literal(source: &str, expression: &Expression<'_>, depth: usize) -> Result<Value, ScriptError> {
    let fail = || {
        error(
            source,
            expression.span().start as usize,
            "meta must contain only pure literals (depth <= 64)",
        )
    };
    if depth > 64 {
        return Err(fail());
    }
    match expression.get_inner_expression() {
        Expression::StringLiteral(string) => Ok(Value::String(
            string.value.as_str().ok_or_else(fail)?.to_owned(),
        )),
        Expression::BooleanLiteral(boolean) => Ok(Value::Bool(boolean.value)),
        Expression::NullLiteral(_) => Ok(Value::Null),
        Expression::NumericLiteral(number) => Number::from_f64(number.value)
            .map(Value::Number)
            .ok_or_else(fail),
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::UnaryNegation => {
            let Expression::NumericLiteral(number) = unary.argument.get_inner_expression() else {
                return Err(fail());
            };
            Number::from_f64(-number.value)
                .map(Value::Number)
                .ok_or_else(fail)
        }
        Expression::ArrayExpression(array) => array
            .elements
            .iter()
            .map(|element| literal(source, element.as_expression().ok_or_else(fail)?, depth + 1))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Expression::ObjectExpression(object) => {
            let mut values = Map::new();
            for property in &object.properties {
                let ObjectPropertyKind::ObjectProperty(property) = property else {
                    return Err(fail());
                };
                if property.computed
                    || property.method
                    || property.shorthand
                    || property.kind != PropertyKind::Init
                {
                    return Err(fail());
                }
                let key = match &property.key {
                    PropertyKey::StaticIdentifier(identifier) => identifier.name.as_str(),
                    PropertyKey::StringLiteral(string) => string.value.as_str().ok_or_else(fail)?,
                    _ => return Err(fail()),
                };
                if values.contains_key(key) {
                    return Err(error(
                        source,
                        property.span.start as usize,
                        "duplicate metadata property",
                    ));
                }
                values.insert(key.to_owned(), literal(source, &property.value, depth + 1)?);
            }
            Ok(Value::Object(values))
        }
        _ => Err(fail()),
    }
}

/// Parse JavaScript or type-only TypeScript and its exported metadata without execution.
///
/// # Errors
/// Returns a line-aware error for syntax, imports, executable or invalid metadata.
pub fn parse_script(source: &str) -> Result<ParsedScript, ScriptError> {
    parse_script_with_hint(source, false)
}

/// Parse a workflow, using its explicit TypeScript source format when requested.
///
/// # Errors
/// Returns a line-aware error for invalid syntax or metadata.
pub fn parse_script_with_hint(
    source: &str,
    is_typescript: bool,
) -> Result<ParsedScript, ScriptError> {
    if source.len() > 64 * 1024 * 1024 {
        return Err(error(source, 0, "script exceeds 64 MiB"));
    }
    let allocator = Allocator::default();
    let (parsed, typescript) = if is_typescript {
        (parse_source(&allocator, source, SourceType::ts()), true)
    } else {
        parse_js_or_ts(&allocator, source)
    };
    if let Some(diagnostic) = parsed.diagnostics.first() {
        let offset = diagnostic
            .labels
            .first()
            .map_or(0, oxc_span::LabeledSpan::offset);
        return Err(error(source, offset as usize, diagnostic.to_string()));
    }
    let program = parsed.program;
    let fail = || {
        error(
            source,
            0,
            "script must start with export const meta = { ... }",
        )
    };
    if !program.directives.is_empty() {
        return Err(fail());
    }
    let Some(Statement::ExportDeclaration(export)) = program.body.first() else {
        return Err(fail());
    };
    let Declaration::VariableDeclaration(variable) = &export.declaration else {
        return Err(fail());
    };
    if variable.kind != VariableDeclarationKind::Const || variable.declarations.len() != 1 {
        return Err(fail());
    }
    let declaration = &variable.declarations[0];
    if !matches!(&declaration.id, BindingPattern::BindingIdentifier(id) if id.name == "meta") {
        return Err(fail());
    }
    let expression = declaration.init.as_ref().ok_or_else(fail)?;
    let value = literal(source, expression, 0)?;
    validate_args_schema(source, expression.span().start as usize, &value)?;
    let meta: WorkflowMeta = serde_json::from_value(value)
        .map_err(|cause| error(source, expression.span().start as usize, cause.to_string()))?;
    if meta.name.trim().is_empty() {
        return Err(error(
            source,
            expression.span().start as usize,
            "meta.name cannot be empty",
        ));
    }
    for statement in program.body.iter().skip(1) {
        if matches!(
            statement,
            Statement::ImportDeclaration(_)
                | Statement::ExportDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportNamedDeclaration(_)
                | Statement::ExportDefaultDeclaration(_)
                | Statement::ExportAllDeclaration(_)
        ) {
            return Err(error(
                source,
                statement.span().start as usize,
                "imports and additional exports are unavailable",
            ));
        }
    }
    let mut dynamic_import = DynamicImport::default();
    dynamic_import.visit_program(&program);
    if let Some(offset) = dynamic_import.0 {
        return Err(error(source, offset, "dynamic imports are unavailable"));
    }
    let mut body = source.to_owned();
    let start = export.span.start as usize;
    let source_map = if typescript {
        body.replace_range(start..start + "export".len(), "      ");
        let (code, map) = crate::typescript::strip(&body)?;
        body = code;
        Some(Arc::new(map))
    } else {
        body.replace_range(start..start + "export".len(), "");
        None
    };
    let script = ParsedScript {
        meta,
        body,
        source_map,
    };
    check_runtime_syntax(source, &script)?;
    Ok(script)
}

fn validate_args_schema(source: &str, offset: usize, meta: &Value) -> Result<(), ScriptError> {
    let Some(schema) = meta.get("argsSchema") else {
        return Ok(());
    };
    if !schema.is_object() {
        return Err(error(
            source,
            offset,
            "meta.argsSchema must be a JSON Schema object",
        ));
    }
    crate::schema::compile(schema)
        .map(|_| ())
        .map_err(|cause| error(source, offset, format!("meta.argsSchema: {cause}")))
}

pub(crate) fn parse_source<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    kind: SourceType,
) -> ParserReturn<'a> {
    Parser::new(allocator, source, kind)
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            ..ParseOptions::default()
        })
        .parse()
}

pub(crate) fn parse_js_or_ts<'a>(
    allocator: &'a Allocator,
    source: &'a str,
) -> (ParserReturn<'a>, bool) {
    let javascript = parse_source(allocator, source, SourceType::mjs());
    if javascript.diagnostics.is_empty() {
        (javascript, false)
    } else {
        (parse_source(allocator, source, SourceType::ts()), true)
    }
}

impl ParsedScript {
    #[must_use]
    pub fn is_typescript(&self) -> bool {
        self.source_map.is_some()
    }

    fn source_line(&self, line: u32, column: u32) -> u32 {
        self.source_map
            .as_ref()
            .map_or(line, |map| map.line(line, column))
    }

    pub(crate) fn map_error(&self, message: &str, line_offset: u32, prefix: &str) -> String {
        let mut output = String::with_capacity(message.len());
        for line in message.split_inclusive('\n') {
            let Some((start, location)) = line.split_once(prefix) else {
                output.push_str(line);
                continue;
            };
            let digits = location.bytes().take_while(u8::is_ascii_digit).count();
            let number = location[..digits]
                .parse::<u32>()
                .ok()
                .and_then(|n| n.checked_sub(line_offset))
                .filter(|n| *n > 0);
            let Some(number) = number else {
                output.push_str(line);
                continue;
            };
            let suffix = &location[digits..];
            let column = suffix
                .strip_prefix(':')
                .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
                .unwrap_or(1);
            let mapped = self.source_line(number, column);
            let filename = if self.source_map.is_some() {
                "workflow.ts:"
            } else {
                "workflow.js:"
            };
            output.push_str(start);
            output.push_str(filename);
            output.push_str(&mapped.to_string());
            output.push_str(suffix);
        }
        output
    }
}
