<script lang="ts">
	import MetricOverviewCard from '$lib/reports/MetricOverviewCard.svelte';
	import * as Table from '$lib/components/ui/table';
	import { m } from '$lib/paraglide/messages';
	import ThinkingSpaceThemes from './ThinkingSpaceThemes.svelte';
	import type { ThinkingSpaceEmbedData } from './embedData';

	/** Renders one embeddable Thinking Space section block from its public report data. */
	type Props = {
		data: ThinkingSpaceEmbedData;
	};

	let { data }: Props = $props();
</script>

{#if data.componentType === 'thinkingspace-key-stats'}
	<div class="flex flex-wrap gap-4">
		<MetricOverviewCard
			superText={m.report_participants()}
			metric={data.stats.participants}
			subText={m.report_metric_shared_their_summary()}
		/>
		{#if data.stats.followUpsPerParticipant != null}
			<MetricOverviewCard
				superText={m.report_metric_follow_up_questions()}
				metric={Number(data.stats.followUpsPerParticipant.toFixed(2))}
				subText={m.report_metric_per_participant()}
			/>
		{/if}
	</div>
{:else if data.componentType === 'thinkingspace-questions'}
	{#if data.questions.length === 0}
		<p class="text-muted-foreground text-base">
			{m.report_thinking_space_no_opening_answers()}
		</p>
	{:else}
		<Table.Root class="bg-card rounded-xl border">
			<Table.Header>
				<Table.Row>
					<Table.Head class="text-base"
						>{m.report_thinking_space_opening_question()}</Table.Head
					>
					<Table.Head class="text-right text-base">{m.report_participants()}</Table.Head>
					<Table.Head class="text-right text-base"
						>{m.report_thinking_space_follow_ups()}</Table.Head
					>
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each data.questions as question, index (index)}
					<Table.Row>
						<Table.Cell class="text-base text-wrap!">{question.question}</Table.Cell>
						<Table.Cell class="text-right text-base">{question.participants}</Table.Cell
						>
						<Table.Cell class="text-right text-base">{question.followUps}</Table.Cell>
					</Table.Row>
				{/each}
			</Table.Body>
		</Table.Root>
	{/if}
{:else if data.componentType === 'thinkingspace-themes'}
	<ThinkingSpaceThemes themes={data.themes} />
{/if}
