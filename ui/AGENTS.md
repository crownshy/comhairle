# UI workspace

This scope owns package selection, workspace dependencies, and the generated API client.

## Where to look

| Task                                                            | Start here                                                                                               |
| --------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| Change workspace membership or dependency build permissions     | [pnpm-workspace.yaml](pnpm-workspace.yaml)                                                               |
| Find a workspace script                                         | [package.json](package.json)                                                                             |
| Work on the web app                                             | [packages/comhairle/AGENTS.md](packages/comhairle/AGENTS.md)                                             |
| Change an API endpoint or DTO consumed by the app               | [Repository generation recipes](../justfile) and the [client manifest](packages/api-client/package.json) |
| Change generated client structure                               | [Generator template](packages/api-client/src/template.hbs)                                               |
| Trace browser refresh or server cookie forwarding in the client | [Client wrapper](packages/api-client/src/client.ts)                                                      |

## Workspace commands

- `pnpm install` from `ui/` installs both packages. Workspace `prepare` invokes the
  [hook installer](scripts/install-hooks.mjs), which hands off to the repository's Git hooks.
- `pnpm comhairle` from `ui/` starts the app through the workspace filter.
- `pnpm client` from `ui/` regenerates the client from an existing root `open-api-spec.json`.
- `just generate-api-client` from the repository root generates that ignored spec first,
  installs workspace dependencies, and regenerates the client. Use it for a changed API
  contract rather than editing generated types to match a UI expectation.

## API client boundary

- `@crownshy/api-client/api` resolves to generated `src/api.ts`; `/client` resolves to the
  hand-written wrapper. The app links the workspace package, not the published registry version.
- The client package's `build` regenerates source. It does not compile `dist`; the two
  explicit subpath exports used by the app point at source, not the old `dist` entry points.
- Keep session transport changes in the wrapper, not the generated file. Browser callers
  share one in-flight refresh to avoid concurrent use of the same refresh token; server
  callers supply request cookies to a separate client.
