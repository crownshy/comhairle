<script lang="ts">
	import Button from '$lib/components/ui/button/button.svelte';
	import { Input } from '$lib/components/ui/input';
	import { Spinner } from '$lib/components/ui/spinner';
	import { m } from '$lib/paraglide/messages';
	import { notifications } from '$lib/notifications.svelte.js';
	import { goto, invalidate } from '$app/navigation';
	import { apiClient } from '@crownshy/api-client/client';
	import ConversationIntro from '$lib/components/ConversationIntro.svelte';
	import PrivacyPolicyDialog from '$lib/components/PrivacyPolicyDialog.svelte';
	import { key } from '$lib/utils/invalidationKey.js';
	import { scrollBehavior } from '$lib/utils/reducedMotion';
	import { tryCatchAsync } from '$lib/utils/errorHandling';
	import { HttpStatus } from '$lib/utils/constants';
	import type { ApiError } from '@crownshy/api-client/api';
	import { pendingWork } from '$lib/stores/pendingWork.svelte';
	import { publicReportUrl } from '$lib/utils/conversationLanding';
	import * as Accordion from '$lib/components/ui/accordion';
	import ContentRenderer from '$lib/components/RichTextEditor/ContentRenderer/ContentRenderer.svelte';
	import ArrowRight from '@lucide/svelte/icons/arrow-right';
	import { focusOnScreenChange } from '$lib/utils/focusOnScreenChange';
	import ErrorMessage from '$lib/components/ErrorMessage.svelte';

	let { data } = $props();
	let conversation = $derived(data.conversation);
	let workflows = $derived(data.workflows);
	let participation = $derived(data.participation);
	let preview = $derived(data.preview);
	let user = $derived(data.user);
	let reportPublished = $derived(data.reportPublished);
	let pageTitle = $derived(conversation?.title ?? m.conversation_landing_title_fallback());

	// The main action is the biggest thing on the page, so people see straight away how to start.
	const MAIN_ACTION_CLASS = 'h-14 w-full gap-2 rounded-full px-8 text-lg font-bold md:w-auto';
	const SECONDARY_ACTION_CLASS = 'h-14 w-full rounded-full px-8 text-lg md:w-auto';

	let reportHref = $derived(publicReportUrl(conversation));

	// The sticky bar goes away once the join bar is in view, so focus moves with the scroll
	// rather than dropping back to the top of the page.
	function scrollToJoin() {
		const join = document.getElementById('join');
		join?.scrollIntoView({ behavior: scrollBehavior(), block: 'start' });
		join?.querySelector<HTMLElement>('button, input, a[href]')?.focus({ preventScroll: true });
	}

	const EMAIL_ERROR_ID = 'join-email-error';
	const GUEST_ERROR_ID = 'join-guest-error';

	let privacyPolicyOpen = $state(false);
	let isSubmitting = $state(false);

	let emailStep = $state<'closed' | 'email' | 'code'>('closed');
	let emailValue = $state('');
	let codeValue = $state('');
	let emailError = $state<string | null>(null);
	let codeResent = $state(false);

	let guestStep = $state<'closed' | 'choice' | 'code'>('closed');
	let guestCodeValue = $state('');
	let guestError = $state<string | null>(null);

	function handleJoin() {
		if (isSubmitting) return;
		isSubmitting = true;
		if (conversation.shortPrivacyPolicy) {
			privacyPolicyOpen = true;
		} else {
			doJoin();
		}
	}

	// Joining is API calls and then a page load. Both are awaited so the progress bar stays
	// up until the step page has loaded.
	async function doJoin() {
		pendingWork.start();
		const joined = await tryCatchAsync<void, ApiError>(() =>
			!user && joinsAnonymously ? registerGuestUserSignupAndRedirect() : registerUser()
		);
		pendingWork.stop();

		if (joined.err !== null) {
			notifications.send({
				message: m.conversation_landing_join_failed(),
				priority: 'ERROR'
			});
			isSubmitting = false;
		}
	}

	// Someone signing back in may already be part of this conversation, so send them back
	// into it rather than registering them a second time.
	function joinOrReturn() {
		if (participation) {
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- built from the conversation slug
			goto(returnPath);
		} else {
			handleJoin();
		}
	}

	function handlePrivacyPolicyDismiss() {
		isSubmitting = false;
	}

	let firstWorkflow = $derived(workflows[0]);
	// Someone sent a preview link has no account and no reason to make one, so a preview
	// always offers the one-click anonymous join, whatever the conversation's own setting.
	let joinsAnonymously = $derived(firstWorkflow.autoLogin || preview);

	let firstWorkflowPath = $derived(
		`/conversations/${conversation.slug}${preview ? '/preview' : ''}/workflow/${firstWorkflow.id}/next`
	);
	const returnPath = $derived(
		`/conversations/${conversation.slug}${preview ? '/preview' : ''}/workflow/${firstWorkflow.id}/return`
	);

	// Register a new guest user, sign them up for
	// the workflow and redirect to it
	async function registerGuestUserSignupAndRedirect() {
		await apiClient.SignupGuestUser(undefined, {});

		await apiClient.RegisterUserForConversationWorkflow(undefined, {
			params: { conversation_id: data.conversation.id, workflow_id: firstWorkflow.id }
		});

		// eslint-disable-next-line svelte/no-navigation-without-resolve -- built from the conversation slug
		await goto(firstWorkflowPath, { invalidate: [key('user'), key('public/conversation')] });
	}

	function openGuestChoice() {
		guestStep = 'choice';
		guestError = null;
	}

	function openGuestCodeStep() {
		guestStep = 'code';
		guestError = null;
	}

	function handleNewGuestJoin() {
		if (isSubmitting) return;
		isSubmitting = true;
		doNewGuestJoin();
	}

	async function doNewGuestJoin() {
		const result = await tryCatchAsync<unknown, ApiError>(() =>
			apiClient.SignupGuestUser(undefined, {})
		);
		if (result.err !== null) {
			notifications.send({
				message: m.conversation_landing_guest_join_failed(),
				priority: 'ERROR'
			});
			isSubmitting = false;
			return;
		}
		await invalidate(key('user'));
		isSubmitting = false;
		guestStep = 'closed';
		handleJoin();
	}

	async function submitGuestCode() {
		if (!guestCodeValue || isSubmitting) return;
		isSubmitting = true;
		guestError = null;

		const result = await tryCatchAsync<unknown, ApiError>(() =>
			apiClient.LoginGuestUser({ guest_code: guestCodeValue })
		);

		if (result.err !== null) {
			guestError = m.conversation_landing_invalid_guest_id();
			isSubmitting = false;
			return;
		}

		await invalidate(key('user'));
		isSubmitting = false;
		guestStep = 'closed';
		joinOrReturn();
	}

	function openEmailStep() {
		emailStep = 'email';
		emailError = null;
	}

	async function submitEmail() {
		if (!emailValue || isSubmitting) return;
		isSubmitting = true;
		emailError = null;

		const createOtp = await tryCatchAsync<void, ApiError>(() =>
			apiClient.CreateOtp({ email: emailValue })
		);

		if (createOtp.err !== null) {
			if (createOtp.err.status === HttpStatus.NotFound) {
				const signup = await tryCatchAsync<unknown, ApiError>(() =>
					apiClient.SignupOtp({ email: emailValue })
				);
				if (signup.err !== null) {
					emailError =
						signup.err.status === HttpStatus.TooManyRequests
							? m.conversation_landing_too_many_attempts()
							: m.conversation_landing_email_signup_failed();
					isSubmitting = false;
					return;
				}
				await invalidate(key('user'));
				isSubmitting = false;
				emailStep = 'closed';
				handleJoin();
				return;
			}

			emailError =
				createOtp.err.status === HttpStatus.TooManyRequests
					? m.conversation_landing_too_many_attempts()
					: m.conversation_landing_otp_send_failed();
			isSubmitting = false;
			return;
		}

		isSubmitting = false;
		emailStep = 'code';
	}

	async function resendCode() {
		if (isSubmitting) return;
		isSubmitting = true;
		emailError = null;
		codeResent = false;

		const result = await tryCatchAsync<void, ApiError>(() =>
			apiClient.CreateOtp({ email: emailValue })
		);

		isSubmitting = false;
		if (result.err !== null) {
			emailError =
				result.err.status === HttpStatus.TooManyRequests
					? m.conversation_landing_too_many_attempts()
					: m.conversation_landing_otp_send_failed();
			return;
		}
		codeResent = true;
	}

	function changeEmail() {
		codeValue = '';
		emailError = null;
		codeResent = false;
		emailStep = 'email';
	}

	async function submitCode() {
		if (!codeValue || isSubmitting) return;
		isSubmitting = true;
		emailError = null;

		const result = await tryCatchAsync<unknown, ApiError>(() =>
			apiClient.LoginOtpUser({ email: emailValue, code: codeValue })
		);

		if (result.err !== null) {
			emailError =
				result.err.status === HttpStatus.TooManyRequests
					? m.conversation_landing_too_many_attempts()
					: m.conversation_landing_invalid_code();
			isSubmitting = false;
			return;
		}

		await invalidate(key('user'));
		isSubmitting = false;
		emailStep = 'closed';
		joinOrReturn();
	}

	async function registerUser() {
		await apiClient.RegisterUserForConversationWorkflow(undefined, {
			params: { conversation_id: data.conversation.id, workflow_id: firstWorkflow.id }
		});

		notifications.addFlash({
			message: m.conversation_landing_joined_flash({ title: conversation.title })
		});

		// eslint-disable-next-line svelte/no-navigation-without-resolve -- built from the conversation slug
		await goto(firstWorkflowPath);
	}
