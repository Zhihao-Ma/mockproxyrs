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

//! 银行 Profile、KeyRef 与密钥解析（RSP-09/10）

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Instant;

use uuid::Uuid;

use crate::control::error::{ControlError, ControlResult};
use crate::control::types::{
    BankProfileView, KeyRefView, KeyTestResult, TestKeyRefInput, UpsertKeyRefInput,
    UpsertProfileInput,
};
use crate::domain::{BankProfile, KeyRefMeta, KeyType, now_ms};
use crate::error::MockproxyrsError;
use crate::mock::crypto::{
    self, InputEncoding, KeyMaterial, KeyResolver, OutputEncoding, ResolvedKey,
    decode_material_value, parse_input_encoding, parse_key_material, parse_output_encoding,
};
use crate::repository::MockRepository;

pub struct ProfileService {
    repo: Arc<dyn MockRepository>,
    cache: RwLock<HashMap<(String, String), ResolvedKey>>,
    unavailable: RwLock<HashMap<(String, String), &'static str>>,
    #[allow(dead_code)]
    data_dir: std::path::PathBuf,
}

impl ProfileService {
    pub fn new(repo: Arc<dyn MockRepository>, data_dir: std::path::PathBuf) -> Arc<Self> {
        Arc::new(Self {
            repo,
            cache: RwLock::new(HashMap::new()),
            unavailable: RwLock::new(HashMap::new()),
            data_dir,
        })
    }

    /// 启动时加载全部 KeyRef 材料到内存缓存（脚本执行路径同步解析）
    pub async fn preload(&self) -> ControlResult<()> {
        let profiles = self
            .repo
            .list_profiles()
            .await
            .map_err(ControlError::from)?;
        for profile in profiles {
            self.reload_profile_cache(&profile.id).await?;
        }
        Ok(())
    }

    async fn reload_profile_cache(&self, profile_id: &str) -> ControlResult<()> {
        let refs = self
            .repo
            .list_key_refs(profile_id)
            .await
            .map_err(ControlError::from)?;
        {
            let mut cache = self.cache.write().unwrap();
            cache.retain(|(pid, _), _| pid != profile_id);
            let mut unavailable = self.unavailable.write().unwrap();
            unavailable.retain(|(pid, _), _| pid != profile_id);
        }
        for meta in refs {
            let key = (profile_id.to_string(), meta.name.clone());
            let secret = match self.repo.get_secret(&meta.secret_ref).await {
                Ok(Some(bytes)) => bytes,
                Ok(None) => {
                    self.unavailable
                        .write()
                        .unwrap()
                        .insert(key, "SECRET_NOT_FOUND");
                    continue;
                }
                Err(_) => {
                    self.unavailable
                        .write()
                        .unwrap()
                        .insert(key, "SECRET_NOT_FOUND");
                    continue;
                }
            };
            match parse_key_material(meta.key_type, meta.algorithm_hint.as_deref(), &secret, None) {
                Ok((material, _)) => {
                    self.cache.write().unwrap().insert(
                        key,
                        ResolvedKey {
                            material,
                            key_type: meta.key_type,
                            algorithm_hint: meta.algorithm_hint.clone(),
                        },
                    );
                }
                Err(e) => {
                    log::warn!("failed to parse key ref {}: {}", meta.id, e);
                    let code = match e {
                        MockproxyrsError::UnsupportedAlgorithm(_) => "UNSUPPORTED_ALGORITHM",
                        MockproxyrsError::UnsupportedKeyFormat(_) => "UNSUPPORTED_KEY_FORMAT",
                        MockproxyrsError::InvalidPkcs12(_) => "INVALID_PKCS12",
                        _ => "CRYPTO_FAILED",
                    };
                    self.unavailable.write().unwrap().insert(key, code);
                }
            }
        }
        Ok(())
    }

