# API runtime

This API owns server startup, service wiring, and the HTTP/OpenAPI contract.
Use the [route guide](routes/AGENTS.md) for endpoints and the [model guide](models/AGENTS.md) for persistence.

## Structure

| Work | Start here |
| --- | --- |
| Server startup, service construction, and local port | [main.rs](main.rs) |
| Router assembly, middleware order, and shared state | [lib.rs](lib.rs) |
| Environment keys and optional service configuration | [config.rs](config.rs) |
| Schema startup and SQL migrations | [db.rs](db.rs), [migrations](../migrations/) |
| Tool setup, launch, export/import, and route dispatch | [tools.rs](tools.rs), then the implementation under [tools](tools/) |
| Background jobs and persisted job status | [worker_service.rs](worker_service.rs), [worker handlers](worker_service/), [job model](models/job.rs) |
| WebSocket registration and handlers | [websockets/setup.rs](websockets/setup.rs), [websockets/handlers](websockets/handlers/) |
| Email templates and their inputs | [build.rs](../build.rs), [email_templates](email_templates/), [email_template_config.rs](models/email_template_config.rs) |

## Local workflow

Run these from the repository root:

| Command | Use |
| --- | --- |
| `just pg` | Start local PostGIS on port 5434. See the [justfile](../../justfile) for the connection settings. |
| `cargo run -p comhairle_api` | Start the API on port 3000 with the loaded configuration and a reachable PostGIS database. Startup applies migrations. |
| `cargo test -p comhairle_api --lib <filter>` | Run focused crate tests. For SQLx tests, set `DATABASE_URL` to a development PostGIS instance with a role that can create test databases. |
| `just generate-api-spec` | Write `open-api-spec.json` using [api_spec_gen](../../api_spec_gen/src/main.rs), without starting the API or connecting to a database. |
| `just generate-api-client` | Regenerate the spec and build the frontend client after changing a documented API contract. |

See the [API CI jobs](../../.github/workflows/tests.yml) for test services and environment settings.
Colocated database tests share `#[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]`;
use [test_state and UserSession](test_helpers.rs) to build an in-process app with mock services.

## Avoid

- Do not make every optional integration mandatory at startup. Follow the existing `ComhairleState` accessors for operations that require a service.
- Do not make an imported tool share the original tool's remote resources. Check `ToolExIm` and `ToolImpl` in [tools.rs](tools.rs): export reads portable content, while import recreates resources. Some tools do not support export/import.
- Do not send public Report readers to Insights handlers. Start with the [public Report data gate](tools/public_report_data.rs), [anonymous response types](tools/public_report_data/anonymous.rs), and the [public Report ADR](../../documentation/adr/0061-public-report-data-is-served-only-for-section-blocks-the-published-report-embeds.md).
