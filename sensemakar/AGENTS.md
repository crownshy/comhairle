# Sensemakar

Sensemakar separates reusable model operations from the CLI, standalone HTTP
service, and Redis workers that call them.

## Structure

| Task | Start here |
| --- | --- |
| Change model behavior | [Core operations](sensemakar_core/src/lib.rs), [core guidance](sensemakar_core/AGENTS.md) |
| Change shared input or output types | [`sensemakar_types/src/lib.rs`](sensemakar_types/src/lib.rs) and its task modules |
| Reproduce with local JSON or CSV | [CLI usage](sensemakar_cli/README.md), [command dispatcher](sensemakar_cli/src/main.rs) |
| Change the standalone HTTP contract | [API README](sensemakar_api/README.md), [routes](sensemakar_api/src/routes.rs), [startup](sensemakar_api/src/main.rs) |
| Change a background job | [Job payloads](sensemakar_jobs/src/lib.rs), [worker handlers](sensemakar_workers/src/main.rs) |
| Compare model outputs against a rubric | [Eval guidance](sensemakar_evals/AGENTS.md) |

## Local contracts

- The Cargo package name for `sensemakar_core` is `sensemakar`.
  [The main API manifest](../api/Cargo.toml) uses it as a path dependency; the
  standalone HTTP service is not the main API's only way to call the core.
- The CLI owns file loading and statement/WikiPoll format selection. The
  standalone API accepts JSON and has different request types for Polis
  reports and general statement tasks. Do not add CLI file handling to an HTTP
  request or assume the same fixture fits both surfaces.
- Job structs cross the producer/worker boundary. For the main API's WikiPoll
  summary, start with its [worker service](../api/src/worker_service.rs): it
  queues and handles the shared payload in its own Redis namespace. Do not
  assume it dispatches to the standalone worker. Standalone worker startup
  requires `SENSEMAKAR_REDIS_URL`.

## Commands

Run from the repository root:

```sh
cargo run -p sensemakar_cli -- --help
cargo run -p sensemakar_api
```

Use the CLI for a single local input. For HTTP testing, the standalone service
defaults to port `8089` and reads `SENSEMAKAR_OLLAMA_*` at startup.