    fn algorithm_support(meta: &KeyRefMeta) -> Vec<String> {
        match meta.key_type {
            KeyType::PemPrivateKey | KeyType::Pkcs12 => {
                vec![
                    "RSA_PKCS1_SHA256".into(),
                    "RSA_PKCS1_SHA1".into(),
                    "RSA_PKCS1_ENCRYPT".into(),
                ]
            }
            KeyType::PemPublicKey => vec![
                "RSA_PKCS1_SHA256".into(),
                "RSA_PKCS1_SHA1".into(),
                "RSA_PKCS1_ENCRYPT".into(),
            ],
            KeyType::SymmetricKey => {
                let mut out = vec![
                    "AES-128-CBC".into(),
                    "AES-256-CBC".into(),
                    "HMAC-SHA256".into(),
                ];
                if let Some(hint) = &meta.algorithm_hint {
                    out.retain(|a| a == hint);
                    if out.is_empty() {
                        out.push(hint.clone());
                    }
                }
                out
            }
            KeyType::RawSecret => vec!["HMAC-SHA256".into()],
        }
    }

    fn key_ref_view(&self, meta: &KeyRefMeta, secret_present: bool) -> KeyRefView {
        KeyRefView {
            id: meta.id.clone(),
            profile_id: meta.profile_id.clone(),
            name: meta.name.clone(),
            key_type: meta.key_type,
            algorithm_hint: meta.algorithm_hint.clone(),
            fingerprint: meta.fingerprint.clone(),
            algorithm_support: Self::algorithm_support(meta),
            secret_present,
            created_at_ms: meta.created_at_ms,
        }
    }

    async fn profile_view(&self, profile: &BankProfile) -> ControlResult<BankProfileView> {
        let refs = self
            .repo
            .list_key_refs(&profile.id)
            .await
            .map_err(ControlError::from)?;
        let mut key_refs = Vec::with_capacity(refs.len());
        for meta in &refs {
            let present = matches!(self.repo.get_secret(&meta.secret_ref).await, Ok(Some(_)));
            key_refs.push(self.key_ref_view(meta, present));
        }
        let services = self
            .repo
            .services_using_profile(&profile.id)
            .await
            .map_err(ControlError::from)?;
        Ok(BankProfileView {
            id: profile.id.clone(),
            key: profile.key.clone(),
            name: profile.name.clone(),
            description: profile.description.clone(),
            default_charset: profile.default_charset,
            callbacks: profile.callbacks.clone(),
            key_refs,
            services_using: services,
            created_at_ms: profile.created_at_ms,
            updated_at_ms: profile.updated_at_ms,
        })
    }

    pub async fn list_profiles(&self) -> ControlResult<Vec<BankProfileView>> {
        let profiles = self
            .repo
            .list_profiles()
            .await
            .map_err(ControlError::from)?;
        let mut out = Vec::with_capacity(profiles.len());
        for p in &profiles {
            out.push(self.profile_view(p).await?);
        }
        Ok(out)
    }

    pub async fn get_profile(&self, id: &str) -> ControlResult<BankProfileView> {
        let profile = self
            .repo
            .get_profile(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("profile", id))?;
        self.profile_view(&profile).await
    }

    pub async fn default_charset_of(
        &self,
        profile_id: Option<&str>,
    ) -> Option<crate::domain::Charset> {
        let id = profile_id?;
        let profile = self.repo.get_profile(id).await.ok().flatten()?;
        Some(profile.default_charset)
    }

