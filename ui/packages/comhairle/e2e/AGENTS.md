# Browser tests

This scope covers executable Playwright specs and their shared fixtures and navigation helpers.

## Where to look

| Task                                                      | Start here                                                  |
| --------------------------------------------------------- | ----------------------------------------------------------- |
| Set up the API, seeded admin, and credentials             | [Running the tests](README.md#running-them)                 |
| Add a spec or choose readiness assertions                 | [Writing a test](README.md#writing-a-test)                  |
| Extend fixture setup and shared cleanup                   | [utils/testing.ts](utils/testing.ts)                        |
| Get to an admin conversation or tab                       | [Conversation navigation](utils/navigation/Conversation.ts) |
| Fill and restore a richer form field                      | [Field helpers](utils/components/)                          |
| Turn a participant scenario into a runnable spec          | [Participant scenario notes](specs/README.md)               |
| Change worker count, browser projects, or preview startup | [Playwright config](../playwright.config.ts)                |

## Highest-risk shortcuts

- Import `test` from `./utils/testing` in an `e2e/` spec. It opens the app and runs
  registered `cleanup` callbacks in reverse order. Preserve cleanup when testing mutations
  against the shared database.
- Use `Conversation.open` for setup and `Conversation.openLaunched` for post-launch
  surfaces. Do not launch the shared setup conversation: launch locks its setup.
- `.feature` files in `specs/` are planning checklists, not executable tests.
- The non-CI runner reuses an existing preview on port 4173. Rebuild after changing app
  code if you reuse that server. Do not run Vitest alongside Playwright: both regenerate
  the same Paraglide output.

## Focused runs

From `ui/packages/comhairle`, use
`pnpm exec playwright test e2e/admin.conversation.design.test.ts --project=chromium --repeat-each=3`
for a focused repeat run. On failure, start with the accessibility tree in the test's
`test-results` error context before changing locators.
