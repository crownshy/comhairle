<script lang="ts">
	import * as Dialog from '$lib/components/ui/dialog';
	import { Button } from '$lib/components/ui/button';
	import ContentRenderer from '$lib/components/RichTextEditor/ContentRenderer/ContentRenderer.svelte';
	import { m } from '$lib/paraglide/messages';
	import ComhairlePrivacyPolicy from './ComhairlePrivacyPolicy.svelte';
	import type { ComhairleDocument, LocalizedConversationDto } from '@crownshy/api-client/api';

	type Props = {
		conversation: LocalizedConversationDto;
		open: boolean;
		onAccept: () => void;
		onDismiss?: () => void;
		/** Parsed documents, so source-document badges in the short privacy policy resolve + download. */
		availableDocuments?: ComhairleDocument[];
	};

	let {
		conversation,
		open = $bindable(),
		onAccept,
		onDismiss,
		availableDocuments = []
	}: Props = $props();

	function handleAccept() {
		open = false;
		onAccept();
	}
</script>

<!-- Closing without accepting doesn't join; onDismiss lets the page re-enable its Join button.
     onOpenChange only fires for the participant closing it, not for handleAccept. -->
<Dialog.Root bind:open onOpenChange={(isOpen) => !isOpen && onDismiss?.()}>
	<Dialog.Content
		showCloseButton={false}
		class="flex max-h-[85vh] flex-col gap-0 p-0 sm:max-w-lg"
	>
		<Dialog.Header class="border-b px-6 pt-6 pb-4">
			<Dialog.Title>{m.privacy_policy()}</Dialog.Title>
			<Dialog.Description>
				{m.privacy_policy_dialog_review()}
				<br />
				<br />
				{m.privacy_policy_dialog_full_policy()}
				<!-- eslint-disable svelte/no-navigation-without-resolve -->
				<a
					href={`/conversations/${conversation.id}${conversation.isLive ? '' : '/preview'}/privacy`}
					target="_blank"
					class="underline">{m.privacy_policy_dialog_full_policy_link()}</a
				>
			</Dialog.Description>
		</Dialog.Header>

		<div class="overflow-y-auto px-6 py-4">
			{#if conversation.shortPrivacyPolicy}
				<ContentRenderer
					content={conversation.shortPrivacyPolicy}
					{availableDocuments}
					conversationId={conversation.id}
				/>
			{:else}
				<ComhairlePrivacyPolicy
					class="[&_h1]:text-primary [&_h2]:text-primary flex flex-col gap-4 [&_h1,&_h2,&_h3,&_h4,&_h5,&_h6]:font-bold [&_ul]:list-inside [&_ul]:list-[square]!"
				/>
			{/if}
		</div>

		<Dialog.Footer class="border-t px-6 pt-4 pb-6">
			<Button class="w-full" onclick={handleAccept}>{m.privacy_policy_dialog_accept()}</Button
			>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>
