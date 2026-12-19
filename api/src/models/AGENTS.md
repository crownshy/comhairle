# API persistence

This boundary owns Postgres reads, writes, and the transactions that uphold API invariants.

## Where to look

| Work | Start here |
| --- | --- |
| Model registry, SQL error mapping, and nullable patches | [models.rs](../models.rs) |
| Filtered and ordered list queries | [pagination.rs](pagination.rs), then the feature model |
| Permission storage, group inheritance, and assignment writes | [permissions.rs](permissions.rs), [permission notes](permissions/NOTES.md) |
| Field ownership, batch localization, and primary-locale fallback | [translations.rs](translations.rs) |
| Step launch, ordering, and tool config | [workflow_step.rs](workflow_step.rs) |
| Versioned demographic questions, forms, and responses | [demographics.rs](demographics.rs), [step version resolution](demographics/steps.rs), [answer immutability ADR](../../../documentation/adr/0055-submitted-demographic-answers-never-change.md) |
| Changes to persisted schema and constraints | [migrations](../../migrations/) |

## Persistence conventions

- Start a query change from the model's existing SeaQuery identifiers and column
  projection. Use `SqlxResultExt::resolve_db_err` when the operation needs the shared
  not-found and constraint-conflict mapping.
- For a clearable update field, distinguish absent, `null`, and a value with
  `models::nullable`. Follow the [nullable update ADR](../../../documentation/adr/0074-partial-updates-can-set-nullable-columns-to-null.md)
  for `Partial` derive and deserialization details.
- For translatable fields, resolve the owning `TranslationScope` when creating text
  and use the batch helpers when reading it instead of fetching one ID at a time.
- Preserve Workflow Step order shifts and their deferred constraint inside the
  existing transaction. Updating only the target row does not resolve collisions.

## Verify

- Use [model test helpers](model_test_helpers.rs) for common app-backed setup. The
  default session attempts a System SuperAdmin grant, so build a separate actor
  for tests that need to isolate resource-level access.
- For permission changes, run `cargo test -p comhairle_api --lib permissions` from
  the repository root. The [permission notes](permissions/NOTES.md) list the
  authorization, versioning, and administrator continuity cases to preserve.
