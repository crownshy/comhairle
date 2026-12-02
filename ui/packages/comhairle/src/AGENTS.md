# Comhairle source

Use this map to find the route or shared implementation that owns a change.

## Where to look

| Task                                          | Start here                                                                                                                                                                             |
| --------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Trace SSR session and universal API setup     | [Server hook](hooks.server.ts), [root server load](routes/+layout.server.ts), [root universal load](routes/+layout.ts)                                                                 |
| Change admin shell or conversation data       | [Admin layout](<routes/(admin)/+layout.svelte>) and [conversation layout load](<routes/(admin)/admin/conversations/[conversation_id]/+layout.ts>)                                      |
| Change participant chrome or step navigation  | [Public layout](<routes/(public)/+layout.svelte>) and [workflow step route](<routes/(public)/conversations/[conversation_id]/[[preview]]/workflow/[workflow_id]/s/[workflow_step_id]>) |
| Change a tool                                 | [Tool metadata](lib/tool_meta.ts), [tool config types](lib/tools/types.ts), and that tool's [directory](lib/tools/)                                                                    |
| Change report rendering or available blocks   | [ReportBody](lib/reports/ReportBody.svelte), [embed registry](lib/reports/embeds.ts), and [report editor route](<routes/(admin)/admin/conversations/[conversation_id]/report>)         |
| Change local navigation targets or cache keys | [URLs](lib/urls.ts) and [invalidation keys](lib/utils/invalidationKey.ts)                                                                                                              |
| Change a translated editor's leave behavior   | [Admin layout](<routes/(admin)/+layout.svelte>) and [AutosaveLeaveGuard](lib/components/Translation/AutosaveLeaveGuard.svelte)                                                         |

## Boundaries that are easy to miss

- The universal root load supplies `api` to parent data; the server hook supplies a separate,
  lazy `locals.api`. When tracing session behavior, check which of those two paths is in use.
- The participant step route serves preview and live under `[[preview]]`. Trace both config
  paths before changing a tool; [the config types](lib/tools/types.ts) narrow live and preview
  config separately. Tool directories expose the supported UI slots from their `index.ts` files.
- A Step's organiser Insights and a reader-facing Report embed are different surfaces. Check
  the tool-specific allow-list under [reports](lib/reports/) before moving an Insights view
  into a Report: [Prioritization](lib/reports/prioritization/embeddableComponents.ts) excludes
  free-text answers, and [Thinking Space](lib/reports/thinking-space/embeddableComponents.ts)
  exposes aggregates, not participant answers or summaries.
- For HeyForm iframe changes, read the [embed protocol notes](lib/tools/heyform/NOTES.md).
  For room-display changes, start with its
  [notes](<routes/(public)/conversations/[conversation_id]/room-display/[workflow_step_id]/NOTES.md>);
  apportioned vote colors are not recorded individual votes.
