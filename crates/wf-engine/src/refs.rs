//! Advisory static references; discovery never evaluates script code.
use oxc_allocator::Allocator;
use oxc_ast::ast::{Argument, CallExpression, Expression, ObjectProperty, PropertyKey};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{ParseOptions, Parser};
use oxc_span::SourceType;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScriptRefs {
    pub agent_types: Vec<String>,
    pub workflows: Vec<String>,
    pub dynamic: bool,
}

impl<'a> Visit<'a> for ScriptRefs {
    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        let key = match &property.key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
            PropertyKey::StringLiteral(s) => s.value.as_str(),
            _ => None,
        };
        if property.computed && key.is_none() {
            self.dynamic = true;
        }
        if key == Some("agentType") {
            if !property.method
                && let Expression::StringLiteral(value) = &property.value
                && let Some(value) = value.value.as_str()
            {
                self.agent_types.push(value.into());
            } else {
                self.dynamic = true;
            }
        }
        walk::walk_object_property(self, property);
    }
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &call.callee {
            if id.name == "workflow" {
                match call.arguments.first() {
                    Some(Argument::StringLiteral(value)) if value.value.as_str().is_some() => self
                        .workflows
                        .push(value.value.as_str().unwrap_or("").into()),
                    _ => self.dynamic = true,
                }
            } else if id.name == "agent"
                && let Some(options) = call.arguments.get(1)
            {
                if let Argument::ObjectExpression(object) = options {
                    if object
                        .properties
                        .iter()
                        .any(|p| matches!(p, oxc_ast::ast::ObjectPropertyKind::SpreadProperty(_)))
                    {
                        self.dynamic = true;
                    }
                } else {
                    self.dynamic = true;
                }
            }
        }
        walk::walk_call_expression(self, call);
    }
}

#[must_use]
pub fn scan_refs(source: &str) -> ScriptRefs {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs())
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            ..ParseOptions::default()
        })
        .parse();
    let mut refs = ScriptRefs::default();
    refs.visit_program(&parsed.program);
    refs.agent_types.sort();
    refs.agent_types.dedup();
    refs.workflows.sort();
    refs.workflows.dedup();
    refs.dynamic |= !parsed.diagnostics.is_empty();
    refs
}

#[cfg(test)]
mod tests {
    #[test]
    fn scan_refs_finds_literals_and_flags_dynamic() {
        let refs = super::scan_refs(
            "export const meta={name:'refs',description:'test'}; await agent('x',{agentType:'explore'});await agent('x',{agentType:args.role});await workflow('child');await workflow(args.child);throw Error('MUST NOT EXECUTE');",
        );
        assert_eq!(refs.agent_types, vec!["explore"]);
        assert_eq!(refs.workflows, vec!["child"]);
        assert!(refs.dynamic);
        let refs = super::scan_refs(
            "// agentType: 'fake'\nconst s=\"agentType:'fake'\";agent('x',{agentType:'explore'});",
        );
        assert_eq!(refs.agent_types, vec!["explore"]);
        assert!(!refs.dynamic);
    }
}
