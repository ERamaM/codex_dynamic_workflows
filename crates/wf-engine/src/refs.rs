//! Advisory static references; discovery never evaluates script code.
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, CallExpression, Expression, IdentifierReference, ObjectProperty, PropertyKey,
};
use oxc_ast_visit::{Visit, walk};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScriptRefs {
    pub agent_types: Vec<String>,
    pub workflows: Vec<String>,
    pub workflow_paths: Vec<String>,
    pub dynamic: bool,
}

fn dynamic_agent_options(options: Option<&Argument<'_>>) -> bool {
    match options {
        None => false,
        Some(Argument::ObjectExpression(object)) => object.properties.iter().any(|property| {
            matches!(
                property,
                oxc_ast::ast::ObjectPropertyKind::SpreadProperty(_)
            )
        }),
        Some(_) => true,
    }
}

impl<'a> Visit<'a> for ScriptRefs {
    fn visit_identifier_reference(&mut self, identifier: &IdentifierReference<'a>) {
        self.dynamic |= matches!(identifier.name.as_str(), "agent" | "workflow");
    }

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
        self.dynamic |= call
            .arguments
            .iter()
            .any(|arg| matches!(arg, Argument::SpreadElement(_)));
        if let Expression::StaticMemberExpression(member) = &call.callee
            && matches!(&member.object, Expression::Identifier(id) if id.name == "agent")
            && matches!(member.property.name.as_str(), "try" | "session")
        {
            let options = usize::from(member.property.name == "try");
            self.dynamic |= dynamic_agent_options(call.arguments.get(options));
            self.visit_arguments(&call.arguments);
            return;
        }
        if let Expression::Identifier(id) = &call.callee {
            if id.name == "workflow" {
                match call.arguments.first() {
                    Some(Argument::StringLiteral(value)) if value.value.as_str().is_some() => self
                        .workflows
                        .push(value.value.as_str().unwrap_or("").into()),
                    Some(Argument::ObjectExpression(object)) => {
                        self.dynamic |= object.properties.len() != 1;
                        let path = object.properties.iter().find_map(|property| {
                            let oxc_ast::ast::ObjectPropertyKind::ObjectProperty(property) =
                                property
                            else {
                                return None;
                            };
                            let key = match &property.key {
                                PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                                PropertyKey::StringLiteral(s) => s.value.as_str(),
                                _ => None,
                            };
                            if key != Some("scriptPath") {
                                return None;
                            }
                            if let Expression::StringLiteral(value) = &property.value {
                                value.value.as_str()
                            } else {
                                None
                            }
                        });
                        if let Some(path) = path {
                            self.workflow_paths.push(path.into());
                        } else {
                            self.dynamic = true;
                        }
                    }
                    _ => self.dynamic = true,
                }
            } else if id.name == "agent" {
                self.dynamic |= dynamic_agent_options(call.arguments.get(1));
            }
            // A direct call is resolved above. Visit argument references separately.
            self.visit_arguments(&call.arguments);
        } else {
            walk::walk_call_expression(self, call);
        }
    }
}

#[must_use]
pub fn scan_refs(source: &str) -> ScriptRefs {
    let allocator = Allocator::default();
    let (parsed, _) = crate::meta::parse_js_or_ts(&allocator, source);
    let mut refs = ScriptRefs::default();
    refs.visit_program(&parsed.program);
    refs.agent_types.sort();
    refs.agent_types.dedup();
    refs.workflows.sort();
    refs.workflows.dedup();
    refs.workflow_paths.sort();
    refs.workflow_paths.dedup();
    refs.dynamic |= !parsed.diagnostics.is_empty();
    refs
}

#[cfg(test)]
mod tests {
    #[test]
    fn scan_refs_recognizes_static_agent_try_and_agent_session_without_dynamic_flag() {
        let refs = super::scan_refs(
            "await agent.try('review',{agentType:'review'}); const session = await agent.session({agentType:'explore'});",
        );
        assert_eq!(refs.agent_types, ["explore", "review"]);
        assert!(!refs.dynamic);
        assert!(super::scan_refs("await agent.session(args.options);").dynamic);
        assert!(super::scan_refs("await agent.try('review',{...args.options});").dynamic);
    }

    #[test]
    fn scan_refs_marks_dynamic_on_aliased_or_spread_calls() {
        assert!(super::scan_refs("const launch = agent; launch('review');").dynamic);
        assert!(super::scan_refs("workflow('child', ...params);").dynamic);
    }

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

    #[test]
    fn scan_refs_finds_script_paths_and_warns_about_overriding_spreads() {
        let refs = super::scan_refs("workflow({scriptPath:'child.js'});");
        assert_eq!(refs.workflow_paths, vec!["child.js"]);
        assert!(!refs.dynamic);
        assert!(super::scan_refs("workflow({scriptPath:'child.js',...args});").dynamic);
    }
}
