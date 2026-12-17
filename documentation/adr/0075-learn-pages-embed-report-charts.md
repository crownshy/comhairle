# ADR-0075: Learn pages embed report charts, and a launched Learn page makes them public

**Status:** proposed
**Date:** 2026-11-30
**Amends:** [ADR-0061](0061-public-report-data-is-served-only-for-section-blocks-the-published-report-embeds.md)

## Context

Facilitators want to show participants results from other steps while a conversation runs,
for example the Polis opinion groups on a Learn page before a HeyForm survey (#2036). The
report editor already stores charts as a `reportComponentEmbed` node in the shared rich text
editor, and Learn pages use that editor too.

The data is the problem. Under ADR-0061 the public report-data endpoints serve a section block
only when the published report embeds it. Reports are usually published after the
conversation ends, so a chart on a Learn page would 404 for the whole time anyone reads it.

## Decision

- **A launched Learn step that embeds a section block makes it public, like the published
  report does.** The gate serves a section block when either the published report or any Learn
  step in the same conversation embeds it. For Learn it reads the step's live `tool_config`
  pages, in every language, on each request.
- **Draft Learn content never makes anything public.** Before launch, Learn pages only exist as
  `preview_tool_config`, so the gate ignores them. In preview, the participant page loads charts
  from the facilitator-only preview endpoints instead.
- **The editor offers every report-capable step in the conversation, wherever it sits.** A page
  can show results from an earlier step, or introduce a later one with what others have said so
  far. The facilitator decides whether showing results before someone takes part would sway them.
  Before launch it reads each step's draft tool, so pages can be set up early.
- **The embed dialog says where the results go.** On a Learn page it says they become public to
  participants once the conversation is live, and that removing the embed makes them private
  again unless the report also shows them.
- **The Learn sync leaves charts out.** The PDF built for the learning assistant (ADR-0014)
  already skips nodes it can't draw, and a chart has no text worth indexing.

## Consequences

- Anyone with a chart's endpoint URL can read its totals while the conversation is live, not
  only after the report is published. The data is the same anonymised, moderated set ADR-0061
  allows, so the risk is about timing, not content.
- Each public report-data request now also lists the conversation's workflows and steps. The
  per-step caches absorb this, as they do the report lookup.
- Guests who unlock preview with the preview password can't load preview data, since those
  endpoints need edit access. They see "not available" where a chart sits before launch.
- A step's Configure page lists the section blocks the report makes public, but not the ones a
  Learn page does yet.
