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

//! JS 脚本执行与响应归一化

use base64::Engine as _;
use rquickjs::{Ctx, Exception, Function, Object, Value, prelude::Rest};

use crate::domain::{Charset, HeaderEntry, MockResponseSpec};
use crate::error::{MockproxyrsError, Result};

use super::context::{RequestContext, ScriptHostContext};
use super::crypto::{
    self, HostError, InputEncoding, OutputEncoding, decode_charset, decode_input, encode_charset,
    encode_output, parse_input_encoding, parse_output_encoding, resolve_from_host,
};
use super::engine::{ScriptEngine, to_detailed_script_error, to_script_error};

/// 脚本响应体（文本由响应构建器按 charset 编码；字节不重编码）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptBody {
    Text(String),
    Bytes(Vec<u8>),
}

/// 脚本执行产生的 Mock 响应
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptMockResponse {
    pub status: u16,
    pub headers: Vec<HeaderEntry>,
    pub content_type: Option<String>,
    pub charset: Option<Charset>,
    pub body: ScriptBody,
}

impl ScriptMockResponse {
    pub fn body_text(&self) -> Option<&str> {
        match &self.body {
            ScriptBody::Text(t) => Some(t),
            ScriptBody::Bytes(_) => None,
        }
    }
}

impl ScriptEngine {
    /// 异步执行脚本（受并发信号量、队列超时与单次超时限制）
    pub async fn execute(
        &self,
        request: RequestContext,
        script: String,
        host: ScriptHostContext,
    ) -> Result<ScriptMockResponse> {
        let permit = self.acquire_permit().await?;
        let config = self.config().clone();
        let timeout_ms = host.timeout_ms.max(1);
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            ScriptEngine::run_isolated(&config, timeout_ms, |ctx| {
                execute_in_ctx(ctx, &request, &script, &host)
            })
        })
        .await
        .map_err(|e| MockproxyrsError::Script(format!("script task join error: {}", e)))?
    }
}

/// 旧兼容入口：使用默认 host 上下文
pub async fn execute_script(
    engine: ScriptEngine,
    request: RequestContext,
    script: String,
) -> Result<ScriptMockResponse> {
    engine
        .execute(request, script, ScriptHostContext::default())
        .await
}

fn execute_in_ctx(
    ctx: Ctx<'_>,
    request: &RequestContext,
    script: &str,
    host: &ScriptHostContext,
) -> Result<ScriptMockResponse> {
    inject_request(ctx.clone(), request)?;
    inject_console(ctx.clone(), host)?;
    inject_default_response(ctx.clone(), host)?;
    inject_crypto(ctx.clone(), host)?;
    let source = format!("(function(){{\n{}\n}})()", script);
    let value = ctx
        .eval(source)
        .map_err(|e| to_detailed_script_error(&ctx, e))?;
    normalize_response(ctx, value, host)
}

fn inject_request<'js>(ctx: Ctx<'js>, request: &RequestContext) -> Result<()> {
    let request_obj = Object::new(ctx.clone()).map_err(to_script_error)?;
    request_obj
        .set("method", request.method.clone())
        .map_err(to_script_error)?;
    request_obj
        .set("url", request.url.clone())
        .map_err(to_script_error)?;
    request_obj
        .set("path", request.path.clone())
        .map_err(to_script_error)?;
    request_obj
        .set("body", request.body.clone())
        .map_err(to_script_error)?;
    request_obj
        .set(
            "bodyBase64",
            base64::engine::general_purpose::STANDARD.encode(&request.body_raw),
        )
        .map_err(to_script_error)?;
    request_obj
        .set("charset", request.charset.map(|c| c.as_str().to_string()))
        .map_err(to_script_error)?;

    let headers = Object::new(ctx.clone()).map_err(to_script_error)?;
    for (key, value) in &request.headers {
        headers
            .set(key.as_str(), value.clone())
            .map_err(to_script_error)?;
    }
    request_obj
        .set("headers", headers)
        .map_err(to_script_error)?;

    let query = Object::new(ctx.clone()).map_err(to_script_error)?;
    for (key, value) in &request.query {
        query
            .set(key.as_str(), value.clone())
            .map_err(to_script_error)?;
    }
    request_obj.set("query", query).map_err(to_script_error)?;

    ctx.globals()
        .set("request", request_obj)
        .map_err(to_script_error)?;
    Ok(())
}

