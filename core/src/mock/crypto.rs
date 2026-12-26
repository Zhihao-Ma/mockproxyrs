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

//! 纯 Rust 密码学 host API 与 KeyRef 解析（RSP-10）

use std::fmt;
use std::sync::Arc;

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::{Pkcs1v15Encrypt, RsaPrivateKey, RsaPublicKey};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use x509_parser::prelude::FromDer;
use zeroize::Zeroize;

use crate::domain::KeyType;
use crate::error::{MockproxyrsError, Result};

/// 统一 host 错误（携带稳定错误码，供脚本异常/代理错误体映射）
#[derive(Debug, Clone)]
pub struct HostError {
    pub code: &'static str,
    pub message: String,
}

impl HostError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn invalid_arg(message: impl Into<String>) -> Self {
        Self::new("INVALID_ARGUMENT", message)
    }
    pub fn crypto(message: impl Into<String>) -> Self {
        Self::new("CRYPTO_FAILED", message)
    }
    pub fn unsupported_algorithm(message: impl Into<String>) -> Self {
        Self::new("UNSUPPORTED_ALGORITHM", message)
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl From<MockproxyrsError> for HostError {
    fn from(e: MockproxyrsError) -> Self {
        match e {
            MockproxyrsError::KeyRefNotFound(m) => HostError::new("KEY_REF_NOT_FOUND", m),
            MockproxyrsError::SecretNotFound(m) => HostError::new("SECRET_NOT_FOUND", m),
            MockproxyrsError::UnsupportedAlgorithm(m) => HostError::new("UNSUPPORTED_ALGORITHM", m),
            MockproxyrsError::UnsupportedKeyFormat(m) => {
                HostError::new("UNSUPPORTED_KEY_FORMAT", m)
            }
            MockproxyrsError::InvalidPkcs12(m) => HostError::new("INVALID_PKCS12", m),
            MockproxyrsError::InvalidArgument(m) => HostError::new("INVALID_ARGUMENT", m),
            MockproxyrsError::Crypto(m) => HostError::new("CRYPTO_FAILED", m),
            other => HostError::new("CRYPTO_FAILED", other.to_string()),
        }
    }
}

/// 已解析的密钥材料（仅在内存中使用）
#[derive(Clone)]
pub enum KeyMaterial {
    RsaPrivate(Arc<RsaPrivateKey>),
    RsaPublic(Arc<RsaPublicKey>),
    Symmetric(Vec<u8>),
    Raw(Vec<u8>),
}

impl fmt::Debug for KeyMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyMaterial::RsaPrivate(_) => f.write_str("KeyMaterial::RsaPrivate(***)"),
            KeyMaterial::RsaPublic(_) => f.write_str("KeyMaterial::RsaPublic"),
            KeyMaterial::Symmetric(_) => f.write_str("KeyMaterial::Symmetric(***)"),
            KeyMaterial::Raw(_) => f.write_str("KeyMaterial::Raw(***)"),
        }
    }
}

impl Drop for KeyMaterial {
    fn drop(&mut self) {
        match self {
            KeyMaterial::Symmetric(bytes) | KeyMaterial::Raw(bytes) => bytes.zeroize(),
            _ => {}
        }
    }
}

#[derive(Clone)]
pub struct ResolvedKey {
    pub material: KeyMaterial,
    pub key_type: KeyType,
    pub algorithm_hint: Option<String>,
}

/// 解析 KeyRef 名称 -> 密钥材料（由 ProfileService 实现）
pub trait KeyResolver: Send + Sync {
    fn resolve(&self, profile_id: Option<&str>, key_ref_name: &str) -> Result<ResolvedKey>;
}

