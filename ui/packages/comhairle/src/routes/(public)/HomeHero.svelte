<script lang="ts">
	import { m } from '$lib/paraglide/messages';
	import * as Popover from '$lib/components/ui/popover';
	import { Button } from '$lib/components/ui/button';
	import ArrowDown from '@lucide/svelte/icons/arrow-down';
	import Info from '@lucide/svelte/icons/info';
	import PageHero from '$lib/components/PageHero.svelte';
	import { scrollBehavior } from '$lib/utils/reducedMotion';

	type Props = {
		isCommunity: boolean;
		/** Whether there is a conversation list below for the button to take people to. */
		showExplore: boolean;
	};

	let { isCommunity, showExplore }: Props = $props();

	const TITLE_CLASS =
		'scroll-m-20 text-[1.75rem] leading-tight font-bold text-balance sm:text-4xl lg:text-[2.625rem]';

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

<PageHero>
	<div class="flex max-w-3xl flex-col gap-4">
		{#if isCommunity}
			<h1 class={TITLE_CLASS}>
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
			<h1 class={TITLE_CLASS}>
				{m.home_hero_title()}
			</h1>
			<p class="text-lg text-pretty sm:text-xl">
				{m.home_hero_subtitle()}
			</p>
		{/if}
	</div>
	{#if showExplore}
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
