# Adaptors

Change upstream request and response contracts here; start in the API when changing
how an adaptor participates in a Comhairle workflow.

## Where to look

| Task | Start here |
| --- | --- |
| RAGFlow auth, request transport, or error decoding | [`ragflow/src/client.rs`](ragflow/src/client.rs) |
| RAGFlow Knowledge Base datasets and documents | [`dataset.rs`](ragflow/src/dataset.rs), [`document.rs`](ragflow/src/document.rs) |
| RAGFlow chat or agent sessions | [`chat/session.rs`](ragflow/src/chat/session.rs), [`agent/session.rs`](ragflow/src/agent/session.rs) |
| How Comhairle uses RAGFlow | [`api/src/bot_service/ragflow_bot.rs`](../api/src/bot_service/ragflow_bot.rs) |
| HeyForm GraphQL operations, wire types, and session state | [`queries.rs`](heyform-rust-sdk/src/queries.rs), [`types.rs`](heyform-rust-sdk/src/types.rs), [`client.rs`](heyform-rust-sdk/src/client.rs) |
| HeyForm Step behavior or response harvesting | [HeyForm tool](../api/src/tools/heyform.rs), [harvesting](../api/src/sensemaking/harvest.rs) |
| Live Polis integration versus data export | [API Polis tool](../api/src/tools/polis.rs), [Polis export binary](polis/src/main.rs) |

## Local contracts

- RAGFlow JSON requests go through `RagflowClient`. HTTP success alone is not
  success: the JSON envelope must also contain `code: 0`. For streaming changes,
  follow the separate session implementations and their `wiremock` tests.
- HeyForm login and signup depend on the client's cookie jar and browser ID.
  Use the same client for authenticated requests that rely on those cookies.
- The `polis/` binary exports poll data to local files. It is not the API's
  Polis client or a root workspace member. For live moderation behavior, start
  with the [statement sync contract](../documentation/polis-statement-sync-and-moderation.md).

## Checks

From the repository root:

```sh
cargo test -p ragflow
cargo test -p heyform-sdk
```

The [HeyForm signup and login tests](heyform-rust-sdk/tests/integration_tests.rs)
are ignored by default because they need a real service. Do not treat a default
test run as evidence that live authentication works.
