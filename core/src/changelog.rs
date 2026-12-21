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

//! 版本更新说明与升级检测
//!
//! [`CHANGELOG`] 在编译期嵌入仓库根目录的 `CHANGELOG.md`，是应用内「版本更新」弹窗的数据源：
//! [`notes_for`] 按版本号抽取对应小节；[`detect_upgrade`] 对比上次启动记录的版本号，
//! 决定这次启动是否需要提示，并把当前版本号写回记录文件。

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// 仓库根目录的更新日志（Keep a Changelog 格式，`## [<版本号>]` 分节）
pub static CHANGELOG: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../CHANGELOG.md"));

/// 一次版本更新：从 `from` 到 `to`，附 `to` 的更新说明（CHANGELOG 中没有对应小节时为 None）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeNotice {
    pub from: String,
    pub to: String,
    pub notes: Option<String>,
}

/// 抽取 `## [<version>]` 小节的正文（Markdown，不含标题行与首尾空行）；没有该版本时返回 None
///
/// 小节到下一个二级标题（`## `）为止，其间的三级标题（`### 新增` 等）属于正文。
/// 标题也接受不带方括号的写法（`## 0.4.0`）。
pub fn notes_for<'a>(changelog: &'a str, version: &str) -> Option<&'a str> {
    let mut start: Option<usize> = None;
    let mut offset = 0;
    for line in changelog.split_inclusive('\n') {
        if let Some(v) = heading_version(line) {
            // 已经在目标小节里，碰到下一个二级标题即结束
            if let Some(s) = start {
                return Some(changelog[s..offset].trim());
            }
            if v == version {
                start = Some(offset + line.len());
            }
        }
        offset += line.len();
    }
    // 目标小节是文件最后一节
    start.map(|s| changelog[s..].trim())
}

/// 解析二级标题行中的版本号：`## [0.4.0] - 2026-12-02` 或 `## 0.4.0` → Some("0.4.0")；
/// 不是二级标题时返回 None（`### ` 等更深一级的标题不算）
fn heading_version(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("## ")?.trim();
    match rest.strip_prefix('[') {
        Some(bracketed) => bracketed.split_once(']').map(|(v, _)| v),
        None => rest.split_whitespace().next(),
    }
}

/// 对比上次启动记录的版本号，决定是否需要提示升级，并把当前版本写回记录文件
///
/// 首次启动（记录文件不存在或为空）只记录当前版本、不提示；版本号不同才返回提示，
/// 其中 `notes` 取自 `changelog` 中当前版本的小节。版本比较只看字符串是否相等，不做语义化比较。
pub fn detect_upgrade(
    last_version_path: &Path,
    current_version: &str,
    changelog: &str,
) -> io::Result<Option<UpgradeNotice>> {
    let last = fs::read_to_string(last_version_path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    fs::write(last_version_path, current_version)?;

    Ok(match last {
        Some(from) if from != current_version => Some(UpgradeNotice {
            from,
            to: current_version.to_string(),
            notes: notes_for(changelog, current_version).map(str::to_string),
        }),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# 更新日志\n\n说明文字。\n\n## [Unreleased]\n\n### 新增\n- 未发布的改动\n\n## [0.4.0-beta.8] - 2026-12-03\n\n### 新增\n- 规则命名\n\n### 修复\n- 某个修复\n\n## 0.3.0 - 2026-09-01\n- 老版本条目\n";

    #[test]
    fn heading_version_parses_both_styles() {
        assert_eq!(heading_version("## [0.4.0] - 2026-12-02"), Some("0.4.0"));
        assert_eq!(heading_version("## [Unreleased]\n"), Some("Unreleased"));
        assert_eq!(heading_version("## 0.3.0 - 2026-09-01"), Some("0.3.0"));
        assert_eq!(
            heading_version("##   [0.4.0-beta.8]\r\n"),
            Some("0.4.0-beta.8")
        );
        assert_eq!(heading_version("### 新增"), None, "三级标题不是小节边界");
        assert_eq!(heading_version("- 提到 ## 不是标题"), None);
    }

    #[test]
    fn notes_for_extracts_section_body() {
        assert_eq!(
            notes_for(SAMPLE, "0.4.0-beta.8"),
            Some("### 新增\n- 规则命名\n\n### 修复\n- 某个修复")
        );
        // 无方括号写法、文件最后一节
        assert_eq!(notes_for(SAMPLE, "0.3.0"), Some("- 老版本条目"));
        // 缺少的版本
        assert_eq!(notes_for(SAMPLE, "9.9.9"), None);
        // 文件开头的说明文字不属于任何小节
        assert!(
            !notes_for(SAMPLE, "Unreleased")
                .unwrap()
                .contains("说明文字")
        );
    }

    #[test]
    fn notes_for_handles_crlf_and_no_trailing_newline() {
        let crlf = "## [1.0.0]\r\n- a\r\n- b\r\n## [0.9.0]\r\n- old";
        assert_eq!(notes_for(crlf, "1.0.0"), Some("- a\r\n- b"));
        assert_eq!(notes_for(crlf, "0.9.0"), Some("- old"));
    }

    /// 嵌入的真实更新日志能按版本取到内容，且文件首个二级标题是 Unreleased
    #[test]
    fn bundled_changelog_is_well_formed() {
        let first_heading = CHANGELOG
            .lines()
            .find(|l| heading_version(l).is_some())
            .expect("CHANGELOG 至少有一个二级标题");
        assert_eq!(heading_version(first_heading), Some("Unreleased"));
        // Unreleased 与任何版本号都不会相等，所以具体版本的查找只能命中真实小节
        assert!(notes_for(CHANGELOG, "0.4.0-beta.7").is_some());
    }

    fn temp_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("mockproxyrs-last-version-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn first_launch_records_version_without_notice() {
        let path = temp_path();
        assert_eq!(
            detect_upgrade(&path, "0.4.0", SAMPLE).unwrap(),
            None,
            "首次启动不提示"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "0.4.0",
            "但记录当前版本"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn same_version_is_silent_and_change_is_noticed() {
        let path = temp_path();
        detect_upgrade(&path, "0.4.0", SAMPLE).unwrap();
        assert_eq!(detect_upgrade(&path, "0.4.0", SAMPLE).unwrap(), None);

        let notice = detect_upgrade(&path, "0.4.0-beta.8", SAMPLE)
            .unwrap()
            .expect("版本变化应提示");
        assert_eq!(notice.from, "0.4.0");
        assert_eq!(notice.to, "0.4.0-beta.8");
        assert!(notice.notes.as_deref().unwrap().contains("规则命名"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "0.4.0-beta.8",
            "记录已更新为新版本"
        );

        // 只提示一次：再次启动同一版本不再提示
        assert_eq!(detect_upgrade(&path, "0.4.0-beta.8", SAMPLE).unwrap(), None);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn blank_record_counts_as_first_launch_and_missing_notes_is_none() {
        let path = temp_path();
        fs::write(&path, "  \n").unwrap();
        assert_eq!(detect_upgrade(&path, "0.4.0", SAMPLE).unwrap(), None);

        // 有旧版本但更新日志里没有当前版本的小节：仍然提示，notes 为 None（前端显示占位文案）
        let notice = detect_upgrade(&path, "9.9.9", SAMPLE).unwrap().unwrap();
        assert_eq!(
            (notice.from.as_str(), notice.to.as_str()),
            ("0.4.0", "9.9.9")
        );
        assert_eq!(notice.notes, None);
        let _ = fs::remove_file(path);
    }
}