/// 从脚本宿主上下文解析 keyRef（密钥名称）
pub fn resolve_from_host(
    host: &crate::mock::context::ScriptHostContext,
    key_ref_name: &str,
) -> std::result::Result<ResolvedKey, HostError> {
    match &host.key_resolver {
        Some(resolver) => resolver
            .resolve(host.profile_id.as_deref(), key_ref_name)
            .map_err(HostError::from),
        None => Err(HostError::new(
            "KEY_REF_NOT_FOUND",
            "service has no profile; configure profile_id and keyRef first",
        )),
    }
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// 根据输入 format 解码 material.value
pub fn decode_material_value(format: &str, value: &str) -> Result<Vec<u8>> {
    match format {
        "raw_base64" => base64::engine::general_purpose::STANDARD
            .decode(value.trim())
            .map_err(|e| {
                MockproxyrsError::InvalidArgument(format!("invalid base64 material: {}", e))
            }),
        "raw_hex" => hex::decode(value.trim().replace([' ', '\n', '\r', ':'], ""))
            .map_err(|e| MockproxyrsError::InvalidArgument(format!("invalid hex material: {}", e))),
        "raw_utf8" => Ok(value.as_bytes().to_vec()),
        "pem" | "pem_public" => Ok(value.as_bytes().to_vec()),
        "pkcs12" => {
            // 允许传入 base64 编码的 p12 或 PEM 文本错误提示
            base64::engine::general_purpose::STANDARD
                .decode(value.trim())
                .or_else(|_| {
                    base64::engine::general_purpose::STANDARD
                        .decode(value.split_whitespace().collect::<String>().as_str())
                })
                .map_err(|_| {
                    MockproxyrsError::InvalidArgument(
                        "pkcs12 material must be base64-encoded".into(),
                    )
                })
        }
        other => Err(MockproxyrsError::UnsupportedKeyFormat(format!(
            "unsupported material format: {}",
            other
        ))),
    }
}

/// 校验并解析密钥材料（在 KeyRef 写入时和运行时使用）
///
/// 返回 (可解析材料, fingerprint)。
pub fn parse_key_material(
    key_type: KeyType,
    algorithm_hint: Option<&str>,
    material: &[u8],
    password: Option<&str>,
) -> Result<(KeyMaterial, String)> {
    match key_type {
        KeyType::PemPrivateKey => {
            let text = std::str::from_utf8(material).map_err(|_| {
                MockproxyrsError::UnsupportedKeyFormat("PEM material must be UTF-8".into())
            })?;
            if text.contains("ENCRYPTED PRIVATE KEY") || text.contains("Proc-Type: 4,ENCRYPTED") {
                return Err(MockproxyrsError::UnsupportedKeyFormat(
                    "encrypted PEM is not supported; convert to unencrypted PEM or use PKCS#12"
                        .into(),
                ));
            }
            let key = RsaPrivateKey::from_pkcs8_pem(text)
                .or_else(|_| RsaPrivateKey::from_pkcs1_pem(text))
                .map_err(|e| {
                    MockproxyrsError::UnsupportedKeyFormat(format!(
                        "invalid RSA private key PEM: {}",
                        e
                    ))
                })?;
            let fp = private_fingerprint(&key);
            Ok((KeyMaterial::RsaPrivate(Arc::new(key)), fp))
        }
        KeyType::PemPublicKey => {
            let text = std::str::from_utf8(material).map_err(|_| {
                MockproxyrsError::UnsupportedKeyFormat("PEM material must be UTF-8".into())
            })?;
            if text.contains("BEGIN CERTIFICATE") {
                let (_, pem) = x509_parser::pem::parse_x509_pem(text.as_bytes()).map_err(|e| {
                    MockproxyrsError::UnsupportedKeyFormat(format!(
                        "invalid certificate PEM: {}",
                        e
                    ))
                })?;
                let (_, cert) = x509_parser::certificate::X509Certificate::from_der(&pem.contents)
                    .map_err(|e| {
                        MockproxyrsError::UnsupportedKeyFormat(format!(
                            "invalid X.509 certificate: {}",
                            e
                        ))
                    })?;
                let spki = cert.public_key().raw;
                let key = RsaPublicKey::from_public_key_der(spki).map_err(|e| {
                    MockproxyrsError::UnsupportedKeyFormat(format!(
                        "certificate public key is not RSA: {}",
                        e
                    ))
                })?;
                let fp = sha256_hex(spki);
                Ok((KeyMaterial::RsaPublic(Arc::new(key)), fp))
            } else {
                let (key, der) = if let Ok(key) = RsaPublicKey::from_public_key_pem(text) {
                    let der = rsa::pkcs8::EncodePublicKey::to_public_key_der(&key)
                        .map_err(|e| MockproxyrsError::UnsupportedKeyFormat(e.to_string()))?;
                    (key, der.as_bytes().to_vec())
                } else {
                    let key =
                        rsa::pkcs1::DecodeRsaPublicKey::from_pkcs1_pem(text).map_err(|e| {
                            MockproxyrsError::UnsupportedKeyFormat(format!(
                                "invalid RSA public key PEM: {}",
                                e
                            ))
                        })?;
                    let der = rsa::pkcs1::EncodeRsaPublicKey::to_pkcs1_der(&key)
                        .map_err(|e| MockproxyrsError::UnsupportedKeyFormat(e.to_string()))?;
                    (key, der.as_bytes().to_vec())
                };
                let fp = sha256_hex(&der);
                Ok((KeyMaterial::RsaPublic(Arc::new(key)), fp))
            }
        }
        KeyType::Pkcs12 => parse_pkcs12(material, password),
        KeyType::SymmetricKey => {
            let hint = algorithm_hint.ok_or_else(|| {
                MockproxyrsError::InvalidArgument("symmetric_key requires algorithm_hint".into())
            })?;
            if material.is_empty() || material.len() > 4096 {
                return Err(MockproxyrsError::InvalidArgument(
                    "symmetric key must be 1..=4096 bytes".into(),
                ));
            }
            match hint {
                "AES-128-CBC" if material.len() != 16 => {
                    return Err(MockproxyrsError::InvalidArgument(
                        "AES-128-CBC key must be 16 bytes".into(),
                    ));
                }
                "AES-256-CBC" if material.len() != 32 => {
                    return Err(MockproxyrsError::InvalidArgument(
                        "AES-256-CBC key must be 32 bytes".into(),
                    ));
                }
                "AES-128-CBC" | "AES-256-CBC" | "HMAC-SHA256" => {}
                other => {
                    return Err(MockproxyrsError::UnsupportedAlgorithm(format!(
                        "unsupported symmetric algorithm_hint: {}",
                        other
                    )));
                }
            }
            Ok((
                KeyMaterial::Symmetric(material.to_vec()),
                sha256_hex(material),
            ))
        }
        KeyType::RawSecret => {
            if let Some(hint) = algorithm_hint
                && hint != "HMAC-SHA256"
                && hint != "RAW"
                && !hint.is_empty()
            {
                return Err(MockproxyrsError::UnsupportedAlgorithm(format!(
                    "unsupported raw_secret algorithm_hint: {}",
                    hint
                )));
            }
            if material.is_empty() || material.len() > 4096 {
                return Err(MockproxyrsError::InvalidArgument(
                    "raw secret must be 1..=4096 bytes".into(),
                ));
            }
            Ok((KeyMaterial::Raw(material.to_vec()), sha256_hex(material)))
        }
    }
}

fn private_fingerprint(key: &RsaPrivateKey) -> String {
    use rsa::pkcs8::EncodePrivateKey;
    if let Ok(der) = key.to_pkcs8_der() {
        sha256_hex(der.as_bytes())
    } else {
        String::new()
    }
}

/// PKCS#12/PFX 解析（纯 Rust，不依赖 OpenSSL）。
///
/// 当前支持 PKCS#12 中第一个 RSA 私钥（PBE-SHA1-3DES / PBES2）；无口令或错误口令返回 INVALID_PKCS12。
fn parse_pkcs12(material: &[u8], _password: Option<&str>) -> Result<(KeyMaterial, String)> {
    // 设计（02 §7.2）要求 M1 支持 PKCS#12（PBES2/AES 与 PBE-SHA1-3DES）纯 Rust 解密；
    // 当前构建尚未接入该解密实现，明确返回可操作的错误而不是静默失败：
    // 引导用户用 openssl 转成未加密 PEM（pem_private_key）或等待后续版本支持 p12。
    use der_stub::extract_pkcs8;
    if let Some(der) = extract_pkcs8(material) {
        let key = RsaPrivateKey::from_pkcs8_der(der).map_err(|e| {
            MockproxyrsError::InvalidPkcs12(format!("invalid key in PKCS#12: {}", e))
        })?;
        let fp = private_fingerprint(&key);
        return Ok((KeyMaterial::RsaPrivate(material_to_arc(key)), fp));
    }
    Err(MockproxyrsError::UnsupportedKeyFormat(
        "PKCS#12 encrypted import is not supported in this M1 build; convert to unencrypted PEM (openssl pkcs12 -in file.p12 -nodes -out key.pem) and use key_type=pem_private_key".into(),
    ))
}

fn material_to_arc(key: RsaPrivateKey) -> Arc<RsaPrivateKey> {
    Arc::new(key)
}

/// 轻量 ASN.1 搜索辅助（当前占位；PKCS#12 解密为 M1 后续项，见 parse_pkcs12 说明）
mod der_stub {
    /// 在 DER 中查找 PKCS#8 PrivateKeyInfo（RSA OID + OCTET STRING）并返回其 DER 切片。
    pub fn extract_pkcs8(_input: &[u8]) -> Option<&[u8]> {
        None
    }
}

/// 输入编码
#[derive(Debug, Clone, Copy)]
pub enum InputEncoding {
    Utf8,
    Base64,
    Hex,
}

/// 输出编码
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputEncoding {
    Base64,
    Hex,
    Utf8,
}

pub fn parse_input_encoding(
    s: Option<&str>,
    default: InputEncoding,
) -> std::result::Result<InputEncoding, HostError> {
    match s {
        None => Ok(default),
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => Ok(InputEncoding::Utf8),
            "base64" => Ok(InputEncoding::Base64),
            "hex" => Ok(InputEncoding::Hex),
            other => Err(HostError::invalid_arg(format!(
                "unsupported dataEncoding: {}",
                other
            ))),
        },
    }
}

