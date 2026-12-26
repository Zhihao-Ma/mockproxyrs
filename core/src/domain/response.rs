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

//! 结构化响应模型（RSP-01/RSP-08 单一响应模型）

use serde::{Deserialize, Serialize};

/// 响应类型：静态内容或 JS 脚本
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ResponseKind {
    #[default]
    Static,
    Script,
}

impl std::fmt::Display for ResponseKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResponseKind::Static => f.write_str("static"),
            ResponseKind::Script => f.write_str("script"),
        }
    }
}

/// 文本字符集（M1 支持 UTF-8 / GBK / GB18030）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Charset {
    #[default]
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "gbk")]
    Gbk,
    #[serde(rename = "gb18030")]
    Gb18030,
}

impl Charset {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" => Some(Self::Utf8),
            "gbk" | "gb2312" | "x-gbk" => Some(Self::Gbk),
            "gb18030" => Some(Self::Gb18030),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Gbk => "gbk",
            Self::Gb18030 => "gb18030",
        }
    }

    /// 写入默认 Content-Type 时使用的 charset 展示名
    pub fn content_type_name(&self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Gbk => "GBK",
            Self::Gb18030 => "GB18030",
        }
    }
}

impl std::fmt::Display for Charset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 响应体存储/表示方式
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum BodyEncoding {
    #[default]
    Text,
    Base64,
}

impl std::fmt::Display for BodyEncoding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BodyEncoding::Text => f.write_str("text"),
            BodyEncoding::Base64 => f.write_str("base64"),
        }
    }
}

/// 响应头条目（有序，允许重复 header 名，如 Set-Cookie）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeaderEntry {
    pub name: String,
    pub value: String,
}

impl HeaderEntry {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

pub fn default_status() -> u16 {
    200
}

/// 统一的结构化响应定义（默认响应与响应变体共用）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MockResponseSpec {
    #[serde(default)]
    pub kind: ResponseKind,
    #[serde(default = "default_status")]
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<HeaderEntry>,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub charset: Option<Charset>,
    #[serde(default)]
    pub body_encoding: BodyEncoding,
    #[serde(default)]
    pub body: String,
}

impl Default for MockResponseSpec {
    fn default() -> Self {
        Self {
            kind: ResponseKind::Static,
            status: 200,
            headers: Vec::new(),
            content_type: None,
            charset: None,
            body_encoding: BodyEncoding::Text,
            body: String::new(),
        }
    }
}

impl MockResponseSpec {
    /// 旧静态响应（mock_response 字符串）：保持 200 + 默认 JSON Content-Type 语义
    pub fn legacy_static(body: impl Into<String>) -> Self {
        Self {
            body: body.into(),
            ..Self::default()
        }
    }

    /// 旧脚本响应（use_script=true）：body 为 JS 函数体
    pub fn legacy_script(script: impl Into<String>) -> Self {
        Self {
            kind: ResponseKind::Script,
            body: script.into(),
            ..Self::default()
        }
    }

    /// 从 Content-Type 字符串解析 charset 参数
    pub fn content_type_charset(content_type: &str) -> Result<Option<Charset>, String> {
        for part in content_type.split(';').skip(1) {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            if key.trim().eq_ignore_ascii_case("charset") {
                let raw = value.trim().trim_matches('"');
                return Charset::parse(raw)
                    .map(Some)
                    .ok_or_else(|| format!("unsupported charset: {}", raw));
            }
        }
        Ok(None)
    }

    /// 统一解析有效 charset：contentType charset → 显式 charset → Profile 默认 → utf-8
    ///
    /// 同时校验显式 charset 与 Content-Type charset 不冲突。
    pub fn resolve_charset(
        content_type: Option<&str>,
        explicit: Option<Charset>,
        profile_default: Option<Charset>,
    ) -> Result<Charset, String> {
        let from_ct = match content_type {
            Some(ct) => Self::content_type_charset(ct)?,
            None => None,
        };
        if let (Some(ct), Some(ex)) = (from_ct, explicit)
            && ct != ex
        {
            return Err(format!(
                "content-type charset ({}) conflicts with charset field ({})",
                ct, ex
            ));
        }
        Ok(from_ct
            .or(explicit)
            .or(profile_default)
            .unwrap_or(Charset::Utf8))
    }

    /// 当前响应的有效 charset
    pub fn effective_charset(&self, profile_default: Option<Charset>) -> Result<Charset, String> {
        Self::resolve_charset(self.content_type.as_deref(), self.charset, profile_default)
    }

    /// 当前响应的有效 Content-Type
    pub fn effective_content_type(
        &self,
        profile_default: Option<Charset>,
    ) -> Result<String, String> {
        if let Some(ct) = &self.content_type {
            // 校验其中的 charset 合法
            let _ = Self::resolve_charset(Some(ct), self.charset, profile_default)?;
            return Ok(ct.clone());
        }
        let charset = self.effective_charset(profile_default)?;
        Ok(format!(
            "application/json;charset={}",
            charset.content_type_name()
        ))
    }
}

/// Mock 响应变体（响应集管理）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MockResponseVariant {
    pub id: String,
    pub rule_id: String,
    pub name: String,
    pub response: MockResponseSpec,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_charset_resolution_priority() {
        assert_eq!(
            MockResponseSpec::resolve_charset(None, None, None).unwrap(),
            Charset::Utf8
        );
        assert_eq!(
            MockResponseSpec::resolve_charset(None, None, Some(Charset::Gbk)).unwrap(),
            Charset::Gbk
        );
        assert_eq!(
            MockResponseSpec::resolve_charset(Some("application/xml;charset=GB18030"), None, None)
                .unwrap(),
            Charset::Gb18030
        );
        // contentType charset 优先于显式与 profile 默认
        assert_eq!(
            MockResponseSpec::resolve_charset(
                Some("application/xml;charset=GBK"),
                None,
                Some(Charset::Utf8)
            )
            .unwrap(),
            Charset::Gbk
        );
        // 显式冲突拒绝
        assert!(
            MockResponseSpec::resolve_charset(
                Some("application/xml;charset=GBK"),
                Some(Charset::Utf8),
                None
            )
            .is_err()
        );
        assert!(
            MockResponseSpec::resolve_charset(Some("text/plain;charset=latin1"), None, None)
                .is_err()
        );
    }

    #[test]
    fn test_effective_content_type_defaults() {
        let spec = MockResponseSpec::default();
        assert_eq!(
            spec.effective_content_type(None).unwrap(),
            "application/json;charset=UTF-8"
        );
        let gbk = MockResponseSpec {
            charset: Some(Charset::Gbk),
            ..Default::default()
        };
        assert_eq!(
            gbk.effective_content_type(None).unwrap(),
            "application/json;charset=GBK"
        );
        let explicit = MockResponseSpec {
            content_type: Some("application/xml".into()),
            ..MockResponseSpec::default()
        };
        assert_eq!(
            explicit.effective_content_type(None).unwrap(),
            "application/xml"
        );
    }
}
