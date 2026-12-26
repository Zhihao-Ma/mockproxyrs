use crate::error::{MockproxyrsError, Result};
use rquickjs::{Context, Runtime};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

pub const SCRIPT_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
const SCRIPT_STACK_LIMIT_BYTES: usize = 1024 * 1024;

/// 脚本引擎配置
#[derive(Debug, Clone)]
pub struct ScriptPoolConfig {
    pub timeout_ms: u64,
    pub queue_timeout_ms: u64,
    pub max_concurrency: usize,
    pub memory_limit_bytes: usize,
    pub stack_limit_bytes: usize,
}

impl Default for ScriptPoolConfig {
    fn default() -> Self {
        Self {
            timeout_ms: 1000,
            queue_timeout_ms: 1500,
            max_concurrency: 4,
            memory_limit_bytes: SCRIPT_MEMORY_LIMIT_BYTES,
            stack_limit_bytes: SCRIPT_STACK_LIMIT_BYTES,
        }
    }
}

/// JS 脚本引擎。
///
/// 每次执行创建全新 Runtime + Context（内存/栈限制、独占 interrupt handler），
/// 由 Semaphore 限制并发，天然隔离请求间状态与超时，且单个被中断的 Runtime 直接丢弃。
#[derive(Clone)]
pub struct ScriptEngine {
    config: Arc<ScriptPoolConfig>,
    permits: Arc<Semaphore>,
}

impl ScriptEngine {
    /// 创建默认引擎
    pub fn new() -> Result<Self> {
        Self::with_config(ScriptPoolConfig::default())
    }

    pub fn with_config(config: ScriptPoolConfig) -> Result<Self> {
        let max = config.max_concurrency.max(1);
        Ok(Self {
            config: Arc::new(config),
            permits: Arc::new(Semaphore::new(max)),
        })
    }

    pub fn config(&self) -> &ScriptPoolConfig {
        &self.config
    }

    pub async fn acquire_permit(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        let queue_timeout = Duration::from_millis(self.config.queue_timeout_ms.max(1));
        tokio::time::timeout(queue_timeout, self.permits.clone().acquire_owned())
            .await
            .map_err(|_| MockproxyrsError::ScriptBusy("script queue timed out".into()))?
            .map_err(|_| MockproxyrsError::ScriptBusy("script pool closed".into()))
    }

    /// 校验脚本语法（不执行用户脚本体）。
    pub fn validate(&self, script: &str) -> Result<()> {
        let runtime = new_runtime(&self.config)?;
        let context = Context::full(&runtime).map_err(to_script_error)?;
        let source = format!("new Function({})", json_string_literal(script));
        context.with(|ctx| {
            ctx.eval::<(), _>(source)
                .map_err(|e| to_detailed_script_error(&ctx, e))
        })
    }

    /// 执行闭包（使用全新 Runtime/Context 与本次专属超时）
    pub(crate) fn run_isolated<T>(
        config: &ScriptPoolConfig,
        timeout_ms: u64,
        f: impl for<'js> FnOnce(rquickjs::Ctx<'js>) -> Result<T>,
    ) -> Result<T> {
        let runtime = new_runtime(config)?;
        let context = Context::full(&runtime).map_err(to_script_error)?;
        let started_at = Instant::now();
        let timeout = Duration::from_millis(timeout_ms.max(1));
        runtime.set_interrupt_handler(Some(Box::new(move || started_at.elapsed() >= timeout)));
        let result = context.with(f);
        runtime.set_interrupt_handler(None);
        match result {
            Err(err) if started_at.elapsed() >= timeout => {
                let _ = err;
                Err(MockproxyrsError::ScriptTimeout(format!(
                    "script exceeded {}ms",
                    timeout_ms.max(1)
                )))
            }
            other => other,
        }
    }
}

fn new_runtime(config: &ScriptPoolConfig) -> Result<Runtime> {
    let runtime = Runtime::new().map_err(to_script_error)?;
    runtime.set_memory_limit(config.memory_limit_bytes);
    runtime.set_max_stack_size(config.stack_limit_bytes);
    Ok(runtime)
}

fn json_string_literal(value: &str) -> String {
    serde_json::to_string(value).expect("serializing a string literal cannot fail")
}

/// 将 rquickjs 错误转换为统一的 MockproxyrsError::Script。
pub(crate) fn to_script_error(error: rquickjs::Error) -> MockproxyrsError {
    MockproxyrsError::Script(error.to_string())
}

/// 捕获 JS 异常的详细信息（message + stack），方便调试。
/// 自动修正 IIFE 包装导致的 +1 行号偏移。
pub(crate) fn to_detailed_script_error(
    ctx: &rquickjs::Ctx<'_>,
    error: rquickjs::Error,
) -> MockproxyrsError {
    let caught = ctx.catch();
    if let Some(obj) = caught.as_object() {
        let message: Option<String> = obj.get("message").ok();
        let stack: Option<String> = obj.get("stack").ok();
        match (message, stack) {
            // message 在前（host 错误码前缀如 KEY_REF_NOT_FOUND: 保留在这里），stack 供定位
            (Some(msg), Some(stack)) => {
                return MockproxyrsError::Script(adjust_line_numbers(&format!(
                    "{}\n{}",
                    msg, stack
                )));
            }
            (Some(msg), None) => {
                return MockproxyrsError::Script(adjust_line_numbers(&msg));
            }
            (None, Some(stack)) => {
                return MockproxyrsError::Script(adjust_line_numbers(&stack));
            }
            (None, None) => {}
        }
    }
    MockproxyrsError::Script(adjust_line_numbers(&error.to_string()))
}

/// 修正 `<input>:N:C` 中的行号 N → N-3（抵消 IIFE 包装的偏移）。
pub(crate) fn adjust_line_numbers(text: &str) -> String {
    let re = regex::Regex::new(r"<input>:(\d+):(\d+)").expect("static regex");
    re.replace_all(text, |caps: &regex::Captures| {
        let line: usize = caps[1].parse().unwrap_or(1);
        let col: usize = caps[2].parse().unwrap_or(1);
        format!("<input>:{}:{}", line.saturating_sub(3), col)
    })
    .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_accepts_valid_script() {
        let engine = ScriptEngine::new().unwrap();
        let result = engine.validate("return { code: 0 };");
        assert!(result.is_ok());
    }

    #[test]
    fn test_validate_rejects_syntax_error() {
        let engine = ScriptEngine::new().unwrap();
        let result = engine.validate("return { code: ;");
        assert!(result.is_err());
        assert!(!result.unwrap_err().to_string().is_empty());
    }
}
