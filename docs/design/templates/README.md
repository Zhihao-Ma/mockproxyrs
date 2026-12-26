# M1 合成银行 Profile 模板（AC-15 验收样例）

版本：v0.3（2026-12-21，评审轮次 2 修订）

本目录提供两个**合成、非真实银行**模板，用于 AC-15 与 RSP-09/RSP-10 的可复现验收。它们不是任何真实银行的协议实现；真实银行由用户按同一 Profile/脚本/KeyRef 机制自行配置。

| 目录 | Profile | 覆盖能力 |
|---|---|---|
| [`profile-a/`](./profile-a/) | `bank-a` | JSON 请求/响应；RSA/SHA-256 签名与验签；AES-128-CBC（显式 IV、PKCS#7）加解密；`Profile.defaultCharset=utf-8` |
| [`profile-b/`](./profile-b/) | `bank-b` | XML + GBK；基于原始 GBK 字节的 HMAC-SHA256 验签/签名；`crypto.decodeCharset/encodeCharset`；`Profile.defaultCharset=gbk` |

每个目录包含：

- `service.yaml`：可直接导入的 YAML v1 模板（Profile 元数据 + 服务 + 规则 + 内联脚本；不含任何密钥材料）。
- `script.js`：与 `service.yaml` 内联脚本同源的独立可读版本（便于评审/调试）。
- `vectors.json`：请求原始字节/base64、签名/密文、期望响应字段/字节、错误签名分支，以及独立加密原语向量。
- `keys/`（仅 Profile A）：**test-only** RSA 测试密钥（2048-bit）。它们是公开的测试夹具，任何真实环境都不得使用。

## 重要安全声明

- 所有密钥/口令在本目录中都是**公开测试夹具**，仅用于本地/CI 的 AC-15 验证；不得用于任何真实银行或生产环境。
- 真实使用时：私钥/证书/共享密钥只能通过 UI/`upsert_key_ref` 写入本地 `SecretStore`，脚本只通过 KeyRef 名称引用；不得把密钥写进规则、脚本、YAML、事件或日志。
- 导出 `service.yaml` 永远不含密钥；导入后需重新上传 secret（`KEY_REF_SECRET_REQUIRED`）。

## 导入与运行（AC-15 步骤）

1. 启动桌面应用（MCP 已默认开启，见 05 §1）；通过 MCP `import_config`（`dry_run:false`）或 UI 导入对应 `service.yaml`。
2. 通过 MCP `upsert_key_ref`（或 UI）为每个 KeyRef 上传测试材料：
   - Profile A（`profile_id` 用导入后的 bank-a Profile ID）：
     - `rsa-signing-private`：`key_type=pem_private_key`，`material.format=pem`，`value` 为 `profile-a/keys/rsa_private_test.pem` 文本，`algorithm_hint=RSA_PKCS1_SHA256`。
     - `rsa-signing-public`：`key_type=pem_public_key`，`material.format=pem_public`，`value` 为 `profile-a/keys/rsa_public_test.pem` 文本，`algorithm_hint=RSA_PKCS1_SHA256`。
     - `aes-128-key`：`key_type=symmetric_key`，`material.format=raw_base64`，`value` 为 `vectors.json.keys.keyRefs["aes-128-key"].value`，`algorithm_hint=AES-128-CBC`。
   - Profile B：
     - `hmac-key`：`key_type=raw_secret`，`material.format=raw_base64`，`value` 为 `profile-b/vectors.json.keys.keyRefs["hmac-key"].value`，`algorithm_hint=HMAC-SHA256`。
