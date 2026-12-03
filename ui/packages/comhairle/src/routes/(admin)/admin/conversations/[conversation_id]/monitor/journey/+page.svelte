<script lang="ts">
	// import ActionHint from '../ActionHint.svelte';
	import StepFunnel from '../StepFunnel.svelte';
	import type { PageProps } from './$types';
	import ErrorMessage from '$lib/components/ErrorMessage.svelte';

	let { data }: PageProps = $props();

	let funnel = $derived(data.funnel);

	let showFunnelAs = $state<'people' | 'percent'>('people');
</script>

{#if funnel.err !== null}
	<ErrorMessage>
		<h2>Could not collect statistics for this conversation at this time.</h2>
	</ErrorMessage>
{:else}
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
			steps={funnel.ok.steps}
			joined={funnel.ok.joined}
			worstStep={funnel.ok.worstStepName ?? ''}
			bind:showAs={showFunnelAs}
		/>
	</div>
{/if}