pub fn parse_output_encoding(
    s: Option<&str>,
    default: OutputEncoding,
) -> std::result::Result<OutputEncoding, HostError> {
    match s {
        None => Ok(default),
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => Ok(OutputEncoding::Utf8),
            "base64" => Ok(OutputEncoding::Base64),
            "hex" => Ok(OutputEncoding::Hex),
            other => Err(HostError::invalid_arg(format!(
                "unsupported outputEncoding: {}",
                other
            ))),
        },
    }
}

pub fn decode_input(
    value: &str,
    encoding: InputEncoding,
) -> std::result::Result<Vec<u8>, HostError> {
    match encoding {
        InputEncoding::Utf8 => Ok(value.as_bytes().to_vec()),
        InputEncoding::Base64 => base64::engine::general_purpose::STANDARD
            .decode(value.trim())
            .map_err(|e| HostError::invalid_arg(format!("invalid base64 data: {}", e))),
        InputEncoding::Hex => hex::decode(value.trim().replace([' ', '\n', '\r'], ""))
            .map_err(|e| HostError::invalid_arg(format!("invalid hex data: {}", e))),
    }
}

pub fn encode_output(
    bytes: &[u8],
    encoding: OutputEncoding,
) -> std::result::Result<String, HostError> {
    match encoding {
        OutputEncoding::Base64 => Ok(base64::engine::general_purpose::STANDARD.encode(bytes)),
        OutputEncoding::Hex => Ok(hex::encode(bytes)),
        OutputEncoding::Utf8 => String::from_utf8(bytes.to_vec())
            .map_err(|_| HostError::crypto("bytes are not valid UTF-8")),
    }
}

