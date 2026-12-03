<script lang="ts">
	import type { Snippet } from 'svelte';

	type Size = 'sm' | 'md' | 'lg' | 'xl';

	interface Props {
		children: Snippet;
		size?: Size;
		/** Lets a field point at this message with `aria-describedby`. */
		id?: string;
	}

	// Written out in full so Tailwind finds every class.
	const SIZE_CLASS: Record<Size, string> = {
		sm: 'text-sm',
		md: 'text-base',
		lg: 'text-lg',
		xl: 'text-xl'
	};

	let { children, size = 'md', id }: Props = $props();
</script>

<span {id} class="text-destructive font-semibold {SIZE_CLASS[size]}" role="alert">
	{@render children()}
</span>
