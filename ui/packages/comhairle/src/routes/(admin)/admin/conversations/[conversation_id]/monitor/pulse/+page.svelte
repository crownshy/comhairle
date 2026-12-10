<script lang="ts">
	import ActionHint from '../ActionHint.svelte';
	import MonitorStatsBar from '../MonitorStatsBar.svelte';
	import TodayJourneys from './TodayJourneys.svelte';
	import ActivityHeatmap from '../ActivityHeatmap.svelte';
	import { Button } from '$lib/components/ui/button';
	import ErrorMessage from '$lib/components/ErrorMessage.svelte';
	import * as sample from '../sampleMonitorData';
	import type { PageProps } from './$types';
	import { scrollToCard } from '../monitorUtils';

	let { data }: PageProps = $props();

	let result = $derived(data.result);
</script>

{#if result.err !== null}
	<ErrorMessage>
		<h2>Could not collect statistics for this conversation at this time.</h2>
	</ErrorMessage>
{:else}
	{@const { steps, worstStep, participantJourneys, overview } = result.ok}
	<div class="flex flex-col gap-6">
		{#if worstStep}
			<ActionHint>
				Most people who stop leave at <strong>{worstStep.name}</strong>:
				{worstStep.reached - worstStep.completed} of the {worstStep.reached} who reached it didn't
				complete it.
				{#snippet actions()}
					<Button
						class="rounded-full bg-orange-700 text-white hover:bg-orange-800"
						onclick={() => scrollToCard('today-journeys')}>See more</Button
					>
				{/snippet}
			</ActionHint>
		{/if}
		<MonitorStatsBar
			stats={[
				{
					name: 'Active now',
					amount: overview.activeNow,
					unit: null,
					explanation: `People who are actively taking part in the conversation.`
				},
				{
					name: 'Joined today',
					amount: overview.joined,
					unit: null,
					explanation:
						'People who opened the conversation for the first time today, through any link, email or QR code. Counts reset at midnight.'
				},
				{
					name: 'Completed today',
					amount: overview.completed,
					unit: null,
					explanation:
						'People who reached the end of the last step today, whenever they first joined. Counts reset at midnight.'
				}
			]}
		/>
		<TodayJourneys {steps} journeys={participantJourneys} />
		<!-- TODO: BRING BACK	 -->
		<!-- <ActivityHeatmap -->
		<!-- 	days={sample.HEATMAP_DAYS} -->
		<!-- 	slots={sample.HEATMAP_SLOTS} -->
		<!-- 	counts={sample.SAMPLE_HEATMAP} -->
		<!-- /> -->
	</div>
{/if}
