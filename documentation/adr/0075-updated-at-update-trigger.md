# ADR-0075: updated_at is maintained by a database trigger

**Status:** proposed
**Date:** 2026-12-09

## Context

Most tables have an `updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()` column, but nothing kept
it current. Postgres has no `ON UPDATE CURRENT_TIMESTAMP`, so the column only moved when a
query set it by hand. A handful of models did (`proposal_response`, `region`, `event`,
`polis_statement_aux`, `user_profile`, `conversation_preview_password`) and the rest did
not, so for most tables `updated_at` was really the creation time.

## Decision

**1. A `BEFORE UPDATE` trigger sets `updated_at`.** The `set_updated_at()` trigger function
assigns `NEW.updated_at = NOW()`. Because it runs before the write, `RETURNING` sees the new
value and no Rust changes are needed.

**2. No-op updates do not move the timestamp.** The trigger is guarded with
`WHEN (OLD.* IS DISTINCT FROM NEW.*)`, so an update that writes identical values (such as a
duplicate write let through by the sealed gate) leaves `updated_at` alone.

**3. An event trigger keeps the trigger in sync with the schema.** A `ddl_command_end`
event trigger on `CREATE TABLE` and `ALTER TABLE` attaches `set_updated_at` to any table
that has an `updated_at` column, and removes it if the column is dropped. New migrations
need nothing extra. `attach_updated_at_trigger(tbl regclass)` remains for manual use.

## Consequences

- `updated_at` is accurate for every update path, including ones added later, without
  application code setting it.
- Existing manual `updated_at = NOW()` / `Utc::now()` assignments are redundant. The trigger
  overwrites them. They can be removed when those files are next touched.
- The value is overwritten unconditionally, so application code cannot set `updated_at` to a
  specific value through an `UPDATE`.
- `NOW()` is the transaction start time, so rows updated in the same transaction share a
  timestamp.
- Rows that existed before this migration still carry their creation time until they are
  next updated. Activity data from before the migration is not reliable.
- Creating event triggers requires a superuser on Postgres 15, so the migration role in
  every environment must have that privilege.
- The behaviour is implicit: a reader of a new migration will not see the trigger being
  attached. This ADR and the event trigger's name are the pointers.
