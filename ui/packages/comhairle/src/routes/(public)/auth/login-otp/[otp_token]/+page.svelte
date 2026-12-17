<script lang="ts">
	import type { PageData } from './$types.js';
	import AuthLayout from '$lib/components/AuthLayout.svelte';
	import Spinner from '$lib/components/ui/spinner/spinner.svelte';
	import { onMount } from 'svelte';
	import Button from '$lib/components/ui/button/button.svelte';
	import { apiClient } from '@crownshy/api-client/client';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { key } from '$lib/utils/invalidationKey';
	import { m } from '$lib/paraglide/messages';

	let { data }: { data: PageData } = $props();
	const { backTo, jwt } = data;

	let error = $state<string | null>(null);

	async function attemptOtpLogin() {
		try {
			await apiClient.LoginOtpToken({ token: jwt });

			await goto(resolve(backTo), { invalidate: [key('user')] });
		} catch (e) {
			console.error(e);
			error = m.login_otp_verify_failed();
		}
	}

	onMount(() => {
		attemptOtpLogin();
	});
</script>

<svelte:head>
	<title>{m.login_otp_page_title()} - Comhairle</title>
</svelte:head>

<AuthLayout>
	{#if !error}
		<div class="flex h-full w-full justify-center">
			<Spinner class="h-20 w-20" />
		</div>
	{:else}
		<div class="flex flex-col gap-4">
			<h1 class="text-4xl font-semibold">{m.login_otp_unable_to_verify()}</h1>
			<p class="text-lg">{error}</p>
			<Button href={`/auth/login-otp/send?backTo=${encodeURIComponent(backTo)}`}
				>{m.login_otp_resend_link()}</Button
			>
		</div>
	{/if}
</AuthLayout>
