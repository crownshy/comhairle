<!--
	@component A statement-explorer section from the new design, used for both
	"Area of consensus" and "Area of disagreement" (the `title` decides which). A
	legend, author-type filter chips (seed / participant / all), a column header
	(ID / STATEMENT / VOTES), and a numbered list of statements each shown as a
	StatementVoteBlock (OVERALL + N group bars), collapsed to a preview with a
	"See all N" expand in a muted footer bar.

	Dumb: takes the (already consensus- or difference-ranked) comments + groups.
	Filtering and collapse are local view state, not data fetching.
-->
<script lang="ts">
	import type { GroupSize, VotedStatement } from '$lib/tools/polis/reportTypes';
	import { m } from '$lib/paraglide/messages';
	import * as Card from '$lib/components/ui/card';
	import ChevronDown from '@lucide/svelte/icons/chevron-down';
	import Sparkles from '@lucide/svelte/icons/sparkles';
	import StatementVoteBlock from './StatementVoteBlock.svelte';

	type AuthorFilter = 'all' | 'seed' | 'participant';

	type Props = {
		/** Section heading, e.g. "Area of consensus" or "Area of disagreement". */
		title: string;
		comments: (VotedStatement & { is_seed: boolean })[];
		groups: GroupSize[];
		/**
		 * Frozen-snapshot render (ADR-0012): the embed bakes this to static HTML, so the
		 * interactive controls (filter chips, expand toggle) would be dead. In frozen mode we
		 * drop them and show every statement: a snapshot, not a broken widget.
		 */
		frozen?: boolean;
		/** AI-generated summary text for this side (consensus or disagreement). */
		summary?: string;
	};

	let { title, comments, groups, frozen = false, summary }: Props = $props();

	const COLLAPSED_ROWS = 4;
	let filter = $state<AuthorFilter>('all');
	let expanded = $state(false);

	const filtered = $derived(
		filter === 'seed'
			? comments.filter((c) => c.is_seed)
			: filter === 'participant'
				? comments.filter((c) => !c.is_seed)
				: comments
	);
	const visible = $derived(frozen || expanded ? filtered : filtered.slice(0, COLLAPSED_ROWS));

	const chips: { value: AuthorFilter; label: string }[] = [
		{ value: 'seed', label: m.report_polis_filter_seed_statement() },
		{ value: 'participant', label: m.report_polis_filter_participant_statement() },
		{ value: 'all', label: m.report_polis_filter_all() }
	];

	// Legend swatches map to the same tokens VoteBar renders with. `border` flags the
	// not-voted swatch so its (near-white) fill stays visible on the card.
	const legend = [
		{ label: `%${m.vote_bar_agreed()}`, color: 'var(--vote-agreed)', border: false },
		{ label: `%${m.vote_bar_pass_unsure()}`, color: 'var(--vote-passed)', border: false },
		{ label: `%${m.vote_bar_not_voted()}`, color: 'var(--vote-not-voted)', border: true },
		{ label: `%${m.vote_bar_disagreed()}`, color: 'var(--vote-disagreed)', border: false }
	];
</script>

<Card.Root class="gap-0 rounded-md p-0 shadow-none">
	<header class="flex flex-col gap-0.5 px-4 pt-3.5">
		<h2 class="text-foreground text-lg font-bold">{title}</h2>
		<p class="text-muted-foreground text-sm font-medium">
			{m.report_polis_area_description()}
		</p>
	</header>

	{#if summary}
		<div class="flex flex-col gap-2 px-4 pt-3">
			<span
				class="bg-accent border-border text-primary flex w-fit items-center gap-1 rounded-full border px-2 py-0.5 text-xs font-medium"
			>
				<Sparkles class="size-4" />
				{m.report_ai_generated()}
			</span>
			<div class="bg-accent border-border rounded-[10px] border p-4">
				<div class="flex items-start gap-2.5">
					<Sparkles class="text-primary mt-0.5 size-4 shrink-0" />
					<p class="text-primary text-base leading-7">{summary}</p>
				</div>
			</div>
		</div>
	{/if}

	<!-- Legend -->
	<div class="text-foreground flex flex-wrap items-center gap-2 px-4 pt-4 text-xs font-medium">
		{#each legend as l, i (l.label)}
			{#if i > 0}
				<span class="text-muted-foreground" aria-hidden="true">·</span>
			{/if}
			<span class="flex items-center gap-1.5">
				<span
					class="size-3 rounded-sm"
					class:border={l.border}
					class:border-border={l.border}
					style="background: {l.color};"
				></span>
				{l.label}
			</span>
		{/each}
	</div>

	<!-- Author-type filter (interactive; hidden in a frozen snapshot) -->
	{#if !frozen}
		<div class="flex flex-wrap gap-2 px-4 pt-4">
			{#each chips as c (c.value)}
				<button
					type="button"
					onclick={() => (filter = c.value)}
					class="rounded-full px-2 py-0.5 text-sm font-normal transition-colors {filter ===
					c.value
						? 'bg-primary text-primary-foreground'
						: 'bg-accent text-accent-foreground hover:bg-accent/70'}"
				>
					{c.label}
				</button>
			{/each}
		</div>
	{/if}

	<!-- Statement list -->
	{#if filtered.length === 0}
		<p class="text-muted-foreground px-4 py-6 text-base italic">
			{m.report_polis_no_statements_match_filter()}
		</p>
	{:else}
		<!-- Column header -->
		<div
			class="text-subtle-foreground flex items-center gap-5 px-4 pt-4 pb-2 text-xs font-medium tracking-wide"
		>
			<span class="w-6 shrink-0 text-right">{m.report_polis_column_id()}</span>
			<span>{m.report_polis_column_statement_votes()}</span>
		</div>

		<div class="flex flex-col px-4">
			{#each visible as c, i (c.tid)}
				<div class="border-border flex items-center gap-5 border-b py-2">
					<span
						class="text-muted-foreground w-6 shrink-0 text-right text-xs font-medium tabular-nums"
					>
						{i + 1}
					</span>
					<div class="min-w-0 flex-1">
						<StatementVoteBlock comment={c} {groups} />
					</div>
				</div>
			{/each}
		</div>

		{#if !frozen && filtered.length > COLLAPSED_ROWS}
			<button
				type="button"
				onclick={() => (expanded = !expanded)}
				class="bg-muted text-accent-foreground hover:bg-muted/70 flex w-full items-center justify-center gap-2 rounded-b-md py-3 text-base transition-colors"
			>
				{expanded
					? m.report_polis_show_fewer()
					: m.report_polis_see_all_statements({ count: filtered.length })}
				<ChevronDown
					class={`text-primary size-4 transition-transform ${expanded ? 'rotate-180' : ''}`}
				/>
			</button>
		{:else}
			<div class="pb-2"></div>
		{/if}
	{/if}
</Card.Root>