3. `start_service` 启动 `bank-a-service`（默认 `127.0.0.1:18181`）与 `bank-b-service`（默认 `127.0.0.1:18182`）。
4. 按 `vectors.json.requests[]` 构造请求（必须使用 `requestBodyBase64`/`requestBodyGbkBase64` 的原始字节，不能重新序列化 JSON/重编码 XML）：
   - Profile A：`POST /api/profile-a/pay`，带 `X-Timestamp`、`X-Signature` 与精确请求体；验证 200 响应 JSON 的 `code/dataCipher/iv/signature`、用 `rsa-signing-public` 验证签名（输入 `iv + "." + dataCipher`）、用 `aes-128-key` 和响应 `iv` 解密 `dataCipher` 得到 `expectedResponseCipherPlaintext`；错误签名用例验证 401 `expectedResponseBody`。
   - Profile B：`POST /api/profile-b/notify`，带 `X-Timestamp`、`X-Signature`（对 GBK 请求字节 HMAC）与精确 GBK 请求体；验证 200 响应头 `Content-Type: application/xml; charset=GBK`、`X-Signature`（对 GBK 响应字节 HMAC）和响应 GBK 字节；错误签名用例验证 401。
5. 检查 `query_events`/`get_event`（安全投影）无密钥内容、导出配置无密钥、日志无密钥；停止服务后清理测试 Profile/规则/事件。
6. 独立原语：用 `test_key_ref` 或核心测试验证 `vectors.json.primitives`（RSA PKCS#1 加解密、AES-128-CBC/PKCS#7、HMAC、GBK 编解码）。

## 测试向量说明与确定性

- **Profile A 响应签名/envelope 确定性（仅合成向量）**：AES-CBC 的响应 IV 由 `SHA-256("response:" + X-Timestamp)` 前 16 字节派生（模板脚本内计算），仅用于让 `vectors.json` 可逐字节复现；**不得把该确定性派生当作真实银行协议的默认 IV 方案**。真实银行 Profile 必须按协议约定使用 CSPRNG 随机 IV（每次响应/请求不同并随密文传输）或协议明确规定的 IV；AES-CBC 明文 IV 不构成认证，真实协议应按银行规范配合 MAC/签名（模板 A 的 envelope 用 RSA 签名覆盖 `iv + dataCipher`）。
- **RSA PKCS#1 v1.5 加密随机性**：`primitives.rsaPkcs1EncryptDecrypt.ciphertextBase64` 是固定一次生成的密文，用于验证 `decrypt` 得到 `plaintext`；`encrypt` 每次填充随机，不能用密文相等断言，只能 `encrypt → decrypt` 往返断言。
- **Profile B 的 GBK 字节**：向量使用 Python `gbk` 与 `encoding_rs` 对所选字符一致的 GBK 字节；实现测试应直接比较 `requestBodyGbkBase64` / `expectedResponseGbkBase64`，避免平台默认编码差异。
- **Content-Type 规范化**：模板 A 脚本显式返回 `content-type: application/json;charset=UTF-8`（原样保留）；模板 B 返回 `contentType=application/xml` + `charset=gbk`，构建器按 01 §2.3/02 §3.1 追加为 `application/xml; charset=GBK`。测试以实际规范化规则为准，但不得出现头声明 GBK 而字节为 UTF-8 的不一致。
- **密钥算法提示**：`symmetric_key` 的 `algorithmHint` 必须与调用算法一致（`AES-128-CBC` 16 bytes；`HMAC-SHA256` 用 `raw_secret`/`symmetric_key` 均可）。AES-CBC 必须显式传 16-byte IV，padding 固定 PKCS#7；不支持缺省 IV。

## 文件落点汇总

```
docs/design/templates/
  README.md
  profile-a/
    service.yaml
    script.js
    vectors.json
    keys/rsa_private_test.pem   # test-only public fixture
    keys/rsa_public_test.pem
  profile-b/
    service.yaml
    script.js
    vectors.json
```

对应的自动化测试落点：`core/tests/crypto_profile_m1.rs`（T-RSP-09/10/11、AC-15）；实现时把 `vectors.json` 作为 fixture 读取（测试中只读，不复制密钥到仓库其他位置）。
