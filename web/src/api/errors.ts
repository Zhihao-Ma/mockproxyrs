/**
 * Copyright 2024 mazao
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

/**
 * 控制层结构化错误（与 Rust ControlError 对应）
 */
export interface ControlError {
  code: string;
  message: string;
  details?: unknown;
  retryable: boolean;
}

export function isControlError(value: unknown): value is ControlError {
  if (!value || typeof value !== "object") return false;
  const obj = value as Record<string, unknown>;
  return typeof obj.code === "string" && typeof obj.message === "string";
}

/**
 * 把 Tauri 返回的错误统一归一化为 ControlError。
 *
 * Tauri 命令返回 Err(ControlError) 时前端收到的是对象；
 * 旧类型命令（启动检查 / 脚本校验等）可能返回字符串（可能是 JSON 字符串）。
 */
export function normalizeControlError(error: unknown): ControlError {
  if (isControlError(error)) {
    return {
      code: error.code,
      message: error.message,
      details: error.details,
      retryable: Boolean(error.retryable),
    };
  }
  if (typeof error === "string") {
    const trimmed = error.trim();
    if (trimmed.startsWith("{")) {
      try {
        const parsed: unknown = JSON.parse(trimmed);
        if (isControlError(parsed)) {
          return {
            code: parsed.code,
            message: parsed.message,
            details: parsed.details,
            retryable: Boolean(parsed.retryable),
          };
        }
      } catch {
        // 非 JSON 字符串，按普通错误处理
      }
    }
    return { code: "UNKNOWN", message: error, retryable: false };
  }
  if (error && typeof error === "object") {
    const obj = error as Record<string, unknown>;
    const message = typeof obj.message === "string" ? obj.message : String(error);
    return {
      code: typeof obj.code === "string" ? obj.code : "UNKNOWN",
      message,
      details: obj.details,
      retryable: Boolean(obj.retryable),
    };
  }
  return { code: "UNKNOWN", message: String(error), retryable: false };
}

/** 错误提示文案：优先 message，否则退回原始字符串 */
export function controlErrorMessage(error: unknown): string {
  return normalizeControlError(error).message;
}

export function isErrorCode(error: unknown, code: string): boolean {
  return normalizeControlError(error).code === code;
}

export function isRevisionConflict(error: unknown): boolean {
  return isErrorCode(error, "REVISION_CONFLICT");
}
