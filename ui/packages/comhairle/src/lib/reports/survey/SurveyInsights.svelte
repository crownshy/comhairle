<script lang="ts">
	import Doughnut from '$lib/components/Charts/Doughnut.svelte';
	import KdePlot from '$lib/components/Charts/KdePlot.svelte';
	import SurveyBarChart from './SurveyBarChart.svelte';
	import SurveyFreeTextQuestion from './SurveyFreeTextQuestion.svelte';
	import type { ChoiceQuestion, NonChoiceQuestion, SurveyQuestion } from './insights-loader';
	import {
		isHeyFormChoiceFieldKind,
		isHeyFormNonChoiceFieldKind,
		isHeyFormOtherFieldKind
	} from '$lib/tools/heyform/guards';
	import { handleNested } from './attachments';
	import { m } from '$lib/paraglide/messages';
	import { Button } from '$lib/components/ui/button';
	import Download from '@lucide/svelte/icons/download';
	import { permissions } from '$lib/permissions.svelte';

	interface Props {
		data: SurveyQuestion[];
		conversationId: string;
		workflowId: string;
		workflowStepId: string;
	}

	let { data, conversationId, workflowId, workflowStepId }: Props = $props();

	const canExport = $derived(
		permissions.can('conversation', 'conversation_export', conversationId)
	);

	// Browser-navigated download: cookie auth covers it, and the backend sets
	// Content-Disposition, so no fetch/Blob plumbing is needed here.
	const csvExportUrl = $derived(
		`/api/tools/survey_tool/conversation/${conversationId}/workflow_step/${workflowStepId}/submissions/csv`
	);

	const isValidQuestion = (section: SurveyQuestion): boolean =>
		section.kind && !isHeyFormOtherFieldKind(section.kind);

	const isChoiceQuestion = (section: SurveyQuestion): section is ChoiceQuestion =>
		isHeyFormChoiceFieldKind(section.kind);

	const isNonChoiceQuestion = (section: SurveyQuestion): section is NonChoiceQuestion =>
		isHeyFormNonChoiceFieldKind(section.kind);

	const isNumericArray = (arr: unknown[]): arr is number[] =>
		!!arr[0] && typeof arr[0] === 'number';

	const isStringArray = (arr: unknown[]): arr is string[] =>
		!!arr[0] && typeof arr[0] === 'string';
</script>

{#if data.length <= 0}
	<span class="text-muted-foreground">{m.report_no_responses_yet()}</span>
{:else}
	<div class="flex justify-end pb-4">
		<Button href={csvExportUrl} download size="sm" disabled={!canExport}>
			<Download class="size-4" />
			{m.report_download_csv()}
		</Button>
	</div>
	{#each data as section (section.id)}
		{#if isValidQuestion(section)}
			<div class="py-10" {@attach handleNested(section.properties?.parent)}>
				<h2 class="text-md font-bold">{section.title}</h2>
				<div class="flex flex-row">
					<h3 class="text-muted-foreground mr-10 text-sm">
						{section.answered === 1
							? m.report_response_count_one({ count: section.answered })
							: m.report_response_count({ count: section.answered })}
						·
						{m.report_survey_completion({
							percent: Math.round((section.answered / section.total) * 100)
						})}
					</h3>
				</div>
				{#if isChoiceQuestion(section)}
					{#if section.answers.length <= 3}
						<Doughnut data={section.answers} key="label" value="count" />
					{:else}
						<SurveyBarChart
							data={section.answers}
							x="label"
							y="count"
							kind={section.kind}
						/>
					{/if}
				{/if}
				{#if isNonChoiceQuestion(section)}
					{#if section.answers.length <= 0}
						<div class="text-muted-foreground">{m.report_no_responses_yet()}</div>
					{/if}
					{#if isNumericArray(section.answers)}
						<KdePlot
							data={{ answers: section.answers }}
							maxX={section.properties?.total ?? Math.max(10, ...section.answers)}
							minLabel={section.properties?.leftLabel}
							centerLabel={section.properties?.centerLabel}
							maxLabel={section.properties?.rightLabel}
						/>
					{/if}
					{#if isStringArray(section.answers)}
						<SurveyFreeTextQuestion
							{conversationId}
							{workflowId}
							{workflowStepId}
							questionId={section.id}
							questionTitle={section.title}
							answers={section.answers}
						/>
					{/if}
				{/if}
			</div>
		{/if}
	{/each}
{/if}
