<script lang="ts">
	import ConversationSummary from '$lib/components/ConversationSummary.svelte';
	import Button from '$lib/components/ui/button/button.svelte';
	import PrivacyPolicyDialog from '$lib/components/PrivacyPolicyDialog.svelte';
	import { m } from '$lib/paraglide/messages';

	import { loginOtpRedirectClient, signupOtpRedirect, signupGuestRedirect } from '$lib/urls.js';

	import { page } from '$app/state';
	import { apiClient } from '@crownshy/api-client/client';
	import { goto, invalidate } from '$app/navigation';
	import { key } from '$lib/utils/invalidationKey';
	import { env } from '$env/dynamic/public';
	import { onMount } from 'svelte';

	let loginType = $state<'automatic' | 'login'>('login');

	let privacyPolicyOpen = $state(false);

	const url = $derived(page.url);
	let { data } = $props();
	let { user, invite, conversation, error, workflows, eventId } = data;

	let pageTitle = $derived(
		conversation?.title
			? m.invite_page_title({ title: conversation.title })
			: m.invite_page_title_fallback()
	);

	let firstWorkflow = $derived(workflows[0]);
	let firstWorkflowPath = $derived(
		`/conversations/${conversation.id}/workflow/${firstWorkflow.id}/next`
	);

	const inviteHeading = $derived(env.PUBLIC_INVITE_HEADING_TEXT || m.invite_heading());

	function login() {
		loginOtpRedirectClient(url.pathname, m.invite_login_to_accept());
	}

	function create_account() {
		signupOtpRedirect(url.pathname, m.invite_signup_to_accept());
	}

	function take_part_guest() {
		signupGuestRedirect(url.pathname.toString(), m.invite_signup_to_accept());
	}

	function showGuestPrivacy() {
		loginType = 'automatic';
		privacyPolicyOpen = true;
	}

	function showUserPrivacy() {
		privacyPolicyOpen = true;
	}

	// The lint rule only accepts a bare resolve() call, so a path with the query string appended
	// can't satisfy it.
	function goToFirstWorkflow(invalidate: string[]) {
		// eslint-disable-next-line svelte/no-navigation-without-resolve
		return goto(firstWorkflowPath + url.search, { invalidate });
	}

	async function handlePrivacyPolicyAccept() {
		try {
			if (loginType === 'automatic') {
				await apiClient.SignupGuestUser(undefined, {});
				await acceptInvite();
				await goToFirstWorkflow([key('user'), key('public/participation')]);
			} else {
				await acceptInvite();
				await goToFirstWorkflow([key('public/participation')]);
			}
		} catch (e) {
			console.error(e);
		}
	}

	async function acceptInvite() {
		await apiClient.AcceptInvite(undefined, {
			params: { conversation_id: conversation!.id, invite_id: invite!.id }
		});
	}

	onMount(() => {
		if (!user && eventId) {
			invalidate(key('public/participation'));
		}
	});
</script>

<svelte:head>
	<title>{pageTitle} - Comhairle</title>
</svelte:head>

{#if invite}
	{#if eventId}
		<div class="mt-10 mb-20 flex flex-col items-center md:mb-0">
			<h1 class="mb-5 text-2xl font-bold">
				{m.invite_event_registered()}
			</h1>
			<Button href={`/conversations/${conversation.id}/events/${eventId}`}
				>{m.invite_view_event()}</Button
			>
		</div>
	{/if}

	{#if conversation && !eventId}
		<div class="mt-10 mb-20 md:mb-0">
			{#if conversation.isComplete}
				<div class="flex flex-col gap-4">
					<h1 class="text-xl font-bold">{m.conversation_closed_title()}</h1>
					<p>{m.conversation_closed_description()}</p>
					<Button href="/conversations">{m.conversation_closed_link()}</Button>
				</div>
			{:else}
				<h1 class="mb-5 text-2xl font-bold">
					{inviteHeading}
				</h1>
				<ConversationSummary {conversation}>
					{#if !user && invite.loginBehaviour === 'manual' && firstWorkflow.autoLogin === false}
						<p class="mb-5">{m.invite_join_prompt()}</p>
						{#if !user && typeof invite.inviteType !== 'string' && 'email' in invite.inviteType && invite.inviteType.email}
							<div class="mb-5 flex flex-row gap-2">
								<Button onclick={login}>{m.login()}</Button>
								<Button onclick={create_account}>{m.create_an_account()}</Button>
							</div>
							<p>
								{m.invite_using_email_account()}
								<span class="font-bold">{invite.inviteType.email}</span>
							</p>
						{:else}
							<div class="flex flex-col gap-2">
								<Button onclick={login}>{m.login()}</Button>
								<Button onclick={create_account}>{m.create_an_account()}</Button>
								<Button onclick={take_part_guest}
									>{m.invite_take_part_as_guest()}</Button
								>
							</div>
						{/if}
					{/if}

					{#if user}
						<Button onclick={showUserPrivacy}
							>{conversation.callToAction || m.join_the_conversation()}</Button
						>
					{/if}

					<!-- Temporarily check for `auto_create_annon` for backwards support after rename migration -->
					{#if !user && (invite.loginBehaviour === 'auto_create_annon' || invite.loginBehaviour === 'auto_create_guest' || firstWorkflow.autoLogin)}
						<Button onclick={showGuestPrivacy}
							>{conversation.callToAction || m.join_the_conversation()}</Button
						>
					{/if}
				</ConversationSummary>
			{/if}
		</div>
	{/if}
{/if}

{#if error !== undefined}
	<div class="flex h-full flex-col items-center align-middle">
		<div class="my-auto text-center">
			{#if error == 'Invite does not match logged in user'}
				<h1>{m.invite_wrong_user_title()}</h1>
				<p>
					{m.invite_wrong_user_body()}
				</p>
			{:else if error == 'This invite has expired'}
				<h1>{m.invite_expired_title()}</h1>
			{:else}
				<h1>{m.invite_unusable_title()}</h1>
				<p>{m.invite_unusable_description()}</p>
			{/if}
			<Button class="mt-10" href="/conversations">{m.conversation_closed_link()}</Button>
		</div>
	</div>
{/if}

<PrivacyPolicyDialog
	{conversation}
	bind:open={privacyPolicyOpen}
	onAccept={handlePrivacyPolicyAccept}
/>
