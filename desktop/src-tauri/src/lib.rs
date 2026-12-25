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

use commands::*;
use log::info;
use mockproxyrs_core::mock::ScriptEngine;
use mockproxyrs_core::repository::SqliteRepository;
use single_instance::{AcquireOutcome, PrimaryInstance};
use state::AppState;
use std::time::Duration;
use tauri::Manager;

/// 初始化日志
fn init_log(log_dir: &std::path::Path) {
    // 创建日志目录
    let _ = std::fs::create_dir_all(log_dir);

    // 日志文件路径
    let log_file = log_dir.join("mockproxyrs.log");

    // 初始化 fast_log
    fast_log::init(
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
    )
    .unwrap();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 数据目录（dev 与 release 隔离）；此阶段只计算路径，不创建目录。
    let data_dir_name = if cfg!(debug_assertions) {
        "mockproxyrs-dev"
    } else {
        "mockproxyrs"
    };
    let data_dir = dirs::data_local_dir()
        .map(|p| p.join(data_dir_name))
        .expect("Failed to get data directory");

    // 单实例必须在任何副作用（日志/数据库/端口/窗口）之前完成：
    // 第二实例不触碰 data_dir，不初始化日志/数据库/脚本引擎。
    let runtime_dir = single_instance::default_runtime_dir();
    let primary = match single_instance::try_acquire_or_activate(&runtime_dir) {
        Ok(AcquireOutcome::Primary(primary)) => primary,
        Ok(AcquireOutcome::ActivatedElsewhere) => return,
        Err(e) => {
            eprintln!("mockproxyrs 启动失败: {}", e);
            std::process::exit(1);
        }
    };

    // 确保目录存在（仅主实例）
    std::fs::create_dir_all(&data_dir).expect("Failed to create data directory");

    // 初始化日志
    let log_dir = data_dir.join("logs");
    init_log(&log_dir);
    info!("Mockproxyrs starting...");

    // 初始化数据库
    let db_path = data_dir.join("data.db");
    info!("Database path: {:?}", db_path);

    let repository = SqliteRepository::new(&db_path).expect("Failed to initialize database");
    let script_engine = ScriptEngine::new().expect("Failed to initialize script engine");
    let state = AppState::new(repository, script_engine, data_dir.clone());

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
            // 服务管理
            list_services,
            list_service_status,
            get_service,
            add_service,
            update_service,
            delete_service,
            start_service,
            stop_service,
            // 规则管理
            list_rules,
            get_rule,
            add_rule,
            update_rule,
            delete_rule,
            delete_rules_by_service,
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
            add_variant,
            rename_variant,
            update_variant,
            select_variant,
            delete_variant,
            // 事件通道
            create_channel,
            destroy_channel,
            subscribe_rule_changes,
            // 脚本校验
            validate_script,
            // MCP 服务器
            start_mcp_server,
            stop_mcp_server,
            get_mcp_status,
            // 应用
            check_app_update,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::ExitRequested { .. } = event {
            if let Some(primary) = app_handle.try_state::<PrimaryInstance>() {
                primary.begin_shutdown();
            }
        }
    });
}
