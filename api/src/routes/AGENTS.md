# HTTP routes

This boundary owns endpoint registration, per-method access checks, and the JSON contract.

## Structure

Route modules export `router(...)` from their feature file; colocated wire types
live in `<feature>/dto.rs` where the feature has split them out.

## Where to look

| Work | Start here |
| --- | --- |
| Find a URL or register a router | [mounts in lib.rs](../lib.rs), [module registry](../routes.rs), then the feature router |
| Session requirements and identity extractors | [auth.rs](auth.rs) |
| Resource authorization and assignment endpoints | [permissions.rs](permissions.rs), [typed guards](../middleware/permissions.rs), [permission notes](../models/permissions/NOTES.md) |
| Live versus draft Conversation access | [conversations.rs](conversations.rs), [preview_access.rs](preview_access.rs) |
| Conversation- and Event-scoped Workflow endpoints | [workflows.rs](workflows.rs), [workflow_steps.rs](workflow_steps.rs) |
| Translation endpoint and locale extraction | [translations.rs](translations.rs) |

## Wire and access checks

- Change the `ApiRouter` method builder and handler together. Review the `*_with`
  operation ID and response schema as part of the client contract, not just documentation.
- When both Workflow mounts expose an operation, preserve context-specific operation IDs.
  Reuse `SourcePathCtx` and `WorkflowPathCtx` to extract the shared path parameters.
- Check authorization for each method against the [permission notes](../models/permissions/NOTES.md).
  A JWT declaration in OpenAPI describes a requirement; it does not enforce it.
- Preserve the feature's wire casing and DTO omissions. For Workflow Steps, distinguish
  [ID-based, localized, and with-translations responses](workflow_steps/dto.rs).
- Reuse the existing limiter presets per the [rate-limit README](../middleware/README.md).
  A new limiter instance would have independent buckets.

## Verify

Filter colocated route tests from the repository root, for example
`cargo test -p comhairle_api --lib routes::workflow_steps`. For changes to shared
Workflow endpoints, cover the relevant Conversation and Event mounts.
