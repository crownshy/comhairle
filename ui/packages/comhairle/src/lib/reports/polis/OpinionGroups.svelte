<!--
	@component The "Opinion groups" section from the new Polis report design: a
	heading, a row of group nav chips, then one OpinionGroupCard per opinion group
	(size + AI name/summary + representative statements).

	The chips select which group to review: clicking one focuses that group's card;
	clicking it again clears the filter and shows every group. All groups are shown
	by default.

	The AI group name + summary come from the optional `groupSummaries` prop (keyed by
	`group_id`), sourced from the sensemaker-generated Polis summary. Omitted until a
	summary exists, in which case each OpinionGroupCard just hides that block.

	Dumb: takes the comments + groups + optional groupSummaries. Chip selection is local
	view state.
-->
<script lang="ts">
	import type { RepresentedGroup, VotedStatement } from '$lib/tools/polis/reportTypes';
	import { groupLabel } from '$lib/tools/polis/report';
	import { m } from '$lib/paraglide/messages';
	import OpinionGroupCard from './OpinionGroupCard.svelte';
	import type { GroupSummaries } from './groupSummaries';

	type Props = {
		comments: VotedStatement[];
		groups: RepresentedGroup[];
		/** AI-generated name + summary per group, keyed by `group_id`. */
		groupSummaries?: GroupSummaries;
		/**
		 * Frozen-snapshot render (ADR-0012): the group nav chips are interactive, so a static
		 * snapshot drops them (every group is already shown by default) and freezes each card.
		 */
		frozen?: boolean;
	};

	let { comments, groups, groupSummaries, frozen = false }: Props = $props();

	// null = show every group; a group_id = focus that one.
	let selectedGroupId = $state<number | null>(null);
	const shownGroups = $derived(
		selectedGroupId === null ? groups : groups.filter((g) => g.group_id === selectedGroupId)
	);

	function toggle(groupId: number) {
		selectedGroupId = selectedGroupId === groupId ? null : groupId;
	}
</script>

<section class="flex flex-col gap-4">
	<header class="flex flex-col gap-2 py-2">
		<h2 class="text-foreground text-xl font-bold">{m.report_polis_opinion_groups_title()}</h2>
		<p class="text-muted-foreground text-sm font-medium">
			{m.report_polis_opinion_groups_description()}
		</p>
	</header>

	<!-- Group nav chips (interactive; hidden in a frozen snapshot) -->
	{#if !frozen}
		<div class="flex flex-wrap gap-2">
			{#each groups as g (g.group_id)}
				<button
					type="button"
					onclick={() => toggle(g.group_id)}
					aria-pressed={selectedGroupId === g.group_id}
					class="rounded-full px-2 py-0.5 text-xs font-medium transition-colors {selectedGroupId ===
						null || selectedGroupId === g.group_id
						? 'bg-primary text-primary-foreground'
						: 'bg-accent text-accent-foreground hover:bg-accent/70'}"
				>
					{m.report_polis_group_label({ label: groupLabel(g.group_id) })}
				</button>
			{/each}
		</div>
	{/if}

	{#each shownGroups as g (g.group_id)}
		<OpinionGroupCard
			group={g}
			{comments}
			{groups}
			{frozen}
			aiSummary={groupSummaries?.[g.group_id]}
		/>
	{/each}
</section>