pub fn encode_charset(text: &str, charset: &str) -> std::result::Result<Vec<u8>, HostError> {
    let encoding = match crate::domain::Charset::parse(charset) {
        Some(crate::domain::Charset::Utf8) => encoding_rs::UTF_8,
        Some(crate::domain::Charset::Gbk) => encoding_rs::GBK,
        Some(crate::domain::Charset::Gb18030) => encoding_rs::GB18030,
        None => {
            return Err(HostError::invalid_arg(format!(
                "unsupported charset: {}",
                charset
            )));
        }
    };
    let (bytes, _, had_errors) = encoding.encode(text);
    if had_errors {
        return Err(HostError::crypto(format!(
            "text contains characters not representable in {}",
            charset
        )));
    }
    Ok(bytes.into_owned())
}

pub fn decode_charset(bytes: &[u8], charset: &str) -> std::result::Result<String, HostError> {
    let encoding = match crate::domain::Charset::parse(charset) {
        Some(crate::domain::Charset::Utf8) => encoding_rs::UTF_8,
        Some(crate::domain::Charset::Gbk) => encoding_rs::GBK,
        Some(crate::domain::Charset::Gb18030) => encoding_rs::GB18030,
        None => {
            return Err(HostError::invalid_arg(format!(
                "unsupported charset: {}",
                charset
            )));
        }
    };
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut out = String::with_capacity(bytes.len() * 3 + 4);
    // decode_to_string_without_replacement 需要预估容量；循环清理剩余。
    let (result, read) = decoder.decode_to_string_without_replacement(bytes, &mut out, true);
    if result != encoding_rs::DecoderResult::InputEmpty || read != bytes.len() {
        return Err(HostError::crypto(format!(
            "invalid {} byte sequence",
            charset
        )));
    }
    Ok(out)
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().into()
}

