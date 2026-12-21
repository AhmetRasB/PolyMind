-- pm-relay schema v1. Public keys and hashes only: no chat content, no provider keys,
-- no private keys, no GitHub tokens, no passwords, no raw session tokens.

CREATE TABLE accounts (
  id                TEXT PRIMARY KEY,
  email             TEXT UNIQUE,
  github_id         INTEGER UNIQUE,
  created_at        INTEGER NOT NULL,
  terms_version     TEXT,
  terms_accepted_at INTEGER,
  suspended         INTEGER NOT NULL DEFAULT 0,
  last_seen_at      INTEGER
);

CREATE TABLE terms_acceptances (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  version     TEXT NOT NULL,
  accepted_at INTEGER NOT NULL
);
CREATE INDEX idx_terms_account ON terms_acceptances(account_id);

CREATE TABLE devices (
  id          TEXT PRIMARY KEY,
  account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  kind        TEXT NOT NULL CHECK (kind IN ('desktop', 'phone')),
  ed25519_pub BLOB NOT NULL,
  x25519_pub  BLOB NOT NULL,
  created_at  INTEGER NOT NULL,
  last_seen   INTEGER,
  revoked_at  INTEGER,
  UNIQUE (account_id, ed25519_pub)
);
CREATE INDEX idx_devices_account ON devices(account_id);

-- One family per sign-in; refresh rotation stays inside the family, reuse revokes it.
CREATE TABLE session_families (
  id          TEXT PRIMARY KEY,
  account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  created_at  INTEGER NOT NULL,
  revoked_at  INTEGER
);

-- Tokens are stored as SHA-256 hex only.
CREATE TABLE access_tokens (
  hash       TEXT PRIMARY KEY,
  family_id  TEXT NOT NULL REFERENCES session_families(id) ON DELETE CASCADE,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL
);
CREATE INDEX idx_access_family ON access_tokens(family_id);

CREATE TABLE refresh_tokens (
  hash       TEXT PRIMARY KEY,
  family_id  TEXT NOT NULL REFERENCES session_families(id) ON DELETE CASCADE,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL,
  used_at    INTEGER
);
CREATE INDEX idx_refresh_family ON refresh_tokens(family_id);

-- Pending sign-ins (GitHub device flow and email codes). Short lived; the janitor purges them.
CREATE TABLE auth_requests (
  id            TEXT PRIMARY KEY,
  kind          TEXT NOT NULL CHECK (kind IN ('github', 'email')),
  status        TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'consumed', 'failed')),
  terms_version TEXT,
  email         TEXT,
  code_hash     TEXT,
  link_hash     TEXT,
  attempts      INTEGER NOT NULL DEFAULT 0,
  device_code   TEXT,
  interval_secs INTEGER NOT NULL DEFAULT 5,
  last_poll_at  INTEGER NOT NULL DEFAULT 0,
  account_id    TEXT,
  fail_code     TEXT,
  created_at    INTEGER NOT NULL,
  expires_at    INTEGER NOT NULL
);
CREATE INDEX idx_auth_link ON auth_requests(link_hash);

CREATE TABLE offers (
  pair_id         TEXT PRIMARY KEY,
  account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  desktop_id      TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  psk_hash        BLOB NOT NULL,
  short_code_hash TEXT UNIQUE,
  created_at      INTEGER NOT NULL,
  expires_at      INTEGER NOT NULL,
  failed_opens    INTEGER NOT NULL DEFAULT 0,
  lookups         INTEGER NOT NULL DEFAULT 0,
  consumed_at     INTEGER,
  destroyed_at    INTEGER
);
CREATE INDEX idx_offers_account ON offers(account_id, created_at);

-- Stub for phase 2 (Web Push / APNs). Nothing writes here yet.
CREATE TABLE push_tokens (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  device_id  TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  kind       TEXT NOT NULL,
  token      BLOB NOT NULL,
  created_at INTEGER NOT NULL
);

-- 90 days; ip is kept 7 days and then truncated (/24 for IPv4, /48 for IPv6) by the janitor.
CREATE TABLE security_events (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id   TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  kind         TEXT NOT NULL,
  detail       TEXT,
  ip           TEXT,
  ip_truncated INTEGER NOT NULL DEFAULT 0,
  created_at   INTEGER NOT NULL
);
CREATE INDEX idx_events_account ON security_events(account_id, created_at);
CREATE INDEX idx_events_created ON security_events(created_at);

-- Addresses the SMTP server refused (5xx on RCPT): hash only, blocked for 30 days.
CREATE TABLE email_blocklist (
  address_hash  TEXT PRIMARY KEY,
  blocked_until INTEGER NOT NULL
);
