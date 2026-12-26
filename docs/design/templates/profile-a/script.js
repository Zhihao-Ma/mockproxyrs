// Profile A（合成验收模板）：JSON + RSA/SHA-256 签名/验签 + AES-128-CBC 加解密。
// 规则脚本为 JS 函数体；所有密钥通过同一 Profile 的 KeyRef 名称引用，脚本中不出现密钥材料。
function jsonResponse(status, obj) {
  return {
    status: status,
    headers: { "content-type": "application/json;charset=UTF-8" },
    body: JSON.stringify(obj)
  };
}

var timestamp = request.headers["x-timestamp"] || "";
var signature = request.headers["x-signature"] || "";
var bodyBase64 = request.bodyBase64 || "";
var canonical = request.method + "\n" + request.path + "\n" + timestamp + "\n" + bodyBase64;

var verified = crypto.verify({
  keyRef: "rsa-signing-public",
  algorithm: "RSA_PKCS1_SHA256",
  data: canonical,
  dataEncoding: "utf8",
  signature: signature,
  signatureEncoding: "base64"
});
if (!verified) {
  return jsonResponse(401, { code: "A401", message: "invalid signature" });
}

var req;
try {
  var bodyText = crypto.base64Decode({ text: bodyBase64, outputEncoding: "utf8" });
  req = JSON.parse(bodyText);
} catch (e) {
  return jsonResponse(400, { code: "A400", message: "invalid request body" });
}

var plain;
try {
  plain = crypto.decrypt({
    keyRef: "aes-128-key",
    algorithm: "AES-128-CBC",
    data: req.payloadCipher,
    dataEncoding: "base64",
    iv: req.iv,
    ivEncoding: "base64",
    outputEncoding: "utf8"
  });
} catch (e) {
  return jsonResponse(400, { code: "A400", message: "decrypt failed" });
}

var message = "";
try {
  message = JSON.parse(plain).message || "";
} catch (e) {
  return jsonResponse(400, { code: "A400", message: "invalid payload" });
}

var payload = { code: "0000", echo: message };
var respIvHex = crypto.digest({
  algorithm: "SHA-256",
  data: "response:" + timestamp,
  dataEncoding: "utf8",
  outputEncoding: "hex"
}).slice(0, 32);
var respIvB64 = crypto.base64Encode({ data: respIvHex, dataEncoding: "hex" });
var dataCipher = crypto.encrypt({
  keyRef: "aes-128-key",
  algorithm: "AES-128-CBC",
  data: JSON.stringify(payload),
  dataEncoding: "utf8",
  iv: respIvHex,
  ivEncoding: "hex",
  outputEncoding: "base64"
});
var signInput = respIvB64 + "." + dataCipher;
var respSignature = crypto.sign({
  keyRef: "rsa-signing-private",
  algorithm: "RSA_PKCS1_SHA256",
  data: signInput,
  dataEncoding: "utf8",
  outputEncoding: "base64"
});

return {
  status: 200,
  headers: { "content-type": "application/json;charset=UTF-8" },
  body: JSON.stringify({
    code: "0000",
    dataCipher: dataCipher,
    iv: respIvB64,
    signature: respSignature
  })
};
