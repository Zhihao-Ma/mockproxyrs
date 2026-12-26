/**
 * 结构化响应（MockResponseSpec）前端工具：默认值、字符集解析与保存前校验。
 */

import type {
  BodyEncoding,
  Charset,
  HeaderEntry,
  MockResponseSpec,
  ResponseKind,
} from "@/types";

export const CHARSET_OPTIONS: { value: Charset; label: string }[] = [
  { value: "utf-8", label: "UTF-8" },
  { value: "gbk", label: "GBK" },
  { value: "gb18030", label: "GB18030" },
];

export function defaultResponseSpec(): MockResponseSpec {
  return {
    kind: "static",
    status: 200,
    headers: [],
    contentType: null,
    charset: null,
    bodyEncoding: "text",
    body: "",
  };
}

/** 补齐缺省字段并深拷贝（后端/旧数据可能缺字段） */
export function normalizeResponseSpec(input: Partial<MockResponseSpec> | null | undefined): MockResponseSpec {
  const spec = input ?? {};
  return {
    kind: spec.kind === "script" ? "script" : "static",
    status: typeof spec.status === "number" && Number.isFinite(spec.status) ? spec.status : 200,
    headers: Array.isArray(spec.headers)
      ? spec.headers.map((h) => ({
          name: String(h?.name ?? ""),
          value: String(h?.value ?? ""),
        }))
      : [],
    contentType: typeof spec.contentType === "string" ? spec.contentType : null,
    charset: isCharset(spec.charset) ? spec.charset : null,
    bodyEncoding: spec.bodyEncoding === "base64" ? "base64" : "text",
    body: typeof spec.body === "string" ? spec.body : "",
  };
}

export function cloneResponseSpec(spec: MockResponseSpec): MockResponseSpec {
  return {
    ...spec,
    headers: spec.headers.map((h) => ({ name: h.name, value: h.value })),
  };
}

function isCharset(value: unknown): value is Charset {
  return value === "utf-8" || value === "gbk" || value === "gb18030";
}

export function isCharsetValue(value: string): value is Charset {
  return isCharset(value);
}

/** 解析 Content-Type 中的 charset 参数；返回 invalid 表示存在但不支持 */
export function parseContentTypeCharset(contentType: string | null): {
  charset: Charset | null;
  invalid?: string;
} {
  if (!contentType) return { charset: null };
  for (const part of contentType.split(";").slice(1)) {
    const idx = part.indexOf("=");
    if (idx < 0) continue;
    if (part.slice(0, idx).trim().toLowerCase() !== "charset") continue;
    const raw = part
      .slice(idx + 1)
      .trim()
      .replace(/^"(.*)"$/, "$1")
      .trim()
      .toLowerCase();
    if (raw === "utf-8" || raw === "utf8") return { charset: "utf-8" };
    if (raw === "gbk" || raw === "gb2312" || raw === "x-gbk") return { charset: "gbk" };
    if (raw === "gb18030") return { charset: "gb18030" };
    return { charset: null, invalid: raw };
  }
  return { charset: null };
}

export function charsetContentTypeName(charset: Charset): string {
  switch (charset) {
    case "gbk":
      return "GBK";
    case "gb18030":
      return "GB18030";
    default:
      return "UTF-8";
  }
}

export interface CharsetResolution {
  effective: Charset;
  fromContentType: boolean;
  error: string | null;
}

/** 与后端 MockResponseSpec::resolve_charset 一致：Content-Type charset → 显式 charset → Profile 默认 → utf-8 */
export function resolveCharset(
  spec: Pick<MockResponseSpec, "contentType" | "charset">,
  profileDefault?: Charset | null,
): CharsetResolution {
  const parsed = parseContentTypeCharset(spec.contentType);
  if (parsed.invalid) {
    return {
      effective: "utf-8",
      fromContentType: false,
      error: `不支持的 charset: ${parsed.invalid}`,
    };
  }
  if (parsed.charset && spec.charset && parsed.charset !== spec.charset) {
    return {
      effective: parsed.charset,
      fromContentType: true,
      error: `Content-Type 中的 charset (${parsed.charset}) 与显式 charset (${spec.charset}) 冲突`,
    };
  }
  const effective = parsed.charset ?? spec.charset ?? profileDefault ?? "utf-8";
  return { effective, fromContentType: Boolean(parsed.charset), error: null };
}