fn inject_console<'js>(ctx: Ctx<'js>, host: &ScriptHostContext) -> Result<()> {
    let console = Object::new(ctx.clone()).map_err(to_script_error)?;
    let secrets: Vec<String> = host
        .sensitive_values
        .iter()
        .filter(|s| s.len() >= 4)
        .cloned()
        .collect();
    let make_logger = |level: &'static str| {
        let secrets = secrets.clone();
        Function::new(ctx.clone(), move |args: Rest<Value>| {
            let text = redact_text(&format_console_args(args.0), &secrets);
            match level {
                "error" => log::error!("[script] {}", text),
                "warn" => log::warn!("[script] {}", text),
                _ => log::info!("[script] {}", text),
            }
            Ok::<_, rquickjs::Error>(())
        })
        .map_err(to_script_error)
        .and_then(|f| f.with_name(level).map_err(to_script_error))
    };
    for level in ["log", "info", "warn", "error"] {
        console
            .set(level, make_logger(level)?)
            .map_err(to_script_error)?;
    }
    ctx.globals()
        .set("console", console)
        .map_err(to_script_error)?;
    Ok(())
}

fn inject_default_response<'js>(ctx: Ctx<'js>, host: &ScriptHostContext) -> Result<()> {
    let obj = Object::new(ctx.clone()).map_err(to_script_error)?;
    let spec = &host.default_response;
    obj.set("status", spec.status as i32)
        .map_err(to_script_error)?;
    let arr = ctx.eval::<Value, _>("[]").map_err(to_script_error)?;
    if let Some(a) = arr.as_array() {
        for h in &spec.headers {
            let entry = Object::new(ctx.clone()).map_err(to_script_error)?;
            entry.set("name", h.name.clone()).map_err(to_script_error)?;
            entry
                .set("value", h.value.clone())
                .map_err(to_script_error)?;
            a.set(a.len(), entry).map_err(to_script_error)?;
        }
    }
    obj.set("headers", arr).map_err(to_script_error)?;
    obj.set("contentType", spec.content_type.clone())
        .map_err(to_script_error)?;
    obj.set("charset", host.default_charset.as_str().to_string())
        .map_err(to_script_error)?;
    ctx.globals()
        .set("defaultResponse", obj)
        .map_err(to_script_error)?;
    Ok(())
}

fn redact_text(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if !secret.is_empty() && out.contains(secret) {
            out = out.replace(secret, "***");
        }
    }
    out
}

