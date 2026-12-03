<script lang="ts">
	import { Button } from '$lib/components/ui/button';
	import * as Tooltip from '$lib/components/ui/tooltip';
	import Icon from '@iconify/svelte';
	import { copy } from 'svelte-copy';
	import { fade } from 'svelte/transition';
	import { m } from '$lib/paraglide/messages';
	import { page } from '$app/state';
	import AuthGradient from '$lib/components/AuthGradient.svelte';
	import ComhairleLogo from '$lib/components/ComhairleLogo.svelte';
	import Download from '@lucide/svelte/icons/download';
	import { downloadTextFile } from '$lib/utils/downloadFile';
	import { backToFromUrl } from '$lib/utils/backTo';

	let { data } = $props();
	const backTo = backToFromUrl(page.url);

	let copied = $state(false);
	let copyTimeout: ReturnType<typeof setTimeout>;

	function onCopied() {
		copied = true;
		clearTimeout(copyTimeout);
		copyTimeout = setTimeout(() => (copied = false), 2000);
	}

	function downloadId() {
		downloadTextFile(
			'comhairle-guest-id.txt',
			m.guest_id_file_text({ guestCode: data?.user?.guestCode ?? '' })
		);
	}
</script>

<svelte:head>
	<title>Your Anonymous ID - Comhairle</title>
</svelte:head>

<div class="flex min-h-screen w-full flex-col">
	<AuthGradient showLogo={false} mode="full">
		<div class="flex flex-col items-center gap-5">
			<h1
				class="text-center text-lg leading-6 font-semibold text-white lg:text-2xl lg:leading-7"
			>
				{m.this_is_your_anonymous_id()}<br />{m.save_it_youll_need_it_to_log_in()}
			</h1>

			<Tooltip.Provider delayDuration={0}>
				<Tooltip.Root open={copied ? true : undefined}>
					<Tooltip.Trigger>
						{#snippet child({ props })}
							<button
								{...props}
								use:copy={{ text: data?.user?.guestCode ?? '', onCopy: onCopied }}
								class="group inline-flex cursor-pointer items-center gap-3 rounded-lg bg-white px-5 py-2 transition-all duration-200 hover:bg-white/90 hover:shadow-lg active:scale-[0.98] lg:gap-4 lg:px-8 lg:py-3"
							>
								<span
									class="text-center text-2xl leading-8 font-bold text-black select-all sm:text-3xl lg:text-5xl lg:leading-[52px]"
								>
									{data?.user?.guestCode}
								</span>
								<span class="sr-only">{m.thank_you_copy_id()}</span>
								<span
									class="text-black/40 transition-colors duration-200 group-hover:text-black/70"
									aria-hidden="true"
								>
									{#if copied}
										<span in:fade={{ duration: 150 }}>
											<Icon
												icon="solar:check-circle-bold"
												class="size-5 text-green-600 lg:size-7"
											/>
										</span>
									{:else}
										<span in:fade={{ duration: 150 }}>
											<Icon icon="solar:copy-bold" class="size-5 lg:size-7" />
										</span>
									{/if}
								</span>
							</button>
						{/snippet}
					</Tooltip.Trigger>
					<Tooltip.Content side="top" sideOffset={8}>
						{copied ? m.thank_you_id_copied() : m.thank_you_copy_id()}
					</Tooltip.Content>
				</Tooltip.Root>
			</Tooltip.Provider>
			<p class="sr-only" aria-live="polite">{copied ? m.thank_you_id_copied() : ''}</p>

			<div class="flex flex-row gap-2 sm:gap-3">
				<Button
					variant="default"
					size="lg"
					class="h-12  rounded-full px-7"
					onclick={downloadId}
				>
					<Download class="size-5" />
					Download
				</Button>
				<Button
					href={backTo}
					variant="outline"
					size="lg"
					class="hover:bg-background/70 h-12"
				>
					{m.continue_()}
				</Button>
			</div>

			<div class="flex flex-col items-center gap-2.5 pt-40 lg:pt-12">
				<ComhairleLogo href="/" logoSize="lg" color="text-white" />
				<p class="text-center text-2xl leading-7 font-semibold text-white">
					Understand. Contribute. Influence.
				</p>
			</div>
		</div>
	</AuthGradient>
</div>