</script>

<!-- Phones get the main action again in a bar at the bottom once the join bar scrolls away.
	One-step actions run from there; the email and guest steps need the join bar, so it scrolls back. -->
{#snippet StickyAction()}
	{#if user && participation}
		<Button
			class="h-12 grow rounded-full text-lg font-bold"
			variant="primaryDark"
			href={returnPath}>{conversation.callToAction || m.jump_back_in()}</Button
		>
	{:else if user || joinsAnonymously}
		<Button
			class="h-12 grow rounded-full text-lg font-bold"
			onclick={handleJoin}
			disabled={isSubmitting}
		>
			{conversation.callToAction || m.join_the_conversation()}
		</Button>
	{:else}
		<Button class="h-12 grow rounded-full text-lg font-bold" onclick={scrollToJoin}>
			{m.join_the_conversation()}
		</Button>
	{/if}
{/snippet}

<svelte:head>
	<title>{pageTitle} - Comhairle</title>
</svelte:head>

<div class="pb-10">
	{#if conversation}
		{#if conversation.isComplete}
			<ConversationIntro {conversation} {reportPublished}>
				{#if reportPublished}
					<Button class={MAIN_ACTION_CLASS} href={reportHref}>
						{m.conversation_read_report()}
						<ArrowRight class="size-5" />
					</Button>
				{/if}
			</ConversationIntro>
		{:else}
			<ConversationIntro {conversation} {StickyAction}>
				{#if user}
					{#if participation}
						<Button class={MAIN_ACTION_CLASS} variant="primaryDark" href={returnPath}
							>{conversation.callToAction || m.jump_back_in()}</Button
						>
					{:else}
						<Button
							class={MAIN_ACTION_CLASS}
							onclick={handleJoin}
							disabled={isSubmitting}
						>
							{#if isSubmitting}
								<Spinner class="mr-2 size-4" />
							{/if}
							{conversation.callToAction || m.join_the_conversation()}
						</Button>
					{/if}
				{:else if joinsAnonymously}
					<Button class={MAIN_ACTION_CLASS} onclick={handleJoin} disabled={isSubmitting}>
						{#if isSubmitting}
							<Spinner class="mr-2 size-4" />
						{/if}
						{conversation.callToAction || m.join_the_conversation()}
					</Button>
				{:else if emailStep === 'email'}
					<form
						class="mt-5 flex w-full flex-col gap-2 md:w-fit"
						onsubmit={(e) => {
							e.preventDefault();
							submitEmail();
						}}
					>
						<Input
							type="email"
							autocomplete="email"
							aria-label={m.enter_your_email()}
							placeholder={m.enter_your_email()}
							bind:value={emailValue}
							required
							disabled={isSubmitting}
							aria-invalid={emailError !== null}
							aria-describedby={emailError ? EMAIL_ERROR_ID : undefined}
							{@attach focusOnScreenChange}
						/>
						{#if emailError}
							<ErrorMessage id={EMAIL_ERROR_ID} size="sm">
								{emailError}
							</ErrorMessage>
						{/if}
						<Button type="submit" disabled={isSubmitting}>
							{#if isSubmitting}
								<Spinner class="mr-2 size-4" />
							{/if}
							{m.continue_button()}
						</Button>
					</form>
				{:else if emailStep === 'code'}
					<form
						class="mt-5 flex w-full flex-col gap-2 md:w-fit"
						onsubmit={(e) => {
							e.preventDefault();
							submitCode();
						}}
					>
						<h2
							class="text-lg font-semibold outline-none"
							tabindex="-1"
							{@attach focusOnScreenChange}
						>
							{m.check_your_email()}
						</h2>
						<p class="text-muted-foreground max-w-prose text-base">
							{m.otp_sent_to_email({ email: emailValue })}
						</p>
						<Input
							aria-label={m.otp_placeholder()}
							placeholder={m.otp_placeholder()}
							bind:value={codeValue}
							autocomplete="one-time-code"
							required
							disabled={isSubmitting}
							aria-invalid={emailError !== null}
							aria-describedby={emailError ? EMAIL_ERROR_ID : undefined}
						/>
						{#if emailError}
							<ErrorMessage id={EMAIL_ERROR_ID} size="sm">
								{emailError}
							</ErrorMessage>
						{:else if codeResent}
							<p class="text-base" role="status">{m.otp_resent()}</p>
						{/if}
						<Button type="submit" disabled={isSubmitting}>
							{#if isSubmitting}
								<Spinner class="mr-2 size-4" />
							{/if}
							{m.verify_code()}
						</Button>
						<p class="text-muted-foreground text-base">
							{m.resend_otp()}
							<button
								type="button"
								class="text-primary underline"
								onclick={resendCode}
								disabled={isSubmitting}
							>
								{m.send_again()}
							</button>
						</p>
						<button
							type="button"
							class="text-primary self-start text-base underline"
							onclick={changeEmail}
							disabled={isSubmitting}
						>
							{m.use_a_different_email()}
						</button>
					</form>
				{:else if guestStep === 'choice'}
					<div class="mt-5 flex w-full flex-col gap-2 md:w-fit">
						<Button
							onclick={handleNewGuestJoin}
							disabled={isSubmitting}
							{@attach focusOnScreenChange}
						>
							{#if isSubmitting}
								<Spinner class="mr-2 size-4" />
							{/if}
							{m.start_as_new_guest()}
						</Button>
						<Button
							variant="outline"
							onclick={openGuestCodeStep}
							disabled={isSubmitting}
						>
							{m.have_a_guest_code()}
						</Button>
					</div>
				{:else if guestStep === 'code'}
					<form
						class="mt-5 flex w-full flex-col gap-2 md:w-fit"
						onsubmit={(e) => {
							e.preventDefault();
							submitGuestCode();
						}}
					>
						<Input
							aria-label={m.anonymous_id()}
							placeholder={m.anonymous_id()}
							bind:value={guestCodeValue}
							required
							disabled={isSubmitting}
							aria-invalid={guestError !== null}
							aria-describedby={guestError ? GUEST_ERROR_ID : undefined}
							{@attach focusOnScreenChange}
						/>
						{#if guestError}
							<ErrorMessage id={GUEST_ERROR_ID} size="sm">
								{guestError}
							</ErrorMessage>
						{/if}
						<Button type="submit" disabled={isSubmitting}>
							{#if isSubmitting}
								<Spinner class="mr-2 size-4" />
							{/if}
							{m.continue_with_guest_code()}
						</Button>
					</form>
				{:else}
					<Button
						class={MAIN_ACTION_CLASS}
						onclick={openEmailStep}
						disabled={isSubmitting}
					>
						{m.continue_with_email()}
					</Button>
					<Button
						class={SECONDARY_ACTION_CLASS}
						variant="outline"
						onclick={openGuestChoice}
						disabled={isSubmitting}
					>
						{m.join_as_guest()}
					</Button>
				{/if}
			</ConversationIntro>

			{#if conversation.faqs}
				<div class="mx-auto w-full max-w-3xl px-4 pt-10 md:px-0">
					<Accordion.Root type="multiple" class="border-border border-t">
						<Accordion.Item value="faqs">
							<Accordion.Trigger class="text-lg font-bold">
								{m.conversation_questions_and_answers()}
							</Accordion.Trigger>
							<Accordion.Content class="text-base">
								<ContentRenderer
									content={conversation.faqs}
									availableDocuments={data.availableDocuments}
									conversationId={conversation.id}
								/>
							</Accordion.Content>
						</Accordion.Item>
					</Accordion.Root>
				</div>
			{/if}

			<PrivacyPolicyDialog
				{conversation}
				availableDocuments={data.availableDocuments}
				bind:open={privacyPolicyOpen}
				onAccept={doJoin}
				onDismiss={handlePrivacyPolicyDismiss}
			/>
		{/if}
	{:else}
		<h1 class="mx-auto max-w-3xl px-4 pt-10">{m.conversation_landing_not_found()}</h1>
	{/if}
</div>
