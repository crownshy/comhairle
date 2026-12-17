<script>
	import ErrorMessage from '$lib/components/ErrorMessage.svelte';
	import PageHeader from '$lib/components/PageHeader.svelte';
	import { Spinner } from '$lib/components/ui/spinner';
	import { m } from '$lib/paraglide/messages';
	import UserConversationPreferencesForm from '$lib/components/UserConversationPreferencesForm/UserConversationPreferencesForm.svelte';

	const { data } = $props();
</script>

<PageHeader title={m.notifications()} description={m.settings_notifications_description()} />

{#await data.streamedParticipation}
	<div class="text-l flex items-center gap-2">
		<Spinner />{m.settings_notifications_loading()}
	</div>
{:then conversations}
	{#if conversations.err !== null}
		{console.error(conversations.err)}
		<ErrorMessage>{m.conversations_loading_error()}</ErrorMessage>
	{:else}
		{#each conversations.ok as conversation (conversation.id)}
			<h2 class="text-2xl font-semibold">{conversation.title}</h2>
			<UserConversationPreferencesForm
				conversationId={conversation.id}
				isGuest={data.user.authType === 'guest'}
			/>
		{:else}
			<span class="text-muted-foreground italic">{m.settings_notifications_empty()}</span>
		{/each}
	{/if}
{/await}
