<script lang="ts">
	import { resolve } from '$app/paths';
	import type { Component, Snippet } from 'svelte';
	import BellRing from '@lucide/svelte/icons/bell-ring';
	import UserRound from '@lucide/svelte/icons/user-round';
	import type { IconProps } from '@lucide/svelte';
	import { page } from '$app/state';

	interface Props {
		children: Snippet;
	}

	let { children }: Props = $props();
</script>

<svelte:head>
	<title>Settings - Comhairle</title>
</svelte:head>

{#snippet MenuItem(Icon: Component<IconProps>, label: string, href: 'profile' | 'notifications')}
	{@const active = page.url.pathname.endsWith(href)}
	<li>
		<a
			class="mb-3 flex items-center gap-2 rounded-full p-2 pr-5 pl-3 transition-colors {active
				? 'bg-primary/30'
				: 'hover:bg-slate-500/30'}"
			href={resolve(`/(public)/settings/${href}`)}
			aria-current={active ? 'page' : undefined}
		>
			<Icon
				class="size-8 rounded-full p-2 {active ? 'bg-primary' : 'bg-slate-500'}"
				aria-hidden="true"
			/>
			<span class="text-l font-bold">{label}</span>
		</a>
	</li>
{/snippet}

<section class="my-10 grid grid-cols-1 gap-8 md:grid-cols-[auto_1fr] md:gap-12">
	<nav aria-labelledby="settings-nav-title">
		<span id="settings-nav-title" class="text-base font-semibold">Settings</span>
		<ul class="mt-5">
			{@render MenuItem(UserRound, 'Your profile', 'profile')}
			{@render MenuItem(BellRing, 'Notifications', 'notifications')}
		</ul>
	</nav>
	<div class="bg-card rounded-lg p-6">
		{@render children()}
	</div>
</section>