fn format_console_args(args: Vec<Value<'_>>) -> String {
    args.into_iter()
        .map(|value| {
            if let Some(s) = value.as_string() {
                s.to_string()
                    .unwrap_or_else(|_| "[invalid string]".to_string())
            } else if value.is_null() {
                "null".to_string()
            } else if value.is_undefined() {
                "undefined".to_string()
            } else if let Some(n) = value.as_number() {
                n.to_string()
            } else if let Some(obj) = value.as_object() {
                format!("{:?}", obj)
            } else {
                format!("{:?}", value)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ==================== 响应归一化 ====================

fn normalize_response<'js>(
    ctx: Ctx<'js>,
    value: Value<'js>,
    host: &ScriptHostContext,
) -> Result<ScriptMockResponse> {
    if value.is_undefined() {
        return Err(MockproxyrsError::InvalidResponse(
            "script returned undefined; use `return` to produce a response".to_string(),
        ));
    }
    if let Some(object) = value.as_object()
        && object.contains_key("status").map_err(to_script_error)?
    {
        return parse_full_response(ctx, object.clone(), host);
    }
    // 简写响应：body 为字符串原样，对象 JSON.stringify；元数据取自规则默认响应
    let body = stringify_value(ctx, value)?;
    let spec = &host.default_response;
    Ok(ScriptMockResponse {
        status: spec.status,
        headers: spec.headers.clone(),
        content_type: spec.content_type.clone(),
        charset: spec.charset,
        body: ScriptBody::Text(body),
    })
}

fn parse_full_response<'js>(
    ctx: Ctx<'js>,
    object: Object<'js>,
    host: &ScriptHostContext,
) -> Result<ScriptMockResponse> {
    let status_value: Value = object.get("status").map_err(to_script_error)?;
    let status_number = status_value.as_number().ok_or_else(|| {
        MockproxyrsError::InvalidResponse("response.status must be a number".into())
    })?;
    if status_number.fract() != 0.0 || !(200.0..=599.0).contains(&status_number) {
        return Err(MockproxyrsError::InvalidResponse(
            "response.status must be an integer between 200 and 599".into(),
        ));
    }
    let status = status_number as u16;

    let mut headers = if object.contains_key("headers").map_err(to_script_error)? {
        let hv: Value = object.get("headers").map_err(to_script_error)?;
        parse_headers_value(&hv)?
    } else {
        host.default_response.headers.clone()
    };

    let explicit_content_type = optional_string_prop(&object, "contentType")?;
    // 从 headers 中提取 content-type 并归一化到 contentType
    let mut header_content_type: Option<String> = None;
    let mut cleaned_headers = Vec::with_capacity(headers.len());
    for h in headers.drain(..) {
        if h.name.eq_ignore_ascii_case("content-type") {
            if let Some(existing) = &header_content_type {
                if existing != &h.value {
                    return Err(MockproxyrsError::InvalidResponse(
                        "multiple conflicting content-type headers".into(),
                    ));
                }
            } else {
                header_content_type = Some(h.value);
            }
        } else {
            cleaned_headers.push(h);
        }
    }
    if let (Some(a), Some(b)) = (&explicit_content_type, &header_content_type)
        && a.trim() != b.trim()
    {
        return Err(MockproxyrsError::InvalidResponse(
            "content-type header conflicts with contentType field".into(),
        ));
    }
    let content_type = match explicit_content_type.or(header_content_type) {
        Some(ct) => Some(ct),
        None => host.default_response.content_type.clone(),
    };
    headers = cleaned_headers;

    let explicit_charset = match optional_string_prop(&object, "charset")? {
        Some(s) => Some(Charset::parse(&s).ok_or_else(|| {
            MockproxyrsError::InvalidResponse(format!("unsupported charset: {}", s))
        })?),
        None => None,
    };
    let charset = if explicit_charset.is_some() {
        explicit_charset
    } else if let Some(ct) = &content_type {
        match MockResponseSpec::content_type_charset(ct) {
            Ok(Some(_)) => None,
            Ok(None) => host.default_response.charset,
            Err(e) => return Err(MockproxyrsError::InvalidResponse(e)),
        }
    } else {
        host.default_response.charset
    };

    // bodyBase64 优先
    let body = if object.contains_key("bodyBase64").map_err(to_script_error)? {
        let b64: Option<String> = object.get("bodyBase64").map_err(to_script_error)?;
        let b64 = b64.unwrap_or_default();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| MockproxyrsError::InvalidResponse(format!("invalid bodyBase64: {}", e)))?;
        ScriptBody::Bytes(bytes)
    } else if object.contains_key("body").map_err(to_script_error)? {
        let bv: Value = object.get("body").map_err(to_script_error)?;
        if bv.is_undefined() || bv.is_null() {
            ScriptBody::Text(String::new())
        } else if let Some(s) = bv.as_string() {
            ScriptBody::Text(s.to_string().map_err(to_script_error)?)
        } else {
            ScriptBody::Text(stringify_value(ctx.clone(), bv)?)
        }
    } else {
        ScriptBody::Text(String::new())
    };

    Ok(ScriptMockResponse {
        status,
        headers,
        content_type,
        charset,
        body,
    })
}

fn optional_string_prop(object: &Object<'_>, key: &str) -> Result<Option<String>> {
    let v: Value = object.get(key).map_err(to_script_error)?;
    if v.is_undefined() || v.is_null() {
        return Ok(None);
    }
    v.as_string()
        .map(|s| s.to_string().map_err(to_script_error).map(Some))
        .unwrap_or_else(|| {
            Err(MockproxyrsError::InvalidResponse(format!(
                "response.{} must be a string",
                key
            )))
        })
}

fn parse_headers_value(value: &Value<'_>) -> Result<Vec<HeaderEntry>> {
    if let Some(array) = value.as_array() {
        let mut out = Vec::new();
        for item in array.iter::<Value>() {
            let item = item.map_err(to_script_error)?;
            let obj = item.as_object().ok_or_else(|| {
                MockproxyrsError::InvalidResponse("headers array items must be objects".into())
            })?;
            let name = prop_to_string(obj, "name")?;
            let val = prop_to_string(obj, "value")?;
            out.push(HeaderEntry::new(name, val));
        }
        Ok(out)
    } else if let Some(obj) = value.as_object() {
        let mut out = Vec::new();
        for pair in obj.props::<String, Value>() {
            let (key, val) = pair.map_err(to_script_error)?;
            out.push(HeaderEntry::new(key.to_lowercase(), value_to_string(&val)?));
        }
        Ok(out)
    } else {
        Err(MockproxyrsError::InvalidResponse(
            "response.headers must be an object or an array of {name,value}".into(),
        ))
    }
}

fn prop_to_string(object: &Object<'_>, key: &str) -> Result<String> {
    let v: Value = object.get(key).map_err(to_script_error)?;
    if v.is_undefined() {
        return Ok(String::new());
    }
    value_to_string(&v)
}

fn value_to_string(value: &Value<'_>) -> Result<String> {
    if let Some(s) = value.as_string() {
        s.to_string().map_err(to_script_error)
    } else if value.is_null() {
        Ok("null".to_string())
    } else if value.is_undefined() {
        Ok("undefined".to_string())
    } else if let Some(n) = value.as_number() {
        Ok(n.to_string())
    } else if let Some(b) = value.as_bool() {
        Ok(b.to_string())
    } else {
        Err(MockproxyrsError::InvalidResponse(
            "header value must be a scalar".into(),
        ))
    }
}

fn stringify_value<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<String> {
    if let Some(s) = value.as_string() {
        return s.to_string().map_err(to_script_error);
    }
    if let Some(n) = value.as_number() {
        return Ok(n.to_string());
    }
    if let Some(b) = value.as_bool() {
        return Ok(b.to_string());
    }
    if value.is_null() {
        return Ok("null".to_string());
    }
    let json = ctx
        .json_stringify(value)
        .map_err(to_script_error)?
        .ok_or_else(|| {
            MockproxyrsError::InvalidResponse("response body cannot be stringified".into())
        })?;
    json.to_string().map_err(to_script_error)
}

// ==================== crypto host API ====================

fn host_call<T>(
    ctx: &Ctx<'_>,
    f: impl FnOnce() -> std::result::Result<T, HostError>,
) -> rquickjs::Result<T> {
    f().map_err(|e| Exception::throw_message(ctx, &e.to_string()))
}

fn opt_str(obj: &Object<'_>, key: &str) -> std::result::Result<Option<String>, HostError> {
    match obj.get::<_, Option<String>>(key) {
        Ok(v) => Ok(v),
        Err(e) => Err(HostError::invalid_arg(format!(
            "{} must be a string: {}",
            key, e
        ))),
    }
}

fn req_str(obj: &Object<'_>, key: &str) -> std::result::Result<String, HostError> {
    opt_str(obj, key)?.ok_or_else(|| HostError::invalid_arg(format!("missing {}", key)))
}

fn req_data(
    obj: &Object<'_>,
    data_key: &str,
    enc_key: &str,
    default: InputEncoding,
) -> std::result::Result<Vec<u8>, HostError> {
    let data = req_str(obj, data_key)?;
    let enc = parse_input_encoding(opt_str(obj, enc_key)?.as_deref(), default)?;
    decode_input(&data, enc)
}

fn inject_crypto<'js>(ctx: Ctx<'js>, host: &ScriptHostContext) -> Result<()> {
    let crypto_obj = Object::new(ctx.clone()).map_err(to_script_error)?;
    let host = host.clone();

    // digest
    let host1 = host.clone();
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            let _ = &host1;
            host_call(&c, || {
                let algorithm = req_str(&args, "algorithm")?;
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Utf8)?;
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Hex,
                )?;
                encode_output(&crypto::digest(&algorithm, &data)?, out_enc)
            })
        },
    );
    crypto_obj
        .set("digest", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // hmac
    let host2 = host.clone();
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let algorithm =
                    opt_str(&args, "algorithm")?.unwrap_or_else(|| "HMAC-SHA256".into());
                if algorithm != "HMAC-SHA256" {
                    return Err(HostError::unsupported_algorithm(format!(
                        "unsupported hmac algorithm: {}",
                        algorithm
                    )));
                }
                let key_ref = req_str(&args, "keyRef")?;
                let key = resolve_from_host(&host2, &key_ref)?;
                let key_bytes = match &key.material {
                    crypto::KeyMaterial::Symmetric(b) | crypto::KeyMaterial::Raw(b) => b.clone(),
                    _ => {
                        return Err(HostError::invalid_arg(
                            "hmac requires a symmetric or raw key",
                        ));
                    }
                };
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Utf8)?;
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Base64,
                )?;
                encode_output(&crypto::hmac_sha256(&key_bytes, &data)?, out_enc)
            })
        },
    );
    crypto_obj
        .set("hmac", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // sign
    let host3 = host.clone();
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let key_ref = req_str(&args, "keyRef")?;
                let key = resolve_from_host(&host3, &key_ref)?;
                let algorithm = req_str(&args, "algorithm")?;
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Utf8)?;
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Base64,
                )?;
                encode_output(&crypto::sign(&key, &algorithm, &data)?, out_enc)
            })
        },
    );
    crypto_obj
        .set("sign", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // verify
    let host4 = host.clone();
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<bool> {
            host_call(&c, || {
                let key_ref = req_str(&args, "keyRef")?;
                let key = resolve_from_host(&host4, &key_ref)?;
                let algorithm = req_str(&args, "algorithm")?;
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Utf8)?;
                let sig = req_data(
                    &args,
                    "signature",
                    "signatureEncoding",
                    InputEncoding::Base64,
                )?;
                crypto::verify(&key, &algorithm, &data, &sig)
            })
        },
    );
    crypto_obj
        .set("verify", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // encrypt
    let host5 = host.clone();
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let key_ref = req_str(&args, "keyRef")?;
                let key = resolve_from_host(&host5, &key_ref)?;
                let algorithm = req_str(&args, "algorithm")?;
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Utf8)?;
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Base64,
                )?;
                let result = match algorithm.as_str() {
                    "RSA_PKCS1_ENCRYPT" => crypto::rsa_encrypt(&key, &data)?,
                    "AES-128-CBC" | "AES-256-CBC" => {
                        let iv = req_data(&args, "iv", "ivEncoding", InputEncoding::Base64)?;
                        crypto::aes_cbc_encrypt(&key, &algorithm, &data, &iv)?
                    }
                    other => {
                        return Err(HostError::unsupported_algorithm(format!(
                            "unsupported encrypt algorithm: {}",
                            other
                        )));
                    }
                };
                encode_output(&result, out_enc)
            })
        },
    );
    crypto_obj
        .set("encrypt", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // decrypt
    let host6 = host.clone();
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let key_ref = req_str(&args, "keyRef")?;
                let key = resolve_from_host(&host6, &key_ref)?;
                let algorithm = req_str(&args, "algorithm")?;
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Base64)?;
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Base64,
                )?;
                let result = match algorithm.as_str() {
                    "RSA_PKCS1_ENCRYPT" => crypto::rsa_decrypt(&key, &data)?,
                    "AES-128-CBC" | "AES-256-CBC" => {
                        let iv = req_data(&args, "iv", "ivEncoding", InputEncoding::Base64)?;
                        crypto::aes_cbc_decrypt(&key, &algorithm, &data, &iv)?
                    }
                    other => {
                        return Err(HostError::unsupported_algorithm(format!(
                            "unsupported decrypt algorithm: {}",
                            other
                        )));
                    }
                };
                encode_output(&result, out_enc)
            })
        },
    );
    crypto_obj
        .set("decrypt", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // base64Encode
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Utf8)?;
                Ok(base64::engine::general_purpose::STANDARD.encode(data))
            })
        },
    );
    crypto_obj
        .set("base64Encode", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // base64Decode
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let text = req_str(&args, "text")?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(text.trim())
                    .map_err(|e| HostError::invalid_arg(format!("invalid base64: {}", e)))?;
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Utf8,
                )?;
                encode_output(&bytes, out_enc)
            })
        },
    );
    crypto_obj
        .set("base64Decode", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // hexEncode
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Utf8)?;
                Ok(hex::encode(data))
            })
        },
    );
    crypto_obj
        .set("hexEncode", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // hexDecode
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let text = req_str(&args, "text")?;
                let bytes = hex::decode(text.trim().replace([' ', '\n', '\r'], ""))
                    .map_err(|e| HostError::invalid_arg(format!("invalid hex: {}", e)))?;
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Utf8,
                )?;
                encode_output(&bytes, out_enc)
            })
        },
    );
    crypto_obj
        .set("hexDecode", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // encodeCharset
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let text = req_str(&args, "text")?;
                let charset = req_str(&args, "charset")?;
                let bytes = encode_charset(&text, &charset)?;
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Base64,
                )?;
                encode_output(&bytes, out_enc)
            })
        },
    );
    crypto_obj
        .set("encodeCharset", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // decodeCharset
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let data = req_data(&args, "data", "dataEncoding", InputEncoding::Base64)?;
                let charset = req_str(&args, "charset")?;
                decode_charset(&data, &charset)
            })
        },
    );
    crypto_obj
        .set("decodeCharset", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    // randomBytes（真实协议随机 IV 用，非规范必需但安全默认）
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'_>, args: Object<'_>| -> rquickjs::Result<String> {
            host_call(&c, || {
                let length = opt_str(&args, "length")?
                    .and_then(|s| s.parse::<usize>().ok())
                    .or_else(|| {
                        args.get::<_, Option<u32>>("length")
                            .ok()
                            .flatten()
                            .map(|v| v as usize)
                    })
                    .unwrap_or(16);
                if length == 0 || length > 4096 {
                    return Err(HostError::invalid_arg(
                        "randomBytes length must be 1..=4096",
                    ));
                }
                use rand::RngCore;
                let mut buf = vec![0u8; length];
                rand::thread_rng().fill_bytes(&mut buf);
                let out_enc = parse_output_encoding(
                    opt_str(&args, "outputEncoding")?.as_deref(),
                    OutputEncoding::Base64,
                )?;
                encode_output(&buf, out_enc)
            })
        },
    );
    crypto_obj
        .set("randomBytes", f.map_err(to_script_error)?)
        .map_err(to_script_error)?;

    let _ = &host;
    ctx.globals()
        .set("crypto", crypto_obj)
        .map_err(to_script_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn ctx_with_body(body: &str) -> RequestContext {
        RequestContext::new(
            "POST".to_string(),
            "/api/users?id=42".to_string(),
            BTreeMap::from([("content-type".to_string(), "application/json".to_string())]),
            body.to_string(),
        )
    }

    #[tokio::test]
    async fn test_execute_full_response() {
        let engine = ScriptEngine::new().unwrap();
        let response = execute_script(
            engine,
            ctx_with_body("{}"),
            r#"return { status: 201, headers: { "x-test": "ok" }, body: "created" };"#.to_string(),
        )
        .await
        .unwrap();
        assert_eq!(response.status, 201);
        assert!(
            response
                .headers
                .iter()
                .any(|h| h.name == "x-test" && h.value == "ok")
        );
        assert_eq!(response.body_text(), Some("created"));
    }

    #[tokio::test]
    async fn test_execute_reads_request_context() {
        let engine = ScriptEngine::new().unwrap();
        let response = execute_script(
            engine,
            ctx_with_body(r#"{"name":"alice"}"#),
            r#"
            const data = JSON.parse(request.body);
            return {
                method: request.method,
                path: request.path,
                id: request.query.id,
                contentType: request.headers["content-type"],
                name: data.name
            };
            "#
            .to_string(),
        )
        .await
        .unwrap();
        assert_eq!(response.status, 200);
        let body = response.body_text().unwrap();
        assert!(body.contains(r#""method":"POST""#));
        assert!(body.contains(r#""path":"/api/users""#));
        assert!(body.contains(r#""id":"42""#));
        assert!(body.contains(r#""name":"alice""#));
    }

    #[tokio::test]
    async fn test_execute_shorthand_and_undefined() {
        let engine = ScriptEngine::new().unwrap();
        let response = execute_script(
            engine.clone(),
            ctx_with_body(""),
            r#"return "hello";"#.into(),
        )
        .await
        .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body_text(), Some("hello"));

        let response = execute_script(
            engine.clone(),
            ctx_with_body(""),
            r#"return { code: 0 };"#.into(),
        )
        .await
        .unwrap();
        assert_eq!(response.body_text(), Some(r#"{"code":0}"#));

        let result = execute_script(engine.clone(), ctx_with_body(""), "const x = 1;".into()).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("undefined"));

        let result = execute_script(
            engine.clone(),
            ctx_with_body(""),
            r#"return { status: 99, body: "bad" };"#.into(),
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_execute_times_out_infinite_loop() {
        let engine = ScriptEngine::new().unwrap();
        let started = std::time::Instant::now();
        let result = execute_script(engine, ctx_with_body(""), "while (true) {}".to_string()).await;
        assert!(result.is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[tokio::test]
    async fn test_body_base64_and_charset_host_api() {
        let engine = ScriptEngine::new().unwrap();
        let request = RequestContext::from_parts(
            "r1".into(),
            "POST".into(),
            "/x".into(),
            BTreeMap::new(),
            hyper::body::Bytes::from_static(b"\xd6\xd0\xce\xc4"),
            String::new(),
            Some(Charset::Gbk),
            None,
        );
        let response = engine
            .execute(
                request,
                r#"
                const text = crypto.decodeCharset({ data: request.bodyBase64, dataEncoding: "base64", charset: "gbk" });
                const b64 = crypto.encodeCharset({ text: text + "!", charset: "gbk" });
                return { status: 200, bodyBase64: b64, contentType: "application/xml;charset=GBK" };
                "#
                .into(),
                ScriptHostContext::default(),
            )
            .await
            .unwrap();
        match response.body {
            ScriptBody::Bytes(bytes) => {
                assert_eq!(decode_charset(&bytes, "gbk").unwrap(), "中文!");
            }
            _ => panic!("expected bytes"),
        }
    }
}
