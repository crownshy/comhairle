<script lang="ts">
	import { Select, type Option } from '$lib/components/EasyForm';
	import { IsMobile } from '$lib/hooks/is-mobile.svelte';
	import QueryParams from '$lib/interfaces/QueryParams.svelte';
	import type { Snippet } from 'svelte';
	import Badge from './ui/badge/badge.svelte';

	type Props = {
		param: string;
		/** Use an empty value for an "All" badge, which clears the filter. */
		options: Option[];
		label: string;
		children?: Snippet<[label: string, isActive: boolean]>;
	};

	let { param, options, label, children }: Props = $props();

	const isMobile = new IsMobile();
</script>

<!-- Badges wrap awkwardly in a narrow column, so on phones they become a select that opens a sheet. -->
{#if !isMobile.current}
	<div role="group" aria-label={label}>
		<ul class="flex flex-wrap gap-2">
			{#each options as [value, badgeLabel] (value)}
				{@const isActive = value === (QueryParams.get(param) ?? '')}
				<li>
					<button
						role="radio"
						type="button"
						class="rounded-full"
						onclick={() =>
							QueryParams.set(param, isActive ? '' : value)
								.set('page', '1')
								.update()}
						aria-checked={isActive}
					>
						{#if children}
							{@render children(badgeLabel, isActive)}
						{:else}
							<Badge variant={isActive ? 'primary' : 'card'} size="sm">
								{badgeLabel}
							</Badge>
						{/if}
					</button>
				</li>
			{/each}
		</ul>
	</div>
{:else}
	<Select
		id="{param}-filter"
		name={param}
		question={label}
		{options}
		defaultSelected={(QueryParams.get(param) as string | undefined) ?? ''}
		onValueChange={(value) => QueryParams.set(param, value).set('page', '1').update()}
	/>
{/if}
