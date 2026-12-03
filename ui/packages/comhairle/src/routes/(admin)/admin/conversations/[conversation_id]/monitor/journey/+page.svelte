<script lang="ts">
	// import ActionHint from '../ActionHint.svelte';
	import StepFunnel from '../StepFunnel.svelte';
	import type { PageProps } from './$types';
	import type { WorkflowStats } from '@crownshy/api-client/api';
	import type { StepProgress } from '../sampleMonitorData';

	let { data }: PageProps = $props();

	let workflowStats: WorkflowStats | null = $derived(data.workflowStats);

	let stepsWithStats: StepProgress[] = $derived(
		data.workflowSteps?.map((step) => {
			const matchingStats = workflowStats?.stepStats.find((stat) => stat.id === step.id);
			const completed = matchingStats?.completed ?? 0;
			const reached = completed + (matchingStats?.inProgress ?? 0);
			return {
				id: step.id,
				name: step.name,
				shortName: step.name,
				reached,
				completed,
				medianActiveSeconds: matchingStats?.medianActiveSeconds ?? 0
			};
		}) ?? []
	);

	let worstStep = $derived(
		stepsWithStats.reduce<StepProgress | undefined>(
			(worst, step) =>
				!worst || step.reached - step.completed > worst.reached - worst.completed
					? step
					: worst,
			undefined
		)
	);

	let showFunnelAs = $state<'people' | 'percent'>('people');
</script>

{#if workflowStats && worstStep}
	<div class="flex flex-col gap-6">
		<!-- TODO: commented out as dependent on solution to notify only drop off users -->
		<!-- <ActionHint tone="info"> -->
		<!-- 	{worstStep.inactiveThreeDays} people started <strong>{worstStep.name}</strong> but -->
		<!-- 	haven't been back for 3 days or more. A short reminder can bring them back. -->
		<!-- 	{#snippet actions()} -->
		<!-- 		<Button href="{base}/notifications" class="rounded-full">Message them</Button> -->
		<!-- 	{/snippet} -->
		<!-- </ActionHint> -->
		<StepFunnel
			steps={stepsWithStats}
			joined={workflowStats.totalUsers}
			worstStep={worstStep?.name}
			bind:showAs={showFunnelAs}
		/>
	</div>
{:else}
	<h2>Could not collect statistics for this conversation at this time.</h2>
{/if}
