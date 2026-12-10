<script lang="ts">
	import type { ThinkingSpaceInsightsResponse } from '@crownshy/api-client/api';
	import MetricOverviewCard from '../MetricOverviewCard.svelte';
	import ContentCard from '../ContentCard.svelte';
	import InsightsTable from './InsightsTable.svelte';
	import { Button } from '$lib/components/ui/button';
	import Download from '@lucide/svelte/icons/download';
	import { permissions } from '$lib/permissions.svelte';

	type Props = {
		insights: ThinkingSpaceInsightsResponse;
		conversationId: string;
		workflowStepId: string;
	};

	let { insights, conversationId, workflowStepId }: Props = $props();

	const canExport = $derived(
		permissions.can('conversation', 'conversation_export', conversationId)
	);

	// Browser-navigated downloads: cookie auth covers it, and the backend sets
	// Content-Disposition, so no fetch/Blob plumbing is needed here.
	const answersCsvUrl = $derived(
		`/api/tools/thinking_space/conversation/${conversationId}/workflow_step/${workflowStepId}/answers/csv`
	);
	const summariesCsvUrl = $derived(
		`/api/tools/thinking_space/conversation/${conversationId}/workflow_step/${workflowStepId}/summaries/csv`
	);

	let numParticipants = $derived(insights.users.length);
	let averageNumFollowUps = $derived.by(() => {
		if (numParticipants === 0) return 0;

		const sumFollowups = insights.users.reduce(
			(acc, user) =>
				acc + user.answers.reduce((acc, answer) => acc + answer.followUps.length, 0),
			0
		);

		// parseFloat so that .00 decimals are stripped
		return parseFloat((sumFollowups / numParticipants).toFixed(2));
	});
</script>

<div class="flex w-full flex-col gap-10">
	<div class="flex gap-4">
		<MetricOverviewCard
			superText="Participants"
			metric={numParticipants}
			subText="curious minds"
		/>
		<MetricOverviewCard
			superText="Average follow-up questions"
			metric={averageNumFollowUps}
			subText="interacted with by participants"
		/>
	</div>

	<ContentCard>
		<div class="mb-10 flex items-start justify-between gap-4">
			<div>
				<h2 class="text-lg font-bold">Thinking space results</h2>
				<p class="text-muted-foreground text-sm">
					Click on a row to see the full summary and responses associated with it
				</p>
			</div>
			<div class="flex shrink-0 gap-2">
				<Button href={answersCsvUrl} download size="sm" disabled={!canExport}>
					<Download class="size-4" />
					Download answers CSV
				</Button>
				<Button href={summariesCsvUrl} download size="sm" disabled={!canExport}>
					<Download class="size-4" />
					Download summaries CSV
				</Button>
			</div>
		</div>

		<InsightsTable userInsights={insights.users} />
	</ContentCard>
</div>
