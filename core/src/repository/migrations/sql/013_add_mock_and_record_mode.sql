-- 013：规则模式新增 mock_and_record（返回 Mock 响应，同时转发上游并记录真实响应）
-- SQLite 无法直接修改 CHECK 约束，重建 mock_rule；保留全部列、数据（含 group_id）与索引。
CREATE TABLE mock_rule_new (
    id TEXT PRIMARY KEY,
    service_id TEXT NOT NULL REFERENCES mock_service(id) ON DELETE CASCADE,
    scenario_id TEXT NOT NULL REFERENCES mock_scenario(id) ON DELETE RESTRICT,
    name TEXT,
    url_pattern TEXT NOT NULL,
    is_regex INTEGER NOT NULL DEFAULT 0,
    method TEXT NOT NULL DEFAULT 'ALL',
    enabled INTEGER NOT NULL DEFAULT 1,
    priority INTEGER NOT NULL DEFAULT 0,
    mode TEXT NOT NULL DEFAULT 'mock' CHECK (mode IN ('mock','forward','record','mock_and_record')),
    delay_ms INTEGER,
    conditions_json TEXT NOT NULL DEFAULT '{}',
    fault_json TEXT,
    response_json TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('manual','recorded','har','openapi')),
    requires_mode_choice INTEGER NOT NULL DEFAULT 0,
    selected_variant_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    group_id TEXT REFERENCES mock_rule_group(id) ON DELETE SET NULL
);

INSERT INTO mock_rule_new (
    id, service_id, scenario_id, name, url_pattern, is_regex, method, enabled,
    priority, mode, delay_ms, conditions_json, fault_json, response_json, source,
    requires_mode_choice, selected_variant_id, created_at_ms, updated_at_ms, group_id
)
SELECT
    id, service_id, scenario_id, name, url_pattern, is_regex, method, enabled,
    priority, mode, delay_ms, conditions_json, fault_json, response_json, source,
    requires_mode_choice, selected_variant_id, created_at_ms, updated_at_ms, group_id
FROM mock_rule;

DROP TABLE mock_rule;
ALTER TABLE mock_rule_new RENAME TO mock_rule;
CREATE INDEX idx_mock_rule_service_scenario ON mock_rule(service_id, scenario_id, enabled);
CREATE INDEX idx_mock_rule_priority ON mock_rule(service_id, scenario_id, priority DESC, created_at_ms ASC, id ASC);
CREATE INDEX idx_mock_rule_group_id ON mock_rule(group_id, created_at_ms DESC);
