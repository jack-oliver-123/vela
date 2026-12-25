CREATE TABLE IF NOT EXISTS providers (
  id                  TEXT PRIMARY KEY,
  name                TEXT NOT NULL,
  base_url            TEXT NOT NULL,
  wire_api            TEXT NOT NULL CHECK (wire_api IN ('openai_chat','openai_responses','anthropic_messages')),
  preset              TEXT,
  api_key_configured  INTEGER NOT NULL DEFAULT 0,
  auth_header         TEXT,
  extra_headers_json  TEXT NOT NULL DEFAULT '{}',
  extra_query_json    TEXT NOT NULL DEFAULT '{}',
  extra_body_json     TEXT NOT NULL DEFAULT '{}',
  send_reasoning      INTEGER NOT NULL DEFAULT 0,
  models_json         TEXT NOT NULL DEFAULT '[]',
  status              TEXT NOT NULL DEFAULT 'untested' CHECK (status IN ('untested','verified','failed')),
  reason              TEXT NOT NULL DEFAULT '',
  updated_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS kernel_items (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  seq                 INTEGER NOT NULL,
  provider_id         TEXT,
  model_id            TEXT,
  wire_api            TEXT,
  payload_json        TEXT NOT NULL,
  created_at          INTEGER NOT NULL,
  UNIQUE(task_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_kernel_items_task_seq ON kernel_items(task_id, seq);

CREATE TABLE IF NOT EXISTS app_settings (
  key                 TEXT PRIMARY KEY,
  value               TEXT NOT NULL
);
