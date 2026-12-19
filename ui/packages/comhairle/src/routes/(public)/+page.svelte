<script lang="ts">
	import { m } from '$lib/paraglide/messages';
	import ConversationCard from '$lib/components/ConversationCard.svelte';
	import { Pager } from '$lib/pagination';
	import { page } from '$app/state';
	import { afterNavigate, disableScrollHandling } from '$app/navigation';
	import ErrorMessage from '$lib/components/ErrorMessage.svelte';
	import SearchBar from '$lib/components/SearchBar.svelte';
	import QueryParams from '$lib/interfaces/QueryParams.svelte';
	import type { ConversationsParams } from '$lib/interfaces/QueryParams.types';
	import { useDebounce } from 'runed';
	import { Button, buttonVariants } from '$lib/components/ui/button';
	import ArrowRight from '@lucide/svelte/icons/arrow-right';
	import Clock from '@lucide/svelte/icons/clock';
	import type { LocalizedConversationDto } from '@crownshy/api-client/api';
	import HomeEmptyState from './HomeEmptyState.svelte';
	import FeaturedConversations from '$lib/components/FeaturedConversations.svelte';
	import { publicConversationUrl } from '$lib/utils/conversationLanding';
	import HomeWelcome from './HomeWelcome.svelte';
	import HomeHero from './HomeHero.svelte';
	import { closingTiming, formatClosingTiming } from '$lib/utils/closingTiming';
	import { PLATFORM_TIME_ZONE } from '$lib/utils/date-time';
	import { getLocale } from '$lib/paraglide/runtime';
	import { cn } from '$lib/utils';

	let { data } = $props();

	const PAGE_COLUMN_CLASS = 'mx-auto w-full max-w-[1300px] px-4 md:px-8';

	let search = $derived(QueryParams.get<ConversationsParams>('search'));
	let total = $derived(data.conversations.ok?.total);
	// No conversations at all, as opposed to a search that matched none.
	let isEmpty = $derived(total === 0 && !search);
	let nothingMatches = $derived(total === 0 && !isEmpty);
	let hasList = $derived(data.conversations.err === null && !isEmpty);

	let listHeading: HTMLElement | undefined = $state();

	const pageChanged = (from: URL, to: URL) =>
		from.pathname === to.pathname &&
		from.searchParams.get('page') !== to.searchParams.get('page');

	// Pager clicks are links; search changes the page too but navigates with goto, so it stays put.
	afterNavigate(({ type, from, to }) => {
		if (type !== 'link' || !from || !to || !pageChanged(from.url, to.url)) return;
		disableScrollHandling();
		listHeading?.scrollIntoView();
	});

	function actionLabel(conversation: LocalizedConversationDto) {
		return conversation.isComplete ? m.conversation_read_report() : m.take_part();
	}

	function closingLabel(conversation: LocalizedConversationDto) {
		const timing = closingTiming(
			conversation.closeDate,
			conversation.isComplete,
			data.now,
			PLATFORM_TIME_ZONE
		);
		if (!timing) return undefined;
		const when = formatClosingTiming(timing, getLocale());
		return timing.tense === 'closes'
			? m.conversation_closes({ when })
			: m.conversation_closed({ when });
	}
</script>

<svelte:head>
	<title>Comhairle</title>
</svelte:head>

