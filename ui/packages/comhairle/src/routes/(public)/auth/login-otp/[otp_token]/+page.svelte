<script lang="ts">
	import type { PageData } from './$types.js';
	import AuthLayout from '$lib/components/AuthLayout.svelte';
	import LiveRegion from '$lib/components/LiveRegion.svelte';
	import Spinner from '$lib/components/ui/spinner/spinner.svelte';
	import { onMount } from 'svelte';
	import Button from '$lib/components/ui/button/button.svelte';
	import { apiClient } from '@crownshy/api-client/client';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { key } from '$lib/utils/invalidationKey';
	import { tryCatchAsync } from '$lib/utils/errorHandling';
	import { m } from '$lib/paraglide/messages';

	let { data }: { data: PageData } = $props();
	const { backTo, jwt } = data;

	let failed = $state(false);

	async function attemptOtpLogin() {
		const login = await tryCatchAsync(() => apiClient.LoginOtpToken({ token: jwt }));
		if (login.err !== null) {
			failed = true;
			return;
		}
		await goto(resolve(backTo), { invalidate: [key('user')] });
	}

	onMount(() => {
		attemptOtpLogin();
	});
</script>

<svelte:head>
	<title>{m.login()} - Comhairle</title>
</svelte:head>

<AuthLayout>
	{#if !failed}
		<div class="flex h-full w-full flex-col items-center justify-center gap-4">
			<h1 class="sr-only">{m.signing_you_in()}</h1>
			<Spinner class="h-20 w-20" />
		</div>
	{:else}
		<LiveRegion kind="alert" class="flex flex-col gap-4">
			<h1 class="text-4xl font-semibold">{m.otp_link_failed_heading()}</h1>
			<p class="text-lg">{m.otp_link_failed_message()}</p>
		</LiveRegion>
		<Button class="mt-4" href={`/auth/login-otp/send?backTo=${encodeURIComponent(backTo)}`}>
			{m.otp_link_resend()}
		</Button>
	{/if}
</AuthLayout>
