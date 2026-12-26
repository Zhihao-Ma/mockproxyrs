-- 009：重建 mock_service（service_key NOT NULL + UNIQUE），新增结构化配置与写版本
CREATE TABLE mock_service_new (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    listen_addr TEXT NOT NULL,
    target_url TEXT NOT NULL,
    service_key TEXT NOT NULL,
    profile_id TEXT,
    upstream_json TEXT NOT NULL DEFAULT '{"type":"none"}',
    tls_verify INTEGER NOT NULL DEFAULT 1,
    connect_timeout_ms INTEGER NOT NULL DEFAULT 5000,
    read_timeout_ms INTEGER NOT NULL DEFAULT 30000,
    nacos_register_json TEXT,
    redaction_json TEXT,
    revision INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

INSERT INTO mock_service_new (
    id, name, listen_addr, target_url, service_key, profile_id, upstream_json,
    tls_verify, connect_timeout_ms, read_timeout_ms, nacos_register_json,
    redaction_json, revision, created_at_ms, updated_at_ms
)
SELECT
    id, name, listen_addr, target_url,
    id,
    NULL,
    CASE WHEN target_url IS NULL OR trim(target_url) = '' THEN '{"type":"none"}'
         ELSE json_object('type','fixed','url',target_url) END,
    1, 5000, 30000, NULL, NULL, 0,
    CAST(strftime('%s','now') AS INTEGER) * 1000,
    CAST(strftime('%s','now') AS INTEGER) * 1000
FROM mock_service;

DROP TABLE mock_service;
ALTER TABLE mock_service_new RENAME TO mock_service;
CREATE UNIQUE INDEX uq_mock_service_service_key ON mock_service(service_key);
