<script lang="ts">
	import type { LocalizedConversationDto } from '@crownshy/api-client/api';
	import ArrowRight from '@lucide/svelte/icons/arrow-right';
	import ChevronLeft from '@lucide/svelte/icons/chevron-left';
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import MessageSquareText from '@lucide/svelte/icons/message-square-text';
	import Star from '@lucide/svelte/icons/star';
	import { prefersReducedMotion } from 'svelte/motion';
	import * as Carousel from '$lib/components/ui/carousel';
	import type { CarouselAPI } from '$lib/components/ui/carousel/context';
	import { m } from '$lib/paraglide/messages';
	import { cn } from '$lib/utils';

	type Conversation = LocalizedConversationDto;

	type Props = {
		conversations: Conversation[];
		hrefFor: (conversation: Conversation) => string;
		/** The label for each slide's main button, e.g. Take part or See results. */
		actionFor: (conversation: Conversation) => string;
	};
	let { conversations, hrefFor, actionFor }: Props = $props();

	// Large screens show two cards side by side when there's more than one, so the section
	// stays compact while each photo keeps its 16:9 shape.
	const twoUp = $derived(conversations.length > 1);

	let api = $state<CarouselAPI>();
	let selected = $state(0);
	let slidesInView = $state<number[]>([]);

	function connect(next: CarouselAPI | undefined) {
		api = next;
		next?.on('select', () => (selected = next.selectedScrollSnap()));
		next?.on('slidesInView', () => (slidesInView = next.slidesInView()));
	}

	// Slides scrolled out of view are inert so Tab and screen readers skip what can't be seen.
	// Until embla has measured, every slide stays reachable.
	function isOffScreen(index: number): boolean {
		return slidesInView.length > 0 && !slidesInView.includes(index);
	}

	const jump = $derived(prefersReducedMotion.current);

	function scrollWithArrowKeys(event: KeyboardEvent) {
		if (event.key === 'ArrowLeft') {
			event.preventDefault();
			api?.scrollPrev(jump);
		} else if (event.key === 'ArrowRight') {
			event.preventDefault();
			api?.scrollNext(jump);
		}
	}

	const titleId = (conversation: Conversation) => `featured-title-${conversation.id}`;
</script>

<!-- hrefFor returns links the page already built with resolve(), which this rule can't see. -->
<!-- eslint-disable svelte/no-navigation-without-resolve -->

