-- V2: display name for users (empty = fall back to email in the UI).
ALTER TABLE users ADD COLUMN name TEXT NOT NULL DEFAULT '';
