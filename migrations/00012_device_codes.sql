-- 00012: OAuth2-style device authorization codes (RFC 8628 flow).
-- An agent/CLI calls device/start, shows the user a short code + link,
-- and polls device/token. The signed-in user approves on /device, which
-- mints an api_tokens row. pending_key holds the raw key only between
-- approval and the first successful poll; it is cleared on consume,
-- deny, and expiry (rows are purged hourly + on start poll).
CREATE TABLE device_codes (
  id INTEGER PRIMARY KEY,
  device_code_hash TEXT NOT NULL UNIQUE,
  user_code TEXT NOT NULL UNIQUE,
  client_name TEXT NOT NULL DEFAULT '',
  client_ip TEXT NOT NULL DEFAULT '',
  user_agent TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'pending',
  user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
  pending_key TEXT,
  last_polled_at INTEGER NOT NULL DEFAULT 0,
  expires_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_device_user_code ON device_codes(user_code);
CREATE INDEX IF NOT EXISTS idx_device_expires ON device_codes(expires_at);
