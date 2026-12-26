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

mod commands;
mod single_instance;
mod state;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use commands::*;
use log::{info, warn};
use mockproxyrs_core::control::service::ControlService;
use mockproxyrs_core::repository::SqliteRepository;
use single_instance::{AcquireOutcome, PrimaryInstance};
use state::{AppState, StartupError, StartupState};
use tauri::Manager;

/// 初始化日志
fn init_log(log_dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(log_dir);
    let log_file = log_dir.join("mockproxyrs.log");
    let _ = fast_log::init(
        fast_log::config::Config::new()
            .chan_len(Some(100000))
            .level(log::LevelFilter::Info)
            .split::<fast_log::plugin::file_split::RawFile, _, _, _>(
                log_file.to_str().unwrap(),
                fast_log::plugin::file_split::KeepType::KeepTime(Duration::from_secs(
                    30 * 24 * 60 * 60,
                )),
                fast_log::plugin::packer::LogPacker {},
                fast_log::plugin::file_split::Rolling::new(
                    fast_log::plugin::file_split::RollingType::BySize(
                        fast_log::consts::LogSize::MB(1),
                    ),
                ),
            ),
    );
}

/// 数据目录优先级：--data-dir <path> > MOCKPROXYRS_DATA_DIR > 平台默认目录
fn resolve_data_dir() -> PathBuf {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--data-dir" && i + 1 < args.len() {
            let v = args[i + 1].trim().to_string();
            if !v.is_empty() {
                return PathBuf::from(v);
            }
        } else if let Some(v) = args[i].strip_prefix("--data-dir=") {
            let v = v.trim();
            if !v.is_empty() {
                return PathBuf::from(v);
            }
        }
        i += 1;
    }
    if let Ok(v) = std::env::var("MOCKPROXYRS_DATA_DIR") {
        let v = v.trim();
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    // dev 与 release 数据目录隔离（单实例 + 规则分组版本引入）
    let dir_name = if cfg!(debug_assertions) {
        "mockproxyrs-dev"
    } else {
        "mockproxyrs"
    };
    dirs::data_local_dir()
        .map(|p| p.join(dir_name))
        .unwrap_or_else(|| PathBuf::from(format!(".{}", dir_name)))
}

#[cfg(unix)]
fn restrict_permissions(path: &std::path::Path, dir: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if dir { 0o700 } else { 0o600 };
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(mode);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &std::path::Path, _dir: bool) {}

fn classify_db_error(message: &str) -> &'static str {
    let lower = message.to_ascii_lowercase();
    if lower.contains("malformed") || lower.contains("corrupt") || lower.contains("not a database")
    {
        "DATABASE_CORRUPT"
    } else if lower.contains("migration") || lower.contains("migrate") {
        "MIGRATION_FAILED"
    } else {
        "DATABASE_INIT_FAILED"
    }
}