<div class="flex flex-col gap-3">
	<h2 class="sr-only">{m.featured_conversations()}</h2>
	<!-- Carousel.Root is already the labelled carousel region. -->
	<Carousel.Root
		setApi={connect}
		opts={{ align: 'start', loop: conversations.length > 1 }}
		aria-label={m.featured_conversations()}
		onkeydown={scrollWithArrowKeys}
		class="w-full"
	>
		<Carousel.Content class="-ml-3">
			{#each conversations as conversation, i (conversation.id)}
				<Carousel.Item
					class={cn('pl-3', twoUp && 'lg:basis-1/2')}
					aria-roledescription="slide"
					aria-label={m.featured_slide_label({
						index: i + 1,
						count: conversations.length
					})}
					inert={isOffScreen(i)}
				>
					<!-- Text sits on a card panel under the photo, so contrast never depends on the photo.
						The panel has a notch at its top-left where the Featured badge sits on the photo. -->
					<!-- Same outline as the list cards. A border rather than a ring, because the carousel
						clips anything drawn outside the card. -->
					<article
						class="bg-card border-border flex h-full flex-col rounded-3xl border p-2 shadow-xs"
					>
						<div
							class="bg-primary/10 relative isolate aspect-video overflow-hidden rounded-2xl lg:aspect-auto lg:h-80"
						>
							{#if conversation.imageUrl}
								<img
									src={conversation.imageUrl}
									alt=""
									class="absolute inset-0 -z-10 size-full object-cover"
								/>
							{:else}
								<MessageSquareText
									class="text-primary/30 absolute inset-0 m-auto size-24"
									aria-hidden="true"
								/>
							{/if}
							<!-- A band of theme colour along the bottom, behind the badge. Brand only, no text on it. -->
							<div
								aria-hidden="true"
								class="from-primary absolute inset-x-0 bottom-0 h-24 bg-linear-to-t to-transparent"
							></div>
						</div>

						<div class="featured-panel relative -mt-6 flex grow flex-col rounded-b-2xl">
							<!-- The badge sets the notch width, so a longer translation widens the notch. -->
							<div class="absolute inset-x-0 bottom-full flex items-end">
								<span
									class="bg-card text-card-foreground mb-2 ml-2 flex shrink-0 items-center gap-1.5 rounded-full px-3 py-1.5 text-sm font-semibold whitespace-nowrap shadow-md"
								>
									<Star
										class="size-4 fill-amber-400 text-amber-500"
										aria-hidden="true"
									/>
									{m.featured_badge()}
								</span>
								<div aria-hidden="true" class="featured-tab"></div>
							</div>
							<div
								class={cn(
									'flex grow flex-col gap-4 px-3 pt-3 pb-3 sm:px-4 lg:px-5 lg:pb-4',
									!twoUp &&
										'lg:flex-row lg:items-end lg:justify-between lg:gap-10'
								)}
							>
								<div class="flex min-w-0 flex-col gap-2">
									<h3
										id={titleId(conversation)}
										class={cn(
											'text-foreground text-2xl leading-8 font-bold',
											!twoUp && 'lg:text-3xl lg:leading-9'
										)}
									>
										{conversation.title}
									</h3>
									{#if conversation.shortDescription}
										<p class="text-foreground line-clamp-2 text-lg">
											{conversation.shortDescription}
										</p>
									{/if}
								</div>
								<a
									href={hrefFor(conversation)}
									aria-describedby={titleId(conversation)}
									class="bg-primary text-primary-foreground flex h-14 w-full shrink-0 items-center justify-center gap-2 rounded-full text-lg font-bold hover:opacity-90 motion-safe:transition sm:w-auto sm:self-start sm:px-10"
								>
									{actionFor(conversation)}
									<ArrowRight class="size-5" aria-hidden="true" />
								</a>
							</div>
						</div>
					</article>
				</Carousel.Item>
			{/each}
		</Carousel.Content>
	</Carousel.Root>

	<p aria-live="polite" class="sr-only">
		{m.featured_slide_label({ index: selected + 1, count: conversations.length })}:
		{conversations[selected]?.title}
	</p>

	{#if conversations.length > 1}
		<div class="flex items-center justify-between gap-4">
			<div class="flex items-center gap-1">
				{#each conversations as conversation, i (conversation.id)}
					<button
						aria-label={m.featured_show_slide({ index: i + 1 })}
						aria-current={selected === i ? 'true' : undefined}
						onclick={() => api?.scrollTo(i, jump)}
						class="flex size-8 items-center justify-center"
					>
						<span
							class={cn(
								'h-2 rounded-full motion-safe:transition-all',
								selected === i ? 'bg-primary w-6' : 'bg-foreground/60 w-2'
							)}
						></span>
					</button>
				{/each}
			</div>
			<div class="flex gap-2">
				<button
					aria-label={m.featured_previous()}
					onclick={() => api?.scrollPrev(jump)}
					class="border-border hover:bg-accent flex size-11 items-center justify-center rounded-full border"
				>
					<ChevronLeft class="size-5" aria-hidden="true" />
				</button>
				<button
					aria-label={m.featured_next()}
					onclick={() => api?.scrollNext(jump)}
					class="border-border hover:bg-accent flex size-11 items-center justify-center rounded-full border"
				>
					<ChevronRight class="size-5" aria-hidden="true" />
				</button>
			</div>
		</div>
	{/if}
</div>

<style>
	/* The notch: the panel's top edge sits 1.5rem into the photo, and a raised tab covers the
		photo from just past the badge to the right edge. A small inverted corner makes the curve
		where they meet. */
	.featured-panel {
		--tab: 2.5rem;
		--curve: 1.25rem;
		background: var(--card);
	}
	.featured-tab {
		position: relative;
		flex: 1;
		height: var(--tab);
		margin-left: calc(var(--curve) + 0.25rem);
		background: var(--card);
		border-top-left-radius: var(--curve);
		border-top-right-radius: 1rem;
	}
	.featured-tab::before {
		content: '';
		position: absolute;
		bottom: 0;
		left: calc(var(--curve) * -1);
		width: var(--curve);
		height: var(--curve);
		background: radial-gradient(
			circle at 0 0,
			transparent calc(var(--curve) - 0.5px),
			var(--card) var(--curve)
		);
	}
</style>
