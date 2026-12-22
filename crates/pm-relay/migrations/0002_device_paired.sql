-- pm-relay schema v2: a phone counts against the account's phone limit only once a desktop approved it.
-- `paired_at` is set by the desktop (POST /v1/devices/{id}/paired). Phones that enrolled but never paired are
-- removed after a short time (enrolment and the janitor), so an abandoned sign-in cannot use up the limit.
-- Additive: the previous release ignores the column. Devices that exist already are treated as paired.
ALTER TABLE devices ADD COLUMN paired_at INTEGER;
UPDATE devices SET paired_at = created_at;
