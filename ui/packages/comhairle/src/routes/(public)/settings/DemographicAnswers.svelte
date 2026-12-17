<script lang="ts">
	import * as AlertDialog from '$lib/components/ui/alert-dialog';
	import { buttonVariants } from '$lib/components/ui/button';
	import { apiClient } from '@crownshy/api-client/client';
	import { notifications } from '$lib/notifications.svelte';
	import { tryCatchAsync } from '$lib/utils/errorHandling';
	import { m } from '$lib/paraglide/messages';
	import type { MyDemographicAnswer } from '@crownshy/api-client/api';
	import { formatAnswer } from './formatAnswer';

	type Props = {
		answers: MyDemographicAnswer[];
		conversationTitles: Record<string, string>;
		onAnonymised: () => Promise<void>;
	};

	let { answers, conversationTitles, onAnonymised }: Props = $props();

	let anonymising = $state<string | null>(null);

	async function anonymise(responseId: string) {
		anonymising = responseId;
		const result = await tryCatchAsync(() =>
			apiClient.AnonymiseMyDemographicAnswer(undefined, {
				params: { response_id: responseId }
			})
		);
		anonymising = null;

		if (result.err) {
			notifications.send({
				message: m.demographic_answers_anonymise_failed(),
				priority: 'ERROR'
			});
			return;
		}
		notifications.send({ message: m.demographic_answers_anonymised(), priority: 'INFO' });
		await onAnonymised();
	}

	const givenIn = (conversationId: string | null | undefined) =>
		conversationId
			? (conversationTitles[conversationId] ?? m.demographic_answers_a_conversation())
			: m.demographic_answers_your_profile();
</script>

<div class="mt-10" id="demographics">
	<h3 class="mb-2 text-2xl">{m.demographic_answers_title()}</h3>
	<p class="text-muted-foreground mb-6 text-base">
		{m.demographic_answers_description()}
	</p>

	{#if answers.length === 0}
		<p class="text-muted-foreground text-base">{m.demographic_answers_empty()}</p>
	{:else}
		<ul class="flex flex-col gap-4">
			{#each answers as { answer, version } (answer.id)}
				<li class="bg-card flex flex-col gap-3 p-4 md:flex-row md:items-center">
					<div class="flex-1">
						<p class="text-base font-semibold">{version.text}</p>
						<p class="text-base">{formatAnswer(version, answer.value)}</p>
						<p class="text-muted-foreground text-base">
							{m.demographic_answers_given_in({
								source: givenIn(answer.conversation_id),
								date: new Date(answer.created_at).toLocaleDateString()
							})}
						</p>
					</div>
					<AlertDialog.Root>
						<AlertDialog.Trigger
							class={buttonVariants({ variant: 'outline' })}
							disabled={anonymising === answer.id}
						>
							{m.demographic_answers_anonymise()}
						</AlertDialog.Trigger>
						<AlertDialog.Content>
							<AlertDialog.Header>
								<AlertDialog.Title
									>{m.demographic_answers_confirm_title()}</AlertDialog.Title
								>
								<AlertDialog.Description>
									{m.demographic_answers_confirm_body()}
								</AlertDialog.Description>
							</AlertDialog.Header>
							<AlertDialog.Footer>
								<AlertDialog.Cancel>{m.cancel()}</AlertDialog.Cancel>
								<AlertDialog.Action onclick={() => anonymise(answer.id)}>
									{m.demographic_answers_anonymise()}
								</AlertDialog.Action>
							</AlertDialog.Footer>
						</AlertDialog.Content>
					</AlertDialog.Root>
				</li>
			{/each}
		</ul>
	{/if}
</div>