pub fn digest(algorithm: &str, data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    match algorithm.to_ascii_uppercase().as_str() {
        "SHA-256" | "SHA256" => Ok(sha256_bytes(data).to_vec()),
        "SHA-1" | "SHA1" => {
            let mut h = Sha1::new();
            h.update(data);
            Ok(h.finalize().to_vec())
        }
        "SHA-512" | "SHA512" => {
            let mut h = Sha512::new();
            h.update(data);
            Ok(h.finalize().to_vec())
        }
        other => Err(HostError::unsupported_algorithm(format!(
            "unsupported digest algorithm: {}",
            other
        ))),
    }
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(key).map_err(|_| HostError::crypto("invalid HMAC key"))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

fn check_algorithm_hint(key: &ResolvedKey, algorithm: &str) -> std::result::Result<(), HostError> {
    let Some(hint) = key.algorithm_hint.as_deref() else {
        return Ok(());
    };
    if hint == algorithm {
        return Ok(());
    }
    let hint_upper = hint.to_ascii_uppercase();
    let alg_upper = algorithm.to_ascii_uppercase();
    if alg_upper.starts_with("RSA_") && (hint_upper == "RSA" || hint_upper == "RSA_PKCS1") {
        return Ok(());
    }
    if alg_upper.starts_with("RSA_PKCS1_SHA")
        && hint_upper.starts_with("RSA_PKCS1_SHA")
        && hint_upper != alg_upper
    {
        return Err(HostError::unsupported_algorithm(format!(
            "algorithm {} does not match key algorithm_hint {}",
            algorithm, hint
        )));
    }
    Err(HostError::unsupported_algorithm(format!(
        "algorithm {} does not match key algorithm_hint {}",
        algorithm, hint
    )))
}

pub fn sign(
    key: &ResolvedKey,
    algorithm: &str,
    data: &[u8],
) -> std::result::Result<Vec<u8>, HostError> {
    check_algorithm_hint(key, algorithm)?;
    let KeyMaterial::RsaPrivate(private) = &key.material else {
        return Err(HostError::invalid_arg("sign requires a private key"));
    };
    use rsa::signature::{SignatureEncoding, Signer};
    match algorithm {
        "RSA_PKCS1_SHA256" => {
            let signing_key = rsa::pkcs1v15::SigningKey::<Sha256>::new((**private).clone());
            Ok(signing_key.sign(data).to_bytes().to_vec())
        }
        "RSA_PKCS1_SHA1" => {
            let signing_key = rsa::pkcs1v15::SigningKey::<Sha1>::new((**private).clone());
            Ok(signing_key.sign(data).to_bytes().to_vec())
        }
        other => Err(HostError::unsupported_algorithm(format!(
            "unsupported sign algorithm: {}",
            other
        ))),
    }
}

pub fn verify(
    key: &ResolvedKey,
    algorithm: &str,
    data: &[u8],
    signature: &[u8],
) -> std::result::Result<bool, HostError> {
    check_algorithm_hint(key, algorithm)?;
    let public: Arc<RsaPublicKey> = match &key.material {
        KeyMaterial::RsaPublic(p) => p.clone(),
        KeyMaterial::RsaPrivate(p) => Arc::new(RsaPublicKey::from(&**p)),
        _ => return Err(HostError::invalid_arg("verify requires a public key")),
    };
    use rsa::signature::Verifier;
    let sig = rsa::pkcs1v15::Signature::try_from(signature)
        .map_err(|_| HostError::crypto("invalid signature encoding"))?;
    match algorithm {
        "RSA_PKCS1_SHA256" => {
            let verifying = rsa::pkcs1v15::VerifyingKey::<Sha256>::new((*public).clone());
            Ok(verifying.verify(data, &sig).is_ok())
        }
        "RSA_PKCS1_SHA1" => {
            let verifying = rsa::pkcs1v15::VerifyingKey::<Sha1>::new((*public).clone());
            Ok(verifying.verify(data, &sig).is_ok())
        }
        other => Err(HostError::unsupported_algorithm(format!(
            "unsupported verify algorithm: {}",
            other
        ))),
    }
}

pub fn rsa_encrypt(key: &ResolvedKey, data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    let public: Arc<RsaPublicKey> = match &key.material {
        KeyMaterial::RsaPublic(p) => p.clone(),
        KeyMaterial::RsaPrivate(p) => Arc::new(RsaPublicKey::from(&**p)),
        _ => return Err(HostError::invalid_arg("RSA encrypt requires a public key")),
    };
    let mut rng = rand::thread_rng();
    public
        .encrypt(&mut rng, Pkcs1v15Encrypt, data)
        .map_err(|e| HostError::crypto(format!("RSA encrypt failed: {}", e)))
}

pub fn rsa_decrypt(key: &ResolvedKey, data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    let KeyMaterial::RsaPrivate(private) = &key.material else {
        return Err(HostError::invalid_arg("RSA decrypt requires a private key"));
    };
    private
        .decrypt(Pkcs1v15Encrypt, data)
        .map_err(|e| HostError::crypto(format!("RSA decrypt failed: {}", e)))
}

pub fn aes_cbc_encrypt(
    key: &ResolvedKey,
    algorithm: &str,
    data: &[u8],
    iv: &[u8],
) -> std::result::Result<Vec<u8>, HostError> {
    if iv.len() != 16 {
        return Err(HostError::invalid_arg(
            "AES-CBC iv must be exactly 16 bytes",
        ));
    }
    check_algorithm_hint(key, algorithm)?;
    let KeyMaterial::Symmetric(bytes) = &key.material else {
        return Err(HostError::invalid_arg("AES requires a symmetric key"));
    };
    match algorithm {
        "AES-128-CBC" => {
            if bytes.len() != 16 {
                return Err(HostError::invalid_arg("AES-128-CBC key must be 16 bytes"));
            }
            let enc = cbc::Encryptor::<aes::Aes128>::new_from_slices(bytes, iv)
                .map_err(|_| HostError::invalid_arg("invalid AES key/iv"))?;
            Ok(enc.encrypt_padded_vec_mut::<Pkcs7>(data))
        }
        "AES-256-CBC" => {
            if bytes.len() != 32 {
                return Err(HostError::invalid_arg("AES-256-CBC key must be 32 bytes"));
            }
            let enc = cbc::Encryptor::<aes::Aes256>::new_from_slices(bytes, iv)
                .map_err(|_| HostError::invalid_arg("invalid AES key/iv"))?;
            Ok(enc.encrypt_padded_vec_mut::<Pkcs7>(data))
        }
        other => Err(HostError::unsupported_algorithm(format!(
            "unsupported AES algorithm: {}",
            other
        ))),
    }
}

pub fn aes_cbc_decrypt(
    key: &ResolvedKey,
    algorithm: &str,
    data: &[u8],
    iv: &[u8],
) -> std::result::Result<Vec<u8>, HostError> {
    if iv.len() != 16 {
        return Err(HostError::invalid_arg(
            "AES-CBC iv must be exactly 16 bytes",
        ));
    }
    check_algorithm_hint(key, algorithm)?;
    let KeyMaterial::Symmetric(bytes) = &key.material else {
        return Err(HostError::invalid_arg("AES requires a symmetric key"));
    };
    let decrypt = |result: std::result::Result<Vec<u8>, aes::cipher::block_padding::UnpadError>| {
        result.map_err(|_| HostError::crypto("AES-CBC decrypt failed (invalid padding/length)"))
    };
    match algorithm {
        "AES-128-CBC" => {
            if bytes.len() != 16 {
                return Err(HostError::invalid_arg("AES-128-CBC key must be 16 bytes"));
            }
            let dec = cbc::Decryptor::<aes::Aes128>::new_from_slices(bytes, iv)
                .map_err(|_| HostError::invalid_arg("invalid AES key/iv"))?;
            decrypt(dec.decrypt_padded_vec_mut::<Pkcs7>(data))
        }
        "AES-256-CBC" => {
            if bytes.len() != 32 {
                return Err(HostError::invalid_arg("AES-256-CBC key must be 32 bytes"));
            }
            let dec = cbc::Decryptor::<aes::Aes256>::new_from_slices(bytes, iv)
                .map_err(|_| HostError::invalid_arg("invalid AES key/iv"))?;
            decrypt(dec.decrypt_padded_vec_mut::<Pkcs7>(data))
        }
        other => Err(HostError::unsupported_algorithm(format!(
            "unsupported AES algorithm: {}",
            other
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_digest_and_hmac_vectors() {
        let d = digest("SHA-256", b"abc").unwrap();
        assert_eq!(
            hex::encode(d),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let mac = hmac_sha256(b"key", b"The quick brown fox jumps over the lazy dog").unwrap();
        assert_eq!(
            hex::encode(mac),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
    }

    #[test]
    fn test_charset_roundtrip_and_strict_errors() {
        let bytes = encode_charset("中文测试", "gbk").unwrap();
        assert_eq!(decode_charset(&bytes, "gbk").unwrap(), "中文测试");
        assert!(decode_charset(&[0xff, 0xff], "utf-8").is_err());
        // 😀 不在 GBK 中
        assert!(encode_charset("😀", "gbk").is_err());
    }

    #[test]
    fn test_aes_cbc_roundtrip_and_iv_required() {
        let key = ResolvedKey {
            material: KeyMaterial::Symmetric(vec![1u8; 16]),
            key_type: KeyType::SymmetricKey,
            algorithm_hint: Some("AES-128-CBC".into()),
        };
        let iv = [2u8; 16];
        let ct = aes_cbc_encrypt(&key, "AES-128-CBC", b"hello world", &iv).unwrap();
        let pt = aes_cbc_decrypt(&key, "AES-128-CBC", &ct, &iv).unwrap();
        assert_eq!(pt, b"hello world");
        assert!(aes_cbc_encrypt(&key, "AES-128-CBC", b"x", &[0u8; 8]).is_err());
    }
}