<div class="flex flex-col gap-14 pb-24 md:gap-20">
	{#if data.homeWelcome}
		<div class={cn(PAGE_COLUMN_CLASS, 'pt-8 md:pt-12')}>
			<div class="mx-auto w-full max-w-6xl">
				<HomeWelcome welcome={data.homeWelcome} />
			</div>
		</div>
	{:else}
		<HomeHero isCommunity={data.isCommunity} showExplore={hasList} />
	{/if}

	<div class={PAGE_COLUMN_CLASS}>
		<div class="mx-auto flex w-full max-w-6xl flex-col gap-14 md:gap-20">
			{#if data.featuredConversations.length > 0}
				<FeaturedConversations
					conversations={data.featuredConversations}
					hrefFor={publicConversationUrl}
					actionFor={actionLabel}
				/>
			{/if}
			{#if data.conversations.err !== null}
				<ErrorMessage>{m.conversations_loading_error()}</ErrorMessage>
			{:else if isEmpty}
				<HomeEmptyState />
			{:else}
				<section aria-labelledby="conversations" class="flex flex-col gap-6 md:gap-8">
					<div class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
						<h2
							id="conversations"
							bind:this={listHeading}
							tabindex="-1"
							class="scroll-mt-28 text-2xl font-bold outline-none sm:text-3xl"
						>
							{search
								? m.conversations_results_for({ search })
								: m.conversations_all_heading()}
						</h2>
						{#if search}
							<button
								type="button"
								onclick={() =>
									QueryParams.remove<ConversationsParams>('search')
										.remove('page')
										.update()}
								class="text-primary text-base font-semibold underline"
							>
								{m.conversations_clear_search()}
							</button>
						{/if}
					</div>

					<div class="flex flex-col gap-4">
						<div class="max-w-2xl">
							<SearchBar
								placeholder={m.home_search_placeholder()}
								aria-label={m.conversations_search()}
								iconClass="ml-5 size-5"
								value={search as string}
								oninput={useDebounce((event) => {
									QueryParams.set<ConversationsParams>(
										'search',
										(event.target as HTMLInputElement).value
									)
										.set<ConversationsParams>('page', 0)
										.update();
								}, 300)}
								class="bg-card border-border h-14 rounded-full pl-13 text-base shadow-none md:text-base"
							/>
						</div>
					</div>

					<p class="sr-only" aria-live="polite">
						{#if total === 1}
							{m.conversations_found_one()}
						{:else}
							{m.conversations_found_count({ count: total ?? 0 })}
						{/if}
					</p>

					{#if nothingMatches}
						<div
							class="bg-card border-border flex flex-col items-start gap-2 rounded-2xl border p-5"
						>
							<h3 class="text-lg font-bold">{m.conversations_nothing_matches()}</h3>
							<p class="text-muted-foreground text-base">
								{m.conversations_nothing_matches_hint()}
							</p>
							<Button
								variant="outline"
								class="mt-2 rounded-full text-base"
								onclick={() =>
									QueryParams.remove<ConversationsParams>('search')
										.remove('page')
										.update()}
							>
								{m.conversations_clear_search()}
							</Button>
						</div>
					{:else if data.conversations.ok}
						<div class="dynamic-grid gap-8 lg:gap-y-10">
							{#each data.conversations.ok.records as conversation (conversation.id)}
								{@const closing = closingLabel(conversation)}
								{#snippet closingMeta()}
									<span class="flex items-center gap-1.5">
										<Clock class="size-4 shrink-0" aria-hidden="true" />
										<time datetime={conversation.closeDate}>{closing}</time>
									</span>
								{/snippet}
								<ConversationCard
									{conversation}
									for="public"
									statusLabel={m.conversations_filter_open()}
									Meta={closing ? closingMeta : undefined}
								>
									{#snippet Actions()}
										<!-- Looks like a button so people know the card opens, but the
											card's title link already covers it, so it stays out of
											the accessibility tree rather than repeat the link. -->
										<span
											aria-hidden="true"
											class={buttonVariants({
												variant: 'primaryDark',
												class: 'text-base'
											})}
										>
											{m.take_part()}
											<ArrowRight class="size-4" />
										</span>
									{/snippet}
								</ConversationCard>
							{/each}
						</div>

						{#if data.conversations.ok.total > data.CONVERSATION_PAGE_SIZE}
							<div class="self-center">
								<Pager
									pageSize={data.CONVERSATION_PAGE_SIZE}
									count={data.conversations.ok.total}
									url={page.url}
								/>
							</div>
						{/if}
					{/if}
				</section>
			{/if}
		</div>
	</div>
</div>
