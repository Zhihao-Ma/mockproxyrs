//! MCP（Model Context Protocol）服务器模块
//!
//! 让 AI 客户端通过标准 MCP 协议管理 Mock 规则、场景、事件、Nacos 与导入导出。
//!
//! - [`protocol`] - JSON-RPC 消息分发（传输无关）
//! - [`tools`] - 工具定义与分发（薄适配：仅调 [`crate::control::ControlService`]）
//! - [`server`] - Streamable HTTP 传输（仅回环 + Host/Origin 校验）
//! - [`manager`] - 生命周期管理（默认随应用启动，MCP-02）

mod manager;
mod protocol;
mod server;
mod tools;

pub use manager::McpManager;
pub use protocol::{INVALID_PARAMS, LATEST_PROTOCOL_VERSION, handle_message};
pub use server::{DEFAULT_MCP_PORT, McpHttpServer, McpStatus, endpoint_url};
pub use tools::{McpTools, ToolResult};
