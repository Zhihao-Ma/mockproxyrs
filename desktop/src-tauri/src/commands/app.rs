//! 应用级命令：启动状态与版本更新提示

use serde::Serialize;
use tauri::State;

use mockproxyrs_core::changelog::{detect_upgrade, UpgradeNotice, CHANGELOG};

use crate::state::{AppState, StartupError, StartupState};

/// 上次启动时的版本号记录文件（应用数据目录下），内容就是版本号字符串
const LAST_VERSION_FILE: &str = "last_version";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupStatus {
    pub ok: bool,
    pub data_dir: String,
    pub error: Option<StartupError>,
}

/// 查询启动状态（RUN-02：启动失败时前端渲染错误页）
#[tauri::command]
pub async fn get_startup_status(state: State<'_, AppState>) -> Result<StartupStatus, String> {
    let data_dir = state.data_dir.to_string_lossy().to_string();
    Ok(match &state.startup {
        StartupState::Ready { .. } => StartupStatus {
            ok: true,
            data_dir,
            error: None,
        },
        StartupState::Failed(err) => StartupStatus {
            ok: false,
            data_dir,
            error: Some(err.clone()),
        },
    })
}

/// 启动时调用一次：对比上次启动记录的版本号，升级后返回更新提示（含当前版本的更新说明）
///
/// 首次启动或版本未变返回 None；版本号取自编译时的 Cargo 包版本，与 tauri.conf.json 保持一致。
#[tauri::command]
pub async fn check_app_update(state: State<'_, AppState>) -> Result<Option<UpgradeNotice>, String> {
    let path = state.data_dir.join(LAST_VERSION_FILE);
    detect_upgrade(&path, env!("CARGO_PKG_VERSION"), CHANGELOG).map_err(|e| e.to_string())
}
