//! Extract metadata from the AST without evaluating any script code.

use std::fmt;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Declaration, Expression, ImportExpression, ObjectPropertyKind, PropertyKey,
    PropertyKind, Statement, VariableDeclarationKind,
};
use oxc_ast_visit::Visit;
use oxc_parser::{ParseOptions, Parser};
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedScript {
    pub meta: WorkflowMeta,
    pub body: String,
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

fn check_runtime_syntax(source: &str, body: &str) -> Result<(), ScriptError> {
    let runtime = rquickjs::Runtime::new().map_err(|cause| error(source, 0, cause.to_string()))?;
    runtime.set_memory_limit(64 * 1024 * 1024);
    let context =
        rquickjs::Context::full(&runtime).map_err(|cause| error(source, 0, cause.to_string()))?;
    context.with(|ctx| {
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
            ScriptError { message, line }
        })
    })
}

fn error(source: &str, offset: usize, message: impl Into<String>) -> ScriptError {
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
    match expression {
        Expression::StringLiteral(string) => Ok(Value::String(
            string.value.as_str().ok_or_else(fail)?.to_owned(),
        )),
        Expression::BooleanLiteral(boolean) => Ok(Value::Bool(boolean.value)),
        Expression::NullLiteral(_) => Ok(Value::Null),
        Expression::NumericLiteral(number) => Number::from_f64(number.value)
            .map(Value::Number)
            .ok_or_else(fail),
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

/// Parse JavaScript and its first exported constant without executing it.
///
/// # Errors
/// Returns a line-aware error for syntax, imports, executable or invalid metadata.
pub fn parse_script(source: &str) -> Result<ParsedScript, ScriptError> {
    if source.len() > 64 * 1024 * 1024 {
        return Err(error(source, 0, "script exceeds 64 MiB"));
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs())
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            ..ParseOptions::default()
        })
        .parse();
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
    body.replace_range(start..start + "export".len(), "");
    check_runtime_syntax(source, &body)?;
    Ok(ParsedScript { meta, body })
}