export function effectiveContentType(
  spec: Pick<MockResponseSpec, "contentType" | "charset">,
  profileDefault?: Charset | null,
): string {
  if (spec.contentType && spec.contentType.trim()) return spec.contentType;
  const { effective } = resolveCharset(spec, profileDefault);
  return `application/json;charset=${charsetContentTypeName(effective)}`;
}

/** 与后端 RESERVED_RESPONSE_HEADERS 一致 */
export const RESERVED_RESPONSE_HEADERS = [
  "content-length",
  "transfer-encoding",
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "te",
  "trailer",
  "upgrade",
] as const;

const HEADER_NAME_RE = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;

export interface HeaderValidationResult {
  /** 每个 header 行的错误（null 表示通过） */
  rowErrors: (string | null)[];
  error: string | null;
}

export function validateHeaders(
  spec: Pick<MockResponseSpec, "headers" | "contentType">,
): HeaderValidationResult {
  const rowErrors: (string | null)[] = [];
  let error: string | null = null;
  let headerContentType: string | null = null;
  for (const h of spec.headers) {
    const name = h.name.trim();
    if (!name) {
      rowErrors.push("Header 名称不能为空");
      error ??= "存在空的 Header 名称";
      continue;
    }
    const lower = name.toLowerCase();
    if ((RESERVED_RESPONSE_HEADERS as readonly string[]).includes(lower)) {
      rowErrors.push(`保留 Header 不允许设置: ${name}`);
      error ??= `Header "${name}" 为保留头，不能自定义`;
      continue;
    }
    if (!HEADER_NAME_RE.test(name)) {
      rowErrors.push(`非法 Header 名称: ${name}`);
      error ??= `Header 名称非法: ${name}`;
      continue;
    }
    let badValue = false;
    for (let i = 0; i < h.value.length; i++) {
      const code = h.value.charCodeAt(i);
      if (code === 0x09) continue;
      if (code < 0x20 || code === 0x7f) {
        badValue = true;
        break;
      }
    }
    if (badValue) {
      rowErrors.push(`Header "${name}" 包含非法控制字符`);
      error ??= `Header "${name}" 的值包含非法控制字符`;
      continue;
    }
    if (lower === "content-type") {
      if (headerContentType !== null && headerContentType.trim() !== h.value.trim()) {
        rowErrors.push("存在相互冲突的多个 Content-Type");
        error ??= "存在相互冲突的多个 Content-Type Header";
        continue;
      }
      headerContentType = h.value;
    }
    rowErrors.push(null);
  }
  if (
    error === null &&
    spec.contentType &&
    headerContentType &&
    spec.contentType.trim() !== headerContentType.trim()
  ) {
    error = "Content-Type Header 与 contentType 字段冲突";
  }
  return { rowErrors, error };
}

/** 保存前响应校验：返回中文错误信息，null 表示通过 */
export function validateResponseSpec(
  spec: MockResponseSpec,
  profileDefault?: Charset | null,
): string | null {
  if (!Number.isInteger(spec.status) || spec.status < 200 || spec.status > 599) {
    return "状态码必须是 200~599 的最终响应状态码（1xx 被拒绝）";
  }
  const headerValidation = validateHeaders(spec);
  if (headerValidation.error) return headerValidation.error;

  const charsetResolution = resolveCharset(spec, profileDefault);
  if (charsetResolution.error) return charsetResolution.error;

  if (spec.kind === "static") {
    const hasContent =
      spec.bodyEncoding === "base64" ? spec.body.trim() !== "" : spec.body !== "";
    if ((spec.status === 204 || spec.status === 304) && hasContent) {
      return `状态码 ${spec.status} 不允许携带响应体`;
    }
    if (spec.bodyEncoding === "base64" && spec.body.trim() !== "") {
      const compact = spec.body.replace(/\s+/g, "");
      if (!/^[A-Za-z0-9+/]*={0,2}$/.test(compact) || compact.length % 4 !== 0) {
        return "响应体不是合法的 Base64 字符串";
      }
    }
  }
  return null;
}

export function responseKindLabel(kind: ResponseKind): string {
  return kind === "script" ? "JS 脚本" : "JSON";
}

export function bodyEncodingLabel(encoding: BodyEncoding): string {
  return encoding === "base64" ? "Base64" : "文本";
}

export function headerEntriesToText(entries: HeaderEntry[]): string {
  return entries.map((h) => `${h.name}: ${h.value}`).join("\n");
}
