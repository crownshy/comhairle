<script lang="ts">
	import ArrowRight from '@lucide/svelte/icons/arrow-right';
	import MessageSquareText from '@lucide/svelte/icons/message-square-text';
	import type { LocalizedConversationDto } from '@crownshy/api-client/api';
	import { Button } from '$lib/components/ui/button';
	import { Progress } from '$lib/components/ui/progress';
	import { m } from '$lib/paraglide/messages';
	import type { HomeWelcome } from '$lib/utils/homeWelcome';
	import { publicReportUrl } from '$lib/utils/conversationLanding';

	type Props = { welcome: HomeWelcome };

	let { welcome }: Props = $props();

	const PANEL_CLASS = 'bg-card border-border flex flex-col gap-4 rounded-2xl border p-5';
	const PANEL_BUTTON_CLASS = 'mt-auto h-12 self-start rounded-full px-6 text-base font-bold';
</script>

{#snippet thumbnail(conversation: LocalizedConversationDto)}
	<div
		class="bg-primary/10 relative h-16 w-24 shrink-0 overflow-hidden rounded-lg sm:h-20 sm:w-28"
	>
		{#if conversation.imageUrl}
			<img
				src={conversation.imageUrl}
				alt=""
				class="absolute inset-0 size-full object-cover"
			/>
		{:else}
			<MessageSquareText
				class="text-primary/40 absolute inset-0 m-auto size-6"
				aria-hidden="true"
			/>
		{/if}
	</div>
{/snippet}

<section aria-labelledby="welcome-heading" class="flex flex-col gap-6 md:gap-8">
	<div class="flex flex-col gap-1">
		<h1 id="welcome-heading" class="text-2xl font-bold sm:text-3xl">
			{welcome.name
				? m.home_welcome_back_name({ name: welcome.name })
				: m.home_welcome_back()}
		</h1>
		<p class="text-muted-foreground text-base">
			{welcome.conversationCount === 1
				? m.home_welcome_taken_part_one()
				: m.home_welcome_taken_part_count({ count: welcome.conversationCount })}
		</p>
	</div>

	<div class="grid gap-4 md:grid-cols-2">
		{#if welcome.inProgress}
			{@const { conversation, stepNumber, stepCount, continueHref } = welcome.inProgress}
			<section class={PANEL_CLASS}>
				<h2 class="text-xl font-bold">{m.home_welcome_continue_heading()}</h2>
				<div class="flex items-center gap-4">
					{@render thumbnail(conversation)}
					<div class="flex min-w-0 grow flex-col gap-2">
						<span class="text-lg leading-snug font-semibold">{conversation.title}</span>
						<Progress
							value={stepNumber - 1}
							max={stepCount}
							aria-label={m.home_welcome_step_of({ stepNumber, stepCount })}
						/>
						<span aria-hidden="true" class="text-muted-foreground text-base">
							{m.home_welcome_step_of({ stepNumber, stepCount })}
						</span>
					</div>
				</div>
				<!-- Built with next_workflow_step_url, which this rule can't see. -->
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -->
				<Button href={continueHref} class={PANEL_BUTTON_CLASS}>
					{m.home_welcome_continue()}
					<ArrowRight class="size-5" aria-hidden="true" />
				</Button>
			</section>
		{/if}

		{#if welcome.reportReady}
			{@const conversation = welcome.reportReady}
			<section class={PANEL_CLASS}>
				<h2 class="text-xl font-bold">{m.home_welcome_results_heading()}</h2>
				<div class="flex items-center gap-4">
					{@render thumbnail(conversation)}
					<span class="min-w-0 grow text-lg leading-snug font-semibold">
						{conversation.title}
					</span>
				</div>
				<Button
					href={publicReportUrl(conversation)}
					variant="outline"
					class={PANEL_BUTTON_CLASS}
				>
					{m.conversation_read_report()}
					<ArrowRight class="size-5" aria-hidden="true" />
				</Button>
			</section>
		{/if}
	</div>
</section>