    pub async fn upsert_profile(
        &self,
        input: UpsertProfileInput,
    ) -> ControlResult<BankProfileView> {
        let key = input.key.trim();
        if key.is_empty() || key.len() > 64 {
            return Err(ControlError::field(
                "key",
                "profile key must be 1..=64 chars",
            ));
        }
        if input.name.trim().is_empty() {
            return Err(ControlError::field(
                "name",
                "profile name must not be empty",
            ));
        }
        let existing = match &input.id {
            Some(id) => self
                .repo
                .get_profile(id)
                .await
                .map_err(ControlError::from)?,
            None => self
                .repo
                .list_profiles()
                .await
                .map_err(ControlError::from)?
                .into_iter()
                .find(|p| p.key == key),
        };
        if let Some(existing) = &existing
            && existing.key != key
            && self
                .repo
                .list_profiles()
                .await
                .map_err(ControlError::from)?
                .iter()
                .any(|p| p.key == key && p.id != existing.id)
        {
            return Err(ControlError::new(
                "ALREADY_EXISTS",
                "profile key already exists",
            ));
        }
        let now = now_ms();
        let profile = match existing {
            Some(existing) => BankProfile {
                id: existing.id,
                key: key.to_string(),
                name: input.name,
                description: input.description,
                default_charset: input.default_charset.unwrap_or(existing.default_charset),
                callbacks: input.callbacks.unwrap_or(existing.callbacks),
                created_at_ms: existing.created_at_ms,
                updated_at_ms: now,
            },
            None => {
                let id = input
                    .id
                    .unwrap_or_else(|| format!("prof-{}", Uuid::new_v4()));
                BankProfile {
                    id,
                    key: key.to_string(),
                    name: input.name,
                    description: input.description,
                    default_charset: input
                        .default_charset
                        .unwrap_or(crate::domain::Charset::Utf8),
                    callbacks: input.callbacks.unwrap_or_default(),
                    created_at_ms: now,
                    updated_at_ms: now,
                }
            }
        };
        // 校验回调配置
        for cb in &profile.callbacks {
            if !(cb.url.starts_with("http://") || cb.url.starts_with("https://")) {
                return Err(ControlError::field(
                    "callbacks.url",
                    "callback url must be http/https",
                ));
            }
            let parsed = url::Url::parse(&cb.url)
                .map_err(|e| ControlError::field("callbacks.url", e.to_string()))?;
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(ControlError::field(
                    "callbacks.url",
                    "callback url must not contain userinfo",
                ));
            }
            for h in &cb.headers {
                crate::proxy::response::validate_header(&h.name, &h.value)
                    .map_err(|e| ControlError::new(e.code, e.message))?;
            }
        }
        self.repo
            .save_profile(&profile)
            .await
            .map_err(ControlError::from)?;
        self.profile_view(&profile).await
    }

    pub async fn delete_profile(&self, id: &str) -> ControlResult<()> {
        let refs = self
            .repo
            .list_key_refs(id)
            .await
            .map_err(ControlError::from)?;
        for meta in refs {
            let _ = self.repo.delete_secret(&meta.secret_ref).await;
            self.repo
                .delete_key_ref(&meta.id)
                .await
                .map_err(ControlError::from)?;
        }
        self.repo
            .delete_profile(id)
            .await
            .map_err(ControlError::from)?;
        self.cache.write().unwrap().retain(|(pid, _), _| pid != id);
        self.unavailable
            .write()
            .unwrap()
            .retain(|(pid, _), _| pid != id);
        Ok(())
    }

    pub async fn list_key_refs(&self, profile_id: &str) -> ControlResult<Vec<KeyRefView>> {
        if self
            .repo
            .get_profile(profile_id)
            .await
            .map_err(ControlError::from)?
            .is_none()
        {
            return Err(ControlError::not_found("profile", profile_id));
        }
        let refs = self
            .repo
            .list_key_refs(profile_id)
            .await
            .map_err(ControlError::from)?;
        let mut out = Vec::with_capacity(refs.len());
        for meta in &refs {
            let present = matches!(self.repo.get_secret(&meta.secret_ref).await, Ok(Some(_)));
            out.push(self.key_ref_view(meta, present));
        }
        Ok(out)
    }

    pub async fn upsert_key_ref(&self, input: UpsertKeyRefInput) -> ControlResult<KeyRefView> {
        if self
            .repo
            .get_profile(&input.profile_id)
            .await
            .map_err(ControlError::from)?
            .is_none()
        {
            return Err(ControlError::not_found("profile", &input.profile_id));
        }
        if input.name.trim().is_empty() {
            return Err(ControlError::field("name", "keyRef name must not be empty"));
        }
        let key_type = KeyType::parse(&input.key_type).ok_or_else(|| {
            ControlError::validation(format!("unsupported key_type: {}", input.key_type), None)
        })?;
        let existing_by_id = match &input.id {
            Some(id) => self
                .repo
                .get_key_ref(id)
                .await
                .map_err(ControlError::from)?,
            None => None,
        };
        let existing = existing_by_id.or(self
            .repo
            .get_key_ref_by_name(&input.profile_id, &input.name)
            .await
            .map_err(ControlError::from)?);
        if existing.is_some() && !input.replace {
            return Err(ControlError::new(
                "ALREADY_EXISTS",
                format!(
                    "keyRef '{}' already exists; pass replace=true to overwrite",
                    input.name
                ),
            ));
        }
        if let (Some(existing), Some(id)) = (&existing, &input.id)
            && &existing.id != id
        {
            return Err(ControlError::field(
                "id",
                "keyRef id does not match existing",
            ));
        }

        let (stored_bytes, fingerprint) = if let Some(material) = &input.material {
            let bytes = decode_material_value(&material.format, &material.value)
                .map_err(ControlError::from)?;
            let (parsed, fingerprint) = parse_key_material(
                key_type,
                input.algorithm_hint.as_deref(),
                &bytes,
                material.password.as_deref(),
            )
            .map_err(ControlError::from)?;
            let stored = match (&parsed, key_type) {
                (KeyMaterial::RsaPrivate(key), KeyType::Pkcs12) => {
                    use rsa::pkcs8::EncodePrivateKey;
                    key.to_pkcs8_der()
                        .map_err(|e| ControlError::new("INVALID_PKCS12", e.to_string()))?
                        .as_bytes()
                        .to_vec()
                }
                _ => bytes,
            };
            (stored, Some(fingerprint))
        } else {
            let existing = existing.as_ref().ok_or_else(|| {
                ControlError::new(
                    "KEY_REF_SECRET_REQUIRED",
                    "material is required for a new keyRef",
                )
            })?;
            let current = self
                .repo
                .get_secret(&existing.secret_ref)
                .await
                .map_err(ControlError::from)?;
            let Some(current_bytes) = current else {
                return Err(ControlError::new(
                    "KEY_REF_SECRET_REQUIRED",
                    "existing keyRef has no stored secret; provide material",
                ));
            };
            (current_bytes, existing.fingerprint.clone())
        };

        let id = existing.as_ref().map(|e| e.id.clone()).unwrap_or_else(|| {
            input
                .id
                .clone()
                .unwrap_or_else(|| format!("key-{}", Uuid::new_v4()))
        });
        let secret_ref = existing
            .as_ref()
            .map(|e| e.secret_ref.clone())
            .unwrap_or_else(|| format!("keyref:{}", Uuid::new_v4()));
        self.repo
            .put_secret(&secret_ref, &stored_bytes)
            .await
            .map_err(ControlError::from)?;
        let meta = KeyRefMeta {
            id,
            profile_id: input.profile_id.clone(),
            name: input.name.trim().to_string(),
            key_type,
            algorithm_hint: input.algorithm_hint.clone(),
            secret_ref,
            fingerprint,
            created_at_ms: existing
                .as_ref()
                .map(|e| e.created_at_ms)
                .unwrap_or_else(now_ms),
        };
        self.repo
            .save_key_ref(&meta, false)
            .await
            .map_err(ControlError::from)?;
        self.reload_profile_cache(&input.profile_id).await?;
        let present = matches!(self.repo.get_secret(&meta.secret_ref).await, Ok(Some(_)));
        Ok(self.key_ref_view(&meta, present))
    }

    pub async fn delete_key_ref(&self, id: &str) -> ControlResult<()> {
        let meta = self
            .repo
            .get_key_ref(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("key_ref", id))?;
        let _ = self.repo.delete_secret(&meta.secret_ref).await;
        self.repo
            .delete_key_ref(id)
            .await
            .map_err(ControlError::from)?;
        self.reload_profile_cache(&meta.profile_id).await?;
        Ok(())
    }

    pub async fn test_key_ref(&self, input: TestKeyRefInput) -> ControlResult<KeyTestResult> {
        let meta = self
            .repo
            .get_key_ref(&input.key_ref_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("key_ref", &input.key_ref_id))?;
        let started = Instant::now();
        let key = self
            .resolve(Some(&meta.profile_id), &meta.name)
            .map_err(ControlError::from)?;
        let data = crypto::decode_input(
            &input.data,
            parse_input_encoding(input.data_encoding.as_deref(), InputEncoding::Utf8)
                .map_err(ControlError::from)?,
        )
        .map_err(ControlError::from)?;
        let out_enc =
            parse_output_encoding(input.output_encoding.as_deref(), OutputEncoding::Base64)
                .map_err(ControlError::from)?;
        let result: ControlResult<(bool, Option<String>)> = match input.algorithm.as_str() {
            "SHA-256" | "SHA-1" => crypto::digest(&input.algorithm, &data)
                .map(|bytes| (false, Some(hex::encode(bytes))))
                .map_err(ControlError::from),
            "HMAC-SHA256" => {
                let bytes = match &key.material {
                    KeyMaterial::Symmetric(b) | KeyMaterial::Raw(b) => b.as_slice(),
                    _ => return Err(ControlError::new("INVALID_ARGUMENT", "not a symmetric key")),
                };
                crypto::hmac_sha256(bytes, &data)
                    .and_then(|out| crypto::encode_output(&out, out_enc))
                    .map(|s| (false, Some(s)))
                    .map_err(ControlError::from)
            }
            "RSA_PKCS1_SHA256" | "RSA_PKCS1_SHA1" => {
                if let Some(sig) = &input.signature {
                    let sig_bytes = crypto::decode_input(
                        sig,
                        parse_input_encoding(
                            input.signature_encoding.as_deref(),
                            InputEncoding::Base64,
                        )
                        .map_err(ControlError::from)?,
                    )
                    .map_err(ControlError::from)?;
                    crypto::verify(&key, &input.algorithm, &data, &sig_bytes)
                        .map(|ok| (true, Some(ok.to_string())))
                        .map_err(ControlError::from)
                } else {
                    crypto::sign(&key, &input.algorithm, &data)
                        .and_then(|bytes| crypto::encode_output(&bytes, out_enc))
                        .map(|s| (false, Some(s)))
                        .map_err(ControlError::from)
                }
            }
            "RSA_PKCS1_ENCRYPT" => crypto::rsa_encrypt(&key, &data)
                .and_then(|bytes| crypto::encode_output(&bytes, out_enc))
                .map(|s| (false, Some(s)))
                .map_err(ControlError::from),
            "AES-128-CBC" | "AES-256-CBC" => {
                let iv = match &input.iv {
                    Some(iv) => crypto::decode_input(
                        iv,
                        parse_input_encoding(input.iv_encoding.as_deref(), InputEncoding::Base64)
                            .map_err(ControlError::from)?,
                    )
                    .map_err(ControlError::from)?,
                    None => return Err(ControlError::new("INVALID_ARGUMENT", "iv is required")),
                };
                crypto::aes_cbc_encrypt(&key, &input.algorithm, &data, &iv)
                    .and_then(|bytes| crypto::encode_output(&bytes, out_enc))
                    .map(|s| (false, Some(s)))
                    .map_err(ControlError::from)
            }
            other => {
                return Err(ControlError::new(
                    "UNSUPPORTED_ALGORITHM",
                    format!("unsupported test algorithm: {}", other),
                ));
            }
        };
        let _ = started;
        match result {
            Ok((verified, output)) => Ok(KeyTestResult {
                ok: true,
                verified: if input.signature.is_some() {
                    verified.then_some(output.as_deref() == Some("true"))
                } else {
                    None
                },
                output,
                message: None,
            }),
            Err(e) => Ok(KeyTestResult {
                ok: false,
                verified: None,
                output: None,
                message: Some(e.to_string()),
            }),
        }
    }
}

