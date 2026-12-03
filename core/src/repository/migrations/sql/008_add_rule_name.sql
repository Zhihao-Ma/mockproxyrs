-- 规则名称：仅作展示标签，不参与匹配。NULL 表示未命名（前端展示时回退到 url_pattern）；存量规则全部为未命名。
ALTER TABLE mock_rule ADD COLUMN name TEXT;
