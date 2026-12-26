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

//! 银行 Profile、密钥引用与回调模板模型（RSP-09/10/11）

use serde::{Deserialize, Serialize};

use super::response::{Charset, HeaderEntry};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeyType {
    PemPrivateKey,
    PemPublicKey,
    Pkcs12,
    SymmetricKey,
    RawSecret,
}

impl KeyType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PemPrivateKey => "pem_private_key",
            Self::PemPublicKey => "pem_public_key",
            Self::Pkcs12 => "pkcs12",
            Self::SymmetricKey => "symmetric_key",
            Self::RawSecret => "raw_secret",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pem_private_key" => Some(Self::PemPrivateKey),
            "pem_public_key" => Some(Self::PemPublicKey),
            "pkcs12" => Some(Self::Pkcs12),
            "symmetric_key" => Some(Self::SymmetricKey),
            "raw_secret" => Some(Self::RawSecret),
            _ => None,
        }
    }
}

/// 密钥引用元数据（只存元数据，不存材料）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KeyRefMeta {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key_type: KeyType,
    #[serde(default)]
    pub algorithm_hint: Option<String>,
    pub secret_ref: String,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub created_at_ms: i64,
}

/// 回调触发方式
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[derive(Default)]
pub enum CallbackTrigger {
    #[default]
    Manual,
    OnRuleMatch {
        rule_id: String,
    },
}

/// 基础主动回调模板（P1）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CallbackTemplate {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default = "default_post")]
    pub method: String,
    #[serde(default)]
    pub headers: Vec<HeaderEntry>,
    #[serde(default)]
    pub body_template: Option<String>,
    #[serde(default)]
    pub body_script: Option<String>,
    #[serde(default)]
    pub delay_ms: u64,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub trigger: CallbackTrigger,
}

fn default_post() -> String {
    "POST".to_string()
}
fn default_timeout_ms() -> u64 {
    10000
}

/// 银行 Profile
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BankProfile {
    pub id: String,
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default_charset: Charset,
    #[serde(default)]
    pub callbacks: Vec<CallbackTemplate>,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl BankProfile {
    pub fn new(id: String, key: String, name: String) -> Self {
        let now = super::service::now_ms();
        Self {
            id,
            key,
            name,
            description: None,
            default_charset: Charset::Utf8,
            callbacks: Vec::new(),
            created_at_ms: now,
            updated_at_ms: now,
        }
    }
}
