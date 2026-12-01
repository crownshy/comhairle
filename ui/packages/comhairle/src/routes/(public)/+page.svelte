<script lang="ts">
	import { m } from '$lib/paraglide/messages';
	import ConversationCard from '$lib/components/ConversationCard.svelte';
	import { Pager } from '$lib/pagination';
	import { page } from '$app/state';
	import * as Popover from '$lib/components/ui/popover';
	import ErrorMessage from '$lib/components/ErrorMessage.svelte';
	import SearchBar from '$lib/components/SearchBar.svelte';
	import QueryParams from '$lib/interfaces/QueryParams.svelte';
	import type { ConversationsParams } from '$lib/interfaces/QueryParams.types';
	import { useDebounce } from 'runed';
	import { Button, buttonVariants } from '$lib/components/ui/button';
	import ArrowDown from '@lucide/svelte/icons/arrow-down';
	import ArrowRight from '@lucide/svelte/icons/arrow-right';
	import Clock from '@lucide/svelte/icons/clock';
	import Info from '@lucide/svelte/icons/info';
	import type { LocalizedConversationDto } from '@crownshy/api-client/api';
	import HomeEmptyState from './HomeEmptyState.svelte';
	import FeaturedConversations from '$lib/components/FeaturedConversations.svelte';
	import { publicConversationUrl } from '$lib/utils/conversationLanding';
	import HomeWelcome from './HomeWelcome.svelte';
	import PageHero from '$lib/components/PageHero.svelte';
	import { scrollBehavior } from '$lib/utils/reducedMotion';
	import { closingTiming, formatClosingTiming } from '$lib/utils/closingTiming';
	import { PLATFORM_TIME_ZONE } from '$lib/utils/date-time';
	import { getLocale } from '$lib/paraglide/runtime';

	let { data } = $props();

	const PAGE_COLUMN_CLASS = 'mx-auto w-full max-w-[1300px] px-4 md:px-8';

	let search = $derived(QueryParams.get<ConversationsParams>('search'));
	let total = $derived(data.conversations.ok?.total);
	// No conversations at all, as opposed to a search that matched none.
	let isEmpty = $derived(total === 0 && !search);
	let nothingMatches = $derived(total === 0 && !isEmpty);
	let hasList = $derived(data.conversations.err === null && !isEmpty);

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

	// Glide down to the list rather than jump; people who ask for reduced motion jump straight
	// there. Focus moves to the list heading so keyboard and screen reader users land there too.
	function scrollToList(event: MouseEvent) {
		const list = document.getElementById('conversations');
		if (!list) return;
		event.preventDefault();
		list.scrollIntoView({ behavior: scrollBehavior(), block: 'start' });
		list.focus({ preventScroll: true });
	}
</script>

<svelte:head>
	<title>Comhairle</title>
</svelte:head>

<div class="flex flex-col gap-14 pb-24 md:gap-20">
	{#if data.homeWelcome}
		<!-- Signed-in people with something to pick up get their own welcome in place of the visitor pitch. -->
		<div class="{PAGE_COLUMN_CLASS} pt-8 md:pt-12">
			<div class="mx-auto w-full max-w-6xl">
				<HomeWelcome welcome={data.homeWelcome} />
			</div>
		</div>
	{:else}
		<PageHero>
			<div class="flex max-w-3xl flex-col gap-4">
				{#if data.isCommunity}
					<h1
						class="scroll-m-20 text-[1.75rem] leading-tight font-bold text-balance sm:text-4xl lg:text-[2.625rem]"
					>
						{m.welcome_to_the()}

						<!-- A popover rather than a tooltip so a tap opens it on a phone. -->
						<Popover.Root>
							<Popover.Trigger class="inline-flex items-baseline gap-2">
								Comhairle<Info
									class="text-foreground inline size-5 self-center"
									aria-hidden="true"
								/>
							</Popover.Trigger>
							<Popover.Content side="top" class="text-base">
								{m.comhairle_meaning()}
							</Popover.Content>
						</Popover.Root>

						{m.community_server()}
					</h1>

					{#each [m.community_server_description_1(), m.community_server_description_2()] as description (description)}
						<p class="text-lg text-pretty sm:text-xl">
							{description}
						</p>
					{/each}
				{:else}
					<h1
						class="scroll-m-20 text-[1.75rem] leading-tight font-bold text-balance sm:text-4xl lg:text-[2.625rem]"
					>
						{m.home_hero_title()}
					</h1>
					<p class="text-lg text-pretty sm:text-xl">
						{m.home_hero_subtitle()}
					</p>
				{/if}
			</div>
			{#if hasList}
				<Button
					href="#conversations"
					onclick={scrollToList}
					class="h-12 w-full gap-2 rounded-full px-6 text-base font-semibold sm:w-auto"
				>
					{m.explore_conversations()}
					<ArrowDown class="size-5" aria-hidden="true" />
				</Button>
			{/if}
		</PageHero>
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
