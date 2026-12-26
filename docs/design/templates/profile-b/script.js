// Profile B（合成验收模板）：XML + GBK + HMAC-SHA256。
// 请求/响应签名都基于实际 GBK 字节（base64 传递），避免 UTF-8 隐式转换破坏验签。
function xmlEscape(s) {
  return String(s)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");
}

function xmlResponse(status, xmlText) {
  var bytesBase64 = crypto.encodeCharset({
    text: xmlText,
    charset: "gbk",
    outputEncoding: "base64"
  });
  var sig = crypto.hmac({
    keyRef: "hmac-key",
    algorithm: "HMAC-SHA256",
    data: bytesBase64,
    dataEncoding: "base64",
    outputEncoding: "base64"
  });
  return {
    status: status,
    headers: { "content-type": "application/xml", "X-Signature": sig },
    charset: "gbk",
    body: xmlText
  };
}

var bodyBase64 = request.bodyBase64 || "";
var signature = request.headers["x-signature"] || "";
var expected = crypto.hmac({
  keyRef: "hmac-key",
  algorithm: "HMAC-SHA256",
  data: bodyBase64,
  dataEncoding: "base64",
  outputEncoding: "base64"
});
if (expected !== signature) {
  return xmlResponse(
    401,
    '<?xml version="1.0" encoding="GBK"?><response><code>B401</code><message>invalid signature</message></response>'
  );
}

var xmlText;
try {
  xmlText = crypto.decodeCharset({
    data: bodyBase64,
    dataEncoding: "base64",
    charset: "gbk"
  });
} catch (e) {
  return xmlResponse(
    400,
    '<?xml version="1.0" encoding="GBK"?><response><code>B400</code><message>invalid gbk xml</message></response>'
  );
}

var msgMatch = xmlText.match(/<msgId>([^<]*)<\/msgId>/);
var contentMatch = xmlText.match(/<content>([^<]*)<\/content>/);
var msgId = msgMatch ? msgMatch[1] : "";
var content = contentMatch ? contentMatch[1] : "";
var responseXml =
  '<?xml version="1.0" encoding="GBK"?><response><code>0000</code><msgId>' +
  xmlEscape(msgId) +
  "</msgId><echo>" +
  xmlEscape(content) +
  "</echo></response>";

return xmlResponse(200, responseXml);
