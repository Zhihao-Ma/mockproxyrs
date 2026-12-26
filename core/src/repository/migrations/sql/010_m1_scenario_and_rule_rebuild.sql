-- 010：场景表；重建 mock_rule / mock_response_variant
CREATE TABLE mock_scenario (
    id TEXT PRIMARY KEY,
    service_id TEXT NOT NULL REFERENCES mock_service(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(service_id, name)
);
CREATE UNIQUE INDEX uq_mock_scenario_default ON mock_scenario(service_id) WHERE is_default = 1;
CREATE UNIQUE INDEX uq_mock_scenario_active ON mock_scenario(service_id) WHERE is_active = 1;
CREATE INDEX idx_mock_scenario_service ON mock_scenario(service_id);

INSERT INTO mock_scenario (id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms)
SELECT 'scn:' || id || ':default', id, 'default', 1, 1, created_at_ms, updated_at_ms
FROM mock_service;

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
    mode TEXT NOT NULL DEFAULT 'mock' CHECK (mode IN ('mock','forward','record')),
    delay_ms INTEGER,
    conditions_json TEXT NOT NULL DEFAULT '{}',
    fault_json TEXT,
    response_json TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('manual','recorded','har','openapi')),
    requires_mode_choice INTEGER NOT NULL DEFAULT 0,
    selected_variant_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

INSERT INTO mock_rule_new (
    id, service_id, scenario_id, name, url_pattern, is_regex, method, enabled,
    priority, mode, delay_ms, conditions_json, fault_json, response_json, source,
    requires_mode_choice, selected_variant_id, created_at_ms, updated_at_ms
)
SELECT
    r.id,
    r.service_id,
    'scn:' || r.service_id || ':default',
    r.name,
    r.url_pattern,
    r.is_regex,
    r.method,
    CASE WHEN r.forward_and_record = 1 THEN 0 ELSE r.enabled END,
    0,
    'mock',
    r.delay_ms,
    '{}',
    NULL,
    json_object(
        'kind', CASE WHEN r.use_script = 1 THEN 'script' ELSE 'static' END,
        'status', 200,
        'headers', json('[]'),
        'contentType', NULL,
        'charset', 'utf-8',
        'bodyEncoding', 'text',
        'body', COALESCE(r.mock_response, '')
    ),
    'manual',
    CASE WHEN r.forward_and_record = 1 THEN 1 ELSE 0 END,
    r.selected_variant_id,
    CAST(strftime('%s','now') AS INTEGER) * 1000
        - (SELECT COALESCE(MAX(COALESCE(created_at, 0)), 0) FROM mock_rule)
        + COALESCE(r.created_at, 0),
    CAST(strftime('%s','now') AS INTEGER) * 1000
        - (SELECT COALESCE(MAX(COALESCE(created_at, 0)), 0) FROM mock_rule)
        + COALESCE(r.created_at, 0)
FROM mock_rule r;

CREATE TABLE mock_response_variant_new (
    id TEXT PRIMARY KEY,
    rule_id TEXT NOT NULL REFERENCES mock_rule_new(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    response_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

INSERT INTO mock_response_variant_new (id, rule_id, name, position, response_json, updated_at_ms)
SELECT
    v.id,
    v.rule_id,
    v.name,
    v.position,
    json_object(
        'kind', CASE WHEN v.kind = 'script' THEN 'script' ELSE 'static' END,
        'status', 200,
        'headers', json('[]'),
        'contentType', NULL,
        'charset', 'utf-8',
        'bodyEncoding', 'text',
        'body', COALESCE(v.content, '')
    ),
    CAST(strftime('%s','now') AS INTEGER) * 1000
FROM mock_response_variant v;

DROP TABLE mock_response_variant;
DROP TABLE mock_rule;
ALTER TABLE mock_rule_new RENAME TO mock_rule;
ALTER TABLE mock_response_variant_new RENAME TO mock_response_variant;
CREATE INDEX idx_mock_rule_service_scenario ON mock_rule(service_id, scenario_id, enabled);
CREATE INDEX idx_mock_rule_priority ON mock_rule(service_id, scenario_id, priority DESC, created_at_ms ASC, id ASC);
CREATE INDEX idx_mock_response_variant_rule_id ON mock_response_variant(rule_id, position);
