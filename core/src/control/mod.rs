//! 控制层模块（Tauri / MCP / 未来 Server 共用）

pub mod error;
pub mod nacos;
pub mod profile;
pub mod runtime;
pub mod service;
pub mod settings;
pub mod transfer;
pub mod types;

pub use error::{ControlError, ControlResult};
pub use service::ControlService;
pub use settings::{McpSettings, SettingsPatch, SettingsService};
