-- 011：事件、设置、Nacos、Profile/KeyRef 与密钥存储
CREATE TABLE request_event (
    id TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL DEFAULT 1,
    request_id TEXT NOT NULL,
    direction TEXT NOT NULL DEFAULT 'inbound',
    service_id TEXT NOT NULL,
    service_name TEXT NOT NULL,
    profile_id TEXT,
    scenario_id TEXT,
    scenario_name TEXT,
    matched_rule_id TEXT,
    matched_rule_name TEXT,
    matched_variant_id TEXT,
    match_reason TEXT,
    unmatched_reason TEXT,
    mode TEXT,
    is_mock INTEGER NOT NULL DEFAULT 0,
    forwarded INTEGER NOT NULL DEFAULT 0,
    method TEXT NOT NULL,
    url TEXT NOT NULL,
    path TEXT NOT NULL,
    query TEXT NOT NULL DEFAULT '',
    request_headers_json TEXT NOT NULL DEFAULT '[]',
    request_body TEXT,
    request_body_encoding TEXT NOT NULL DEFAULT 'text',
    request_body_charset TEXT,
    request_body_truncated INTEGER NOT NULL DEFAULT 0,
    request_body_omitted INTEGER NOT NULL DEFAULT 0,
    response_status INTEGER,
    response_headers_json TEXT NOT NULL DEFAULT '[]',
    response_body TEXT,
    response_body_encoding TEXT NOT NULL DEFAULT 'text',
    response_body_charset TEXT,
    response_body_truncated INTEGER NOT NULL DEFAULT 0,
    response_body_omitted INTEGER NOT NULL DEFAULT 0,
    response_source TEXT,
    upstream_address TEXT,
    upstream_status INTEGER,
    upstream_duration_ms INTEGER,
    upstream_error TEXT,
    total_duration_ms INTEGER NOT NULL DEFAULT 0,
    fault_type TEXT,
    error_code TEXT,
    error_message TEXT,
    is_recording INTEGER NOT NULL DEFAULT 0,
    redacted INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL,
    completed_at_ms INTEGER NOT NULL
);
CREATE INDEX idx_request_event_service_time ON request_event(service_id, created_at_ms DESC, id DESC);
CREATE INDEX idx_request_event_rule ON request_event(matched_rule_id);
CREATE INDEX idx_request_event_time ON request_event(created_at_ms DESC, id DESC);
CREATE INDEX idx_request_event_recording ON request_event(is_recording, created_at_ms DESC);

CREATE TABLE app_setting (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE nacos_connection (
    id TEXT PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    server_addr TEXT NOT NULL,
    namespace TEXT NOT NULL DEFAULT 'public',
    group_name TEXT NOT NULL DEFAULT 'DEFAULT_GROUP',
    environment TEXT NOT NULL DEFAULT 'unknown',
    auth_mode TEXT NOT NULL DEFAULT 'none' CHECK (auth_mode IN ('none','username_password','access_token')),
    username TEXT,
    password_secret_ref TEXT,
    password_env TEXT,
    access_token_secret_ref TEXT,
    access_token_env TEXT,
    tls_verify INTEGER NOT NULL DEFAULT 1,
    timeout_ms INTEGER NOT NULL DEFAULT 3000,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE bank_profile (
    id TEXT PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    description TEXT,
    default_charset TEXT NOT NULL DEFAULT 'utf-8',
    callbacks_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE key_ref (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES bank_profile(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    key_type TEXT NOT NULL CHECK (key_type IN ('pem_private_key','pem_public_key','pkcs12','symmetric_key','raw_secret')),
    algorithm_hint TEXT,
    secret_ref TEXT NOT NULL,
    fingerprint TEXT,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(profile_id, name)
);

CREATE TABLE secret_blob (
    secret_ref TEXT PRIMARY KEY,
    value BLOB NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE callback_execution (
    id TEXT PRIMARY KEY,
    template_id TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    service_id TEXT,
    status TEXT NOT NULL,
    response_status INTEGER,
    error TEXT,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL
);