impl KeyResolver for ProfileService {
    fn resolve(
        &self,
        profile_id: Option<&str>,
        key_ref_name: &str,
    ) -> crate::error::Result<ResolvedKey> {
        let Some(profile_id) = profile_id else {
            return Err(MockproxyrsError::KeyRefNotFound(
                "service has no profile; assign profile_id before using crypto".into(),
            ));
        };
        let key = (profile_id.to_string(), key_ref_name.to_string());
        if let Some(code) = self.unavailable.read().unwrap().get(&key).copied() {
            return Err(match code {
                "SECRET_NOT_FOUND" => MockproxyrsError::SecretNotFound(format!(
                    "keyRef '{}' has no stored secret",
                    key_ref_name
                )),
                "UNSUPPORTED_ALGORITHM" => {
                    MockproxyrsError::UnsupportedAlgorithm(key_ref_name.to_string())
                }
                "UNSUPPORTED_KEY_FORMAT" => {
                    MockproxyrsError::UnsupportedKeyFormat(key_ref_name.to_string())
                }
                "INVALID_PKCS12" => MockproxyrsError::InvalidPkcs12(key_ref_name.to_string()),
                _ => MockproxyrsError::Crypto(format!("keyRef '{}' unavailable", key_ref_name)),
            });
        }
        self.cache
            .read()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or_else(|| {
                MockproxyrsError::KeyRefNotFound(format!(
                    "keyRef '{}' not found in profile {}",
                    key_ref_name, profile_id
                ))
            })
    }
}
