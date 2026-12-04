<script lang="ts">
	import { page } from '$app/state';
	import Button from '$lib/components/ui/button/button.svelte';
	import ArrowLeft from '@lucide/svelte/icons/arrow-left';

	let status = $derived(page.status);
	let message = $derived(page.error?.message ?? 'Something went wrong');
	let title = $derived(status === 404 ? 'Page not found' : 'Something went wrong');
</script>

<svelte:head>
	<title>{title} - Comhairle</title>
</svelte:head>

<div class="relative flex min-h-[60vh] flex-col items-center justify-center overflow-hidden py-24">
	{#if status === 404}
		<span
			aria-hidden="true"
			class="text-primary/10 pointer-events-none absolute hidden text-[500px] leading-none font-bold select-none md:block"
		>
			404
		</span>
		<span
			aria-hidden="true"
			class="text-primary/15 relative mb-4 block text-8xl leading-none font-bold select-none md:hidden"
		>
			404
		</span>
	{/if}

	<div class="relative z-10 flex max-w-[640px] flex-col items-center gap-8 text-center">
		<div class="flex flex-col gap-2">
			<h1 class="text-foreground text-3xl font-semibold">
				{title}
			</h1>
			<p class="text-muted-foreground text-lg font-semibold">
				{#if status === 404}
					Oops! The page you are looking for does not exist. It might have been moved or
					deleted.
				{:else}
					{message}
				{/if}
			</p>
		</div>

		<Button href="/" variant="primaryDark" size="lg" class="h-auto gap-2 px-6 py-4 text-lg">
			<ArrowLeft class="size-5" aria-hidden="true" />
			Back to homepage
		</Button>
	</div>
</div>
