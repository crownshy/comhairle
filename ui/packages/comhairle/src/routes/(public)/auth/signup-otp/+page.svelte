<script lang="ts">
	import type { PageData } from './$types.js';
	import SignupOtpForm from './signup-otp-form.svelte';
	import AuthLayout from '$lib/components/AuthLayout.svelte';
	import { m } from '$lib/paraglide/messages';

	let { data }: { data: PageData } = $props();
</script>

<svelte:head>
	<title>{m.sign_up()} - Comhairle</title>
</svelte:head>

<AuthLayout>
	<SignupOtpForm backTo={data.backTo} />
</AuthLayout>
