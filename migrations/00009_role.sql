-- 00009: per-user role ('user' default, 'admin' unlocks /admin).
-- SQLite cannot drop a column without a table rebuild, so down is a
-- no-op (fresh installs never see this migration revert).
ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'user';
