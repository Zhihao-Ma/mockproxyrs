// Copyright 2024 mazao
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! 错误类型定义
//!
//! 提供统一的错误类型 [`MockproxyrsError`] 和结果类型别名 [`Result`]。

use thiserror::Error;

/// Mockproxyrs 统一错误类型
///
/// 涵盖所有可能的错误场景，包括 IO、数据库、网络、配置等。
#[derive(Debug, Error)]
pub enum MockproxyrsError {
    /// IO 错误（文件读写、网络连接等）
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    /// 数据库错误（SQLite 操作失败）
    #[error("Database error: {0}")]
    Database(String),

    /// 配置错误（配置解析或验证失败）
    #[error("Config error: {0}")]
    Config(String),

    /// 代理错误（请求转发失败）
    #[error("Proxy error: {0}")]
    Proxy(String),

    /// 解析错误（URL、JSON 等解析失败）
    #[error("Parse error: {0}")]
    Parse(String),

    /// 资源未找到
    #[error("Not found: {0}")]
    NotFound(String),

    /// 资源已存在
    #[error("Already exists: {0}")]
    AlreadyExists(String),

    /// 业务校验失败（参数或关联关系不合法）
    #[error("Validation error: {0}")]
    Validation(String),

    /// 服务未运行
    #[error("Service not running: {0}")]
    ServiceNotRunning(String),

    /// 服务已在运行
    #[error("Service already running: {0}")]
    ServiceAlreadyRunning(String),

    /// 无效地址
    #[error("Invalid address: {0}")]
    InvalidAddress(String),

    /// HTTP 错误
    #[error("HTTP error: {0}")]
    Http(String),

    /// TLS/SSL 错误
    #[error("TLS error: {0}")]
    Tls(String),

    /// 通道错误（事件发送失败）
    #[error("Channel error: {0}")]
    Channel(String),

    /// JS 脚本错误（语法、运行时、返回值校验等）
    #[error("Script error: {0}")]
    Script(String),

    /// 脚本超时
    #[error("Script timeout: {0}")]
    ScriptTimeout(String),

    /// 脚本并发额度耗尽/排队超时
    #[error("Script busy: {0}")]
    ScriptBusy(String),

    /// 脚本或配置返回无效响应
    #[error("Invalid response: {0}")]
    InvalidResponse(String),

    /// 参数无效
    #[error("Invalid argument: {0}")]
    InvalidArgument(String),

    /// 密码学/编码操作失败
    #[error("Crypto failed: {0}")]
    Crypto(String),

    /// 密钥引用不存在
    #[error("Key ref not found: {0}")]
    KeyRefNotFound(String),

    /// 密钥材料不存在
    #[error("Secret not found: {0}")]
    SecretNotFound(String),

    /// 不支持的算法
    #[error("Unsupported algorithm: {0}")]
    UnsupportedAlgorithm(String),

    /// 不支持的密钥格式
    #[error("Unsupported key format: {0}")]
    UnsupportedKeyFormat(String),

    /// PKCS#12 解析/MAC/口令错误
    #[error("Invalid PKCS12: {0}")]
    InvalidPkcs12(String),

    /// 未知错误
    #[error("Unknown error: {0}")]
    Unknown(String),
}

/// Mockproxyrs 结果类型别名
pub type Result<T> = std::result::Result<T, MockproxyrsError>;
