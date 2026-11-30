# ADR-0061: Public report data is served only for section blocks the published report embeds

**Status:** proposed
**Date:** 2026-10-28
**Amends:** [ADR-0012](0012-report-component-embeds-store-reference-plus-frozen-html.md)
(live embeds now fetch from dedicated public endpoints, not the Insights endpoints)
**Amended by:** [ADR-0075](0075-learn-pages-embed-report-charts.md) (a launched Learn page
that embeds a section block also makes it public)

## Context

ADR-0012 made report embeds live: the published report mounts the real component and it
fetches its own data in the reader's browser. For Polis that works because
`PolisGetReportData` has no auth. #995 asks for embeds from the other tools (HeyForm,
Prioritization, Thinking Space), and their Insights endpoints are either admin-only or, in
HeyForm's case, open when they shouldn't be (#1251).

Reusing the Insights endpoints for public readers would mean opening up endpoints built to
show admins everything. An audit of `PolisGetReportData` (#1253) found what that leads to: no
check that anyone meant the data to be public, per-participant pids and PCA positions that no
component reads, and representative comments that may carry unmoderated text.

The public endpoints answer anyone who calls them, not only the report page. So we need a
rule for when a step's data is public that facilitators can see and predict. Facilitators
running the same kind of step don't always want the same results shared: one may publish a
Thinking Space summary, another may have told participants it stays with the organisers.

## Decision

- **Embedding a section block in the published report is what makes it public.** Each public
  endpoint serves a step's section block only when the conversation's report is published
  (`report.is_public`) and its summary or body, in any language, embeds that section block for
  that step. Everything else returns 404, the same as a missing step. Removing the embed or
  unpublishing the report turns the data off again. There is no separate toggle.
- **The report text is the record.** The gate reads the embeds out of the stored report
  documents on each request (`tools::public_report_data::embeds`), so it can't drift from what
  readers see. The per-step caches absorb the extra query.
- **Facilitators are told where they act.** The report editor's top bar and Add a chart dialog
  say what publishing shares (ADR-0066), the embed dialog asks "Make these results public?" before a section block's
  first embed, and the step's Configure page lists which of its section blocks are public in
  the report, with a link to edit them.
- **Public report data only comes from dedicated report-data endpoints.** The Insights
  endpoints stay admin-only and are never called by a public surface.
- **One endpoint per section block, to start.** Each embeddable section block gets its own
  endpoint that returns only the fields it draws. What goes public is then easy to review one
  section block at a time, and each response caches on its own. If the count gets out of
  hand, or several section blocks keep fetching the same thing, we revisit and merge them.
- **Anonymised and moderated by construction.** Every public endpoint goes through
  `serve_public_report_data`, which only returns types declared with the `public_report_data!`
  macro. A field that isn't one of the approved building blocks (`Count`, `Share`,
  `ModeratedText`, booleans, fixed labels, and lists or options of them) fails to compile, so
  ids, pids, emails and raw strings can't reach a public response. Polis and HeyForm added:
  `StatementId` and `OpinionGroupId` (Polis's own numbering for statements and groups, which
  says nothing about who wrote or joined them), `FacilitatorText` (themes, survey questions
  and choice labels, which facilitators write) and `ScalePoint` (a point on a rating scale).
  Themes added `GeneratedText` (what the sensemaker wrote from many contributions at a
  facilitator's request, such as a theme's description or an opinion group's summary, or what
  a facilitator wrote in its place). The sensemaker reads every Polis statement, including
  ones moderation rejected, so its text can paraphrase or quote one. We accept that because a
  facilitator asks for the text and can read it in Insights before embedding it; a reviewer
  should weigh that when approving `GeneratedText`. Prioritization added `Score` (an aggregate
  number that isn't a count, such as a summed rating or a scale bucket's edge), which is only
  ever built from at least three answers. Participant text can only go out as `ModeratedText`,
  which is built from accepted content only. Adding a building block needs a reviewer to
  agree it can't identify a person. A future moderation report is the one expected
  exception, and it gets its own ADR.
- **Themes are served per tool from the shared loader.** `public_report_data::themes` reads a
  step's latest theme collection for one origin tool. It doesn't filter by moderation, so each
  tool must match a theme's contributions against its own public data. Polis joins them to the
  accepted-only report, so a theme only shows statements the report already serves, with
  their vote bars. Prioritization and Thinking Space serve only each theme's title,
  description and contribution count: their contributions are written answers and shared
  summaries, which are shared with the organisers, not with readers.
- **Only aggregates leave Prioritization.** It serves counts per Likert choice and per scale
  bucket, the summed alignment ranking, and the proposal and section text facilitators
  wrote. Free-text answers and the per-reviewer scatter plot stay on the Insights page.
- **A score or breakdown needs three answers.** With fewer, a reader who knows who reviewed
  a proposal can work out each person's answers. Prioritization serves the answer count but
  withholds a question's breakdown when fewer than three people answered it, and leaves a
  proposal unranked when fewer than three answered the alignment question. The ranking
  lists those proposals last, without a score.
- **Only aggregates leave Thinking Space.** It serves how many people shared a summary,
  follow-ups per opening question, follow-ups per participant once three people have shared,
  and themes. A participant's summary and answers never leave, since the consent they give
  covers the organisers only. An opening question's text comes from the step config, not the
  answer rows, because the stored question is whatever the participant's request sent.
- **A step's stored context is cached for a minute.** Theme tags, the sensemaker summary and
  the theme collection are read once per step and kept for 60 seconds, shared by every section
  block, so a regenerated summary can take up to a minute to reach the report. Polis votes
  stay on the client's own report cache. Prioritization caches its proposals, reviews and
  themes the same way, per language, so a new review can also take up to a minute.
- **Some section blocks are embedded once per item.** A HeyForm question is one section
  block, `heyform-question`, with the question id stored on the embed as `config.item`, and a
  Prioritization proposal is `prioritization-proposal` with the proposal id. The gate matches
  the item too, so embedding one question doesn't publish the rest of the form. The
  Prioritization ranking is a separate block and lists every proposal's title and score.
- **Facilitators preview the same data.** Each tool's public endpoints have preview twins that
  skip the published and embedded checks but need permission to update the conversation
  (for an event step, the event's conversation). They run the same builders and return the same types, so the report editor, the add-chart
  dialog and the report preview show what readers will get before the report is published.
- **Frontend registry.** `lib/reports/embeds.ts` lists each tool's section blocks (metadata
  only) and `lib/reports/ReportEmbedLive.svelte` maps a tool to the component that loads and
  renders them. A tool PR adds one entry to each.

## Consequences

- Each tool's embeds ship as their own PR with their endpoints: Polis #1253, HeyForm #1259,
  Prioritization #1260, Thinking Space #1261. Each declares its responses with
  `public_report_data!`, calls `serve_public_report_data` with its section block type, and
  calls `serve_report_preview_data` for the preview twin.
- The Polis embeds read `/tools/polis/public_report/` and `/tools/polis/report_preview/`
  (#1253), accepted statements only, whatever `strict_moderation` says. Divisiveness goes out
  as a share of the most divisive statement's, since the continuum only needs it relative. The
  room display still reads `PolisGetReportData` (#1254). Locking that down to admins (#1255)
  waits on the display moving.
- Types stop identifiers and unmoderated text, but they can't stop small numbers from pointing
  at a person. Prioritization and Thinking Space apply the three-answer minimum. HeyForm
  question counts and Polis opinion group sizes don't yet, and should adopt it.
- Without a step's alignment question the ranking block comes back empty, and the report
  says the proposals can't be ranked, rather than showing the embed as unavailable.
- A published report's embed shows "unavailable" only when its step or data is gone, not
  because a separate switch is off.
- More endpoints to maintain, each small. Several section blocks from one step can repeat an
  upstream fetch; the per-step cache from #1243 absorbs that for Polis.

## Considered options

- **A per-step opt-in flag** (`workflow_step.report_data_public`), switched on from the step's
  settings or the embed dialog. It let a facilitator publish one step's results and not
  another's, but it added a second "is this public?" decision next to the report, in a place
  facilitators don't think about reporting. An embed with the flag off showed "unavailable" on
  the published report with no hint why. Dropped before merge.
- **Publishing the report makes every step public.** One switch and nothing to explain, but a
  report that only shows a Polis chart would still serve the Thinking Space totals to anyone
  who called the endpoint. Dropped because what goes public should match what the report
  shows.
- **Record the embeds in a table when the report is saved.** Cheaper lookups, but the report
  text saves through the generic translations endpoint, so the hook would sit in shared
  translation code and could drift if a save path skipped it.
