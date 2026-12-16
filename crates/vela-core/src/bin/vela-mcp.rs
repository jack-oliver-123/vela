use anyhow::{bail, Result};
use rmcp::{
    model::{
        CallToolRequestParams, CallToolResponse, Implementation, InitializeRequestParams,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
        ToolAnnotations,
    },
    service::{RequestContext, RoleServer},
    ErrorData as McpError, ServerHandler, ServiceExt,
};
use serde_json::Value;
use std::path::PathBuf;
use vela_core::mcp_server;

struct VelaMcp {
    home: PathBuf,
    tools: Vec<Tool>,
    allow_write: bool,
}

impl VelaMcp {
    fn new(home: PathBuf, allow_write: bool) -> Self {
        let tools = mcp_server::tools(allow_write)
            .into_iter()
            .map(|def| {
                let schema: rmcp::model::JsonObject =
                    serde_json::from_value(def.schema).expect("内置工具 Schema 必须有效");
                let annotations = if def.name == "prompt_send" {
                    ToolAnnotations::default()
                        .read_only(false)
                        .destructive(false)
                        .idempotent(false)
                } else {
                    ToolAnnotations::default().read_only(true)
                };
                Tool::new(def.name, def.description, schema).with_annotations(annotations)
            })
            .collect();
        Self {
            home,
            tools,
            allow_write,
        }
    }
}

impl ServerHandler for VelaMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("vela-mcp", vela_core::VERSION))
            .with_instructions(if self.allow_write {
                "Vela 本机工具，已启用 prompt_send。所有调用均记录审计。"
            } else {
                "Vela 本机只读工具。所有调用均记录审计。"
            })
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ServerConfig, McpError> {
        let supported = self.supported_protocol_versions();
        if !supported.contains(&request.protocol_version) {
            return Err(McpError::unsupported_protocol_version(
                request.protocol_version,
                &supported,
            ));
        }
        let config = self.negotiate_initialize(&request)?;
        context.peer.set_peer_info(request);
        Ok(config)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult {
            tools: self.tools.clone(),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.into_owned();
        let args = Value::Object(request.arguments.unwrap_or_default());
        let client = context
            .peer
            .peer_info()
            .map(|info| info.client_info.name.clone());
        let home = self.home.clone();
        let allow_write = self.allow_write;
        // Git and SQLite both block. Complete the audit in the same worker even
        // if the client disconnects while the query is running.
        tokio::task::spawn_blocking(move || {
            mcp_server::invoke(&home, client.as_deref(), &name, args, allow_write).map(Into::into)
        })
        .await
        .map_err(|error| McpError::internal_error(error.to_string(), None))?
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let home = vela_core::home()?;
    let allow_write = match args.as_slice() {
        [group, command] if group == "skill" && command == "sync" => {
            let file = mcp_server::generate_skill(&home)?;
            println!("已生成 {}", file.display());
            return Ok(());
        }
        [] => false,
        [command] if command == "serve" => false,
        [command, flag] if command == "serve" && flag == "--allow-write" => true,
        _ => bail!("用法: vela-mcp [serve [--allow-write]] | skill sync"),
    };
    let server = VelaMcp::new(home, allow_write)
        .serve(rmcp::transport::stdio())
        .await?;
    server.waiting().await?;
    Ok(())
}
