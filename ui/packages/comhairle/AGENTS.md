# Comhairle app package

This scope owns the app runtime, localization inputs, and frontend tool configuration.

## Structure

- [src/](src/AGENTS.md): app source, with its own route and integration map.
- [e2e/](e2e/AGENTS.md): browser tests against a running API and built app.
- [messages/](messages/): source message dictionaries; [project.inlang](project.inlang/settings.json)
  sets `en` as the source language and lists the supported locales.
- [static/](static/): files served as static assets.
- [.storybook/](.storybook/main.ts): story discovery and build configuration.
- [scripts/](scripts/): package-specific maintenance scripts; see the
  [manifest](package.json) for their entry points.

## Where to look

| Task                                               | Start here                                                                                              |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| Trace local API or WebSocket traffic               | [vite.config.ts](vite.config.ts)                                                                        |
| Change the deployment adapter or frame source list | [svelte.config.js](svelte.config.js); also inspect [the server header hook](src/hooks.server.ts)        |
| Change a visible string                            | [English messages](messages/en.json) and the relevant locale dictionaries                               |
| Debug a component test that calls `mount`          | [Unit test setup](README.md#unit-tests) and the test-mode `browser` condition in [Vite](vite.config.ts) |
| Preview an isolated component                      | [Storybook config](.storybook/main.ts); stories are colocated under `src/`                              |

## Runtime and build gotchas

- Run package commands here: `pnpm dev` for development, `pnpm build` then `pnpm preview`
  for the built app, or `pnpm storybook` for colocated stories.
- The development proxy sends both `/api` and `/api/ws` to the API on port 3000 and strips
  `/api`; the WebSocket route has its own proxy entry.
- Edit message JSON rather than generated `src/lib/paraglide` files. Vite regenerates the output
  from the Inlang project.
- Put `// @vitest-environment jsdom` on component tests that use `mount`. Do not turn on Vite's
  test-only `browser` condition for ordinary SSR to make mounting work.
