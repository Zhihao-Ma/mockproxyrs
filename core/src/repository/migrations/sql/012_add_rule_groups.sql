-- 规则分组（合并自 v0.5.0 的 009_add_rule_groups，本仓 M1 迁移编号顺延为 012）
-- 分组是服务内规则的命名容器：只影响组织与展示，不影响匹配优先级。
CREATE TABLE mock_rule_group (
    id            TEXT PRIMARY KEY,
    service_id    TEXT NOT NULL REFERENCES mock_service(id) ON DELETE CASCADE,
    name          TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX idx_mock_rule_group_service
    ON mock_rule_group(service_id, created_at_ms DESC);

ALTER TABLE mock_rule ADD COLUMN group_id TEXT REFERENCES mock_rule_group(id) ON DELETE SET NULL;

CREATE INDEX idx_mock_rule_group_id ON mock_rule(group_id, created_at_ms DESC);
