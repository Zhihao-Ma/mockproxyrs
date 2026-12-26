//! 配置导入导出命令

use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::{
    ExportResult, ExportScope, ImportConfigInput, ImportFormat, ImportReport,
};

use crate::state::AppState;

#[tauri::command]
pub async fn export_config(
    state: State<'_, AppState>,
    scope: Option<ExportScope>,
    format: Option<String>,
) -> Result<ExportResult, ControlError> {
    let format = match format.as_deref() {
        None | Some("yaml") => ImportFormat::Yaml,
        Some("json") => ImportFormat::Json,
        Some(other) => {
            return Err(ControlError::field(
                "format",
                format!("invalid format: {}", other),
            ));
        }
    };
    state
        .control()?
        .export_config(scope.unwrap_or_default(), format)
        .await
}

#[tauri::command]
pub async fn import_config(
    state: State<'_, AppState>,
    input: ImportConfigInput,
) -> Result<ImportReport, ControlError> {
    state.control()?.import_config(input).await
}

#[tauri::command]
pub async fn import_har() -> Result<(), ControlError> {
    Err(ControlError::new(
        "NOT_IMPLEMENTED",
        "import_har is P1 in M1 and not enabled in this build",
    ))
}
