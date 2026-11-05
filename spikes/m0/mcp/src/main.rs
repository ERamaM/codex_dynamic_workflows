//! Disposable M0 `QuickJS` and MCP compatibility probe.

use rmcp::{
    ServerHandler, ServiceExt, handler::server::router::tool::ToolRouter,
    model::ServerCapabilities, model::ServerConfig, tool, tool_handler, tool_router,
};

#[derive(Debug, Clone)]
struct Ping {
    tool_router: ToolRouter<Self>,
    reply: &'static str,
}

#[tool_router]
impl Ping {
    fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
            reply: "pong",
        }
    }

    #[tool(description = "M0 connectivity probe")]
    fn ping(&self) -> String {
        self.reply.to_owned()
    }

    #[tool(description = "Request explicit M0 approval through MCP elicitation")]
    async fn approve(context: rmcp::service::RequestContext<rmcp::RoleServer>) -> String {
        use rmcp::model::{
            BooleanSchema, ElicitRequestParams, ElicitationSchema, PrimitiveSchemaDefinition,
        };
        let schema = ElicitationSchema::builder()
            .required_property(
                "approved",
                PrimitiveSchemaDefinition::Boolean(BooleanSchema::default()),
            )
            .build();
        let Ok(schema) = schema else {
            return "schema error".to_owned();
        };
        let response = context
            .peer
            .create_elicitation_with_timeout(
                ElicitRequestParams::FormElicitationParams {
                    meta: None,
                    message: "Approve M0 probe only?".to_owned(),
                    requested_schema: schema,
                },
                Some(std::time::Duration::from_secs(10)),
            )
            .await;
        format!("{response:?}")
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Ping {
    fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> impl std::future::Future<Output = Result<rmcp::model::ListToolsResult, rmcp::ErrorData>>
    + Send
    + '_ {
        std::future::ready(Ok(rmcp::model::ListToolsResult::with_all_items(
            self.tool_router.list_all(),
        )))
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
}

fn quickjs_probe() -> Result<String, rquickjs::Error> {
    let runtime = rquickjs::Runtime::new()?;
    runtime.set_memory_limit(64 * 1024 * 1024);
    let context = rquickjs::Context::full(&runtime)?;
    context.with(|ctx| ctx.eval("[typeof process, typeof fetch, typeof require].join(',')"))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|arg| arg == "--quickjs") {
        println!("{}", quickjs_probe()?);
        return Ok(());
    }
    if let Some(path) = std::env::var_os("M0_PROBE_START_FILE") {
        std::fs::write(path, b"started")?;
    }
    for name in ["WT_SESSION", "WSL_DISTRO_NAME", "TMUX", "TMUX_PANE"] {
        eprintln!(
            "{name}: {}",
            if std::env::var_os(name).is_some() {
                "present"
            } else {
                "absent"
            }
        );
    }
    let server = Ping::new().serve(rmcp::transport::stdio()).await?;
    server.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn quickjs_runs_without_ambient_io() {
        assert_eq!(
            super::quickjs_probe().unwrap(),
            "undefined,undefined,undefined"
        );
    }

    #[test]
    fn ping_returns_pong() {
        assert_eq!(super::Ping::new().ping(), "pong");
    }
}