fn startup(data_dir: PathBuf) -> StartupState {
    let db_path = data_dir.join("data.db");
    let err = |code: &str, message: String| {
        StartupState::Failed(StartupError {
            code: code.to_string(),
            message,
            data_dir: data_dir.to_string_lossy().to_string(),
            db_path: db_path.to_string_lossy().to_string(),
        })
    };
    let repo = match SqliteRepository::new(&db_path) {
        Ok(repo) => repo,
        Err(e) => {
            let msg = e.to_string();
            return err(classify_db_error(&msg), msg);
        }
    };
    match tauri::async_runtime::block_on(ControlService::new(Arc::new(repo), data_dir.clone())) {
        Ok(control) => StartupState::Ready { control },
        Err(e) => err(&e.code, e.message),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let data_dir = resolve_data_dir();

    // 单实例必须在任何副作用（日志/数据库/脚本引擎/端口/窗口）之前判定：
    // 第二实例不触碰 data_dir，不初始化日志/DB，直接激活主窗口后退出。
    let runtime_dir = single_instance::default_runtime_dir();
    let primary = match single_instance::try_acquire_or_activate(&runtime_dir, &data_dir) {
        Ok(AcquireOutcome::Primary(primary)) => primary,
        Ok(AcquireOutcome::ActivatedElsewhere) => return,
        Err(e) => {
            eprintln!("mockproxyrs 启动失败: {}", e);
            std::process::exit(1);
        }
    };

    let _ = std::fs::create_dir_all(&data_dir);
    restrict_permissions(&data_dir, true);

    let log_dir = data_dir.join("logs");
    init_log(&log_dir);
    info!("Mockproxyrs starting (data_dir={:?})...", data_dir);

    let state = AppState::new(startup(data_dir.clone()), data_dir.clone());

    if let StartupState::Ready { control } = &state.startup {
        let control = control.clone();
        tauri::async_runtime::spawn(async move {
            let status = control.mcp.boot().await;
            info!(
                "MCP boot: running={} port={:?} last_error={:?}",
                status.running, status.port, status.last_error
            );
            control.nacos.notify();
        });
    } else {
        warn!("startup failed; MCP will not auto-start");
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(state)
        .manage(primary)
        .setup(|app| {
            // 窗口已创建：登记 AppHandle；此前收到的激活请求转为立即聚焦
            let primary = app.state::<PrimaryInstance>();
            primary.bind_app(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    // 关闭主窗口即退出应用（含 macOS），不依赖系统默认驻留行为；
                    // 先置 stopping，避免退出过程中向重复启动的第二实例回复 OK。
                    api.prevent_close();
                    if let Some(primary) = window.try_state::<PrimaryInstance>() {
                        primary.begin_shutdown();
                    }
                    window.app_handle().exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            // 启动/应用
            get_startup_status,
            check_app_update,
            get_runtime_status,
            // 服务
            list_services,
            get_service,
            create_service,
            update_service,
            delete_service,
            start_service,
            stop_service,
            restart_service,
            add_service,
            delete_rules_by_service,
            // 规则
            list_rules,
            get_rule,
            create_rule,
            update_rule,
            set_rule_enabled,
            set_rule_mode,
            set_rule_fault,
            delete_rule,
            add_rule,
            // 规则分组与批量操作
            list_rule_groups,
            add_rule_group,
            rename_rule_group,
            delete_rule_group,
            set_rule_group,
            set_group_rules_enabled,
            set_all_rules_enabled,
            analyze_rule_conflicts,
            // 响应变体
            list_response_variants,
            add_response_variant,
            update_response_variant,
            rename_response_variant,
            select_response_variant,
            delete_response_variant,
            add_variant,
            rename_variant,
            update_variant,
            select_variant,
            delete_variant,
            validate_script,
            // 场景
            list_scenarios,
            create_scenario,
            rename_scenario,
            delete_scenario,
            activate_scenario,
            clone_scenario,
            // 事件
            create_channel,
            destroy_channel,
            subscribe_rule_changes,
            query_events,
            count_events,
            get_event,
            clear_events,
            export_events,
            event_to_rule,
            // 导入导出
            export_config,
            import_config,
            import_har,
            // Profile / KeyRef
            list_profiles,
            upsert_profile,
            delete_profile,
            list_key_refs,
            upsert_key_ref,
            delete_key_ref,
            test_key_ref,
            trigger_callback,
            // Nacos
            list_nacos_connections,
            upsert_nacos_connection,
            delete_nacos_connection,
            test_nacos_connection,
            get_nacos_status,
            retry_nacos_registration,
            // 设置 / 兼容
            get_settings,
            update_settings,
            import_legacy_mcp_prefs,
            // MCP
            start_mcp_server,
            stop_mcp_server,
            get_mcp_status,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| match event {
        tauri::RunEvent::ExitRequested { .. } => {
            if let Some(primary) = app_handle.try_state::<PrimaryInstance>() {
                primary.begin_shutdown();
            }
        }
        tauri::RunEvent::Exit => {
            if let Some(primary) = app_handle.try_state::<PrimaryInstance>() {
                primary.begin_shutdown();
            }
            let state = app_handle.state::<AppState>();
            if let Ok(control) = state.control() {
                tauri::async_runtime::block_on(control.shutdown());
            }
        }
        _ => {}
    });
}
