//! OXC type-only transformation with a compact generated-to-original position map.
use crate::meta::{ScriptError, error, parse_source};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Decorator, FormalParameter, TSEnumDeclaration, TSExportAssignment, TSExternalModuleDeclaration,
    TSImportEqualsDeclaration, TSNamespaceDeclaration, TSNamespaceExportDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{TransformOptions, Transformer, TypeScriptOptions};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SourceMap(Vec<Position>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Position {
    generated_line: u32,
    generated_column: u32,
    source_line: u32,
}

impl SourceMap {
    pub(crate) fn line(&self, line: u32, column: u32) -> u32 {
        let line = line.saturating_sub(1);
        let column = column.saturating_sub(1);
        let offset = self
            .0
            .partition_point(|p| (p.generated_line, p.generated_column) <= (line, column));
        if let Some(position) = offset.checked_sub(1).and_then(|prev| self.0.get(prev))
            && position.generated_line == line
        {
            return position.source_line + 1;
        }
        self.0
            .get(offset)
            .filter(|p| p.generated_line == line)
            .map_or(line + 1, |p| p.source_line + 1)
    }
}

#[derive(Default)]
struct RequiresEmission(Option<usize>);

impl RequiresEmission {
    fn reject(&mut self, offset: u32) {
        if self.0.is_none_or(|first| (offset as usize) < first) {
            self.0 = Some(offset as usize);
        }
    }
}

impl<'a> Visit<'a> for RequiresEmission {
    fn visit_ts_enum_declaration(&mut self, node: &TSEnumDeclaration<'a>) {
        self.reject(node.span.start);
    }
    fn visit_ts_namespace_declaration(&mut self, node: &TSNamespaceDeclaration<'a>) {
        self.reject(node.span.start);
    }
    fn visit_ts_external_module_declaration(&mut self, node: &TSExternalModuleDeclaration<'a>) {
        self.reject(node.span.start);
    }
    fn visit_ts_import_equals_declaration(&mut self, node: &TSImportEqualsDeclaration<'a>) {
        self.reject(node.span.start);
    }
    fn visit_ts_export_assignment(&mut self, node: &TSExportAssignment<'a>) {
        self.reject(node.span.start);
    }
    fn visit_ts_namespace_export_declaration(&mut self, node: &TSNamespaceExportDeclaration<'a>) {
        self.reject(node.span.start);
    }
    fn visit_decorator(&mut self, node: &Decorator<'a>) {
        self.reject(node.span.start);
    }

    fn visit_formal_parameter(&mut self, node: &FormalParameter<'a>) {
        if node.accessibility.is_some() || node.readonly || node.r#override {
            self.reject(node.span.start);
        }
        walk::walk_formal_parameter(self, node);
    }
}

pub(crate) fn strip(source: &str) -> Result<(String, SourceMap), ScriptError> {
    let allocator = Allocator::default();
    let mut parsed = parse_source(&allocator, source, SourceType::ts());
    if let Some(diagnostic) = parsed.diagnostics.first() {
        let offset = diagnostic
            .labels
            .first()
            .map_or(0, oxc_span::LabeledSpan::offset);
        return Err(error(source, offset as usize, diagnostic.to_string()));
    }
    let mut emission = RequiresEmission::default();
    emission.visit_program(&parsed.program);
    if let Some(offset) = emission.0 {
        return Err(error(
            source,
            offset,
            "TypeScript workflows support type-stripping only",
        ));
    }
    let ast = &mut parsed.program;
    let scopes = SemanticBuilder::new().build(ast).semantic.into_scoping();
    let path = Path::new("workflow.ts");
    let options = TransformOptions {
        typescript: TypeScriptOptions {
            allow_namespaces: false,
            ..TypeScriptOptions::default()
        },
        ..TransformOptions::default()
    };
    let transformed = Transformer::new(&allocator, path, &options).build_with_scoping(scopes, ast);
    if let Some(diagnostic) = transformed.diagnostics.first() {
        let offset = diagnostic
            .labels
            .first()
            .map_or(0, oxc_span::LabeledSpan::offset);
        return Err(error(source, offset as usize, diagnostic.to_string()));
    }
    let output = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: Some(path.into()),
            ..CodegenOptions::default()
        })
        .build(ast);
    let mut positions = Vec::new();
    if let Some(map) = output.map {
        positions.extend(map.get_tokens().map(|token| Position {
            generated_line: token.get_dst_line(),
            generated_column: token.get_dst_col(),
            source_line: token.get_src_line(),
        }));
    }
    Ok((output.code, SourceMap(positions)))
}
