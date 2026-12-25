-- 规则分组：服务内规则的命名容器，只影响组织与展示，不影响匹配。
CREATE TABLE mock_rule_group (
    id         TEXT PRIMARY KEY,
    service_id TEXT NOT NULL REFERENCES mock_service(id) ON DELETE CASCADE,
    name       TEXT,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_mock_rule_group_service
    ON mock_rule_group(service_id, created_at DESC);

ALTER TABLE mock_rule ADD COLUMN group_id TEXT REFERENCES mock_rule_group(id) ON DELETE SET NULL;

CREATE INDEX idx_mock_rule_group_id ON mock_rule(group_id, created_at DESC);

-- 兜底：历史数据 created_at 为空时用 rowid 回填，保证确定性顺序与读取非空
UPDATE mock_rule SET created_at = rowid WHERE created_at IS NULL;
