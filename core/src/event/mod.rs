//! 事件系统模块

pub mod redact;
mod service;
mod types;

pub use crate::domain::RequestEvent;
pub use redact::EventServiceConfig;
pub use service::{EventExport, EventService};
pub use types::{ChangeEvent, EventDraft, EventSink, NoopEventSink, event_to_response_spec};

/// 旧称兼容
pub use ChangeEvent as RuleChangeEvent;
