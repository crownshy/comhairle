<script lang="ts" module>
	export const SPECIAL_CATEGORY_ID = 'special-category';
	export const SPECIAL_CATEGORY_NAME = 'Special category';
</script>

<script lang="ts">
	import Badge from '$lib/components/ui/badge/badge.svelte';
	import type { BadgeColour } from '$lib/components/ui/badge';
	import type { Snippet } from 'svelte';

	type Props = {
		tag: string;
		selected?: boolean;
		children?: Snippet<[tag: string]>;
	};

	let { tag, selected, children }: Props = $props();

	export function getTagColour(tag: string | undefined): BadgeColour {
		switch (tag) {
			case SPECIAL_CATEGORY_NAME:
				return 'red';
			case 'Custom':
			default:
				return 'grey';
		}
	}
</script>

<Badge color={getTagColour(tag)} {selected}>
	{#if children}
		{@render children(tag)}
	{:else}
		{tag}
	{/if}
</Badge>
