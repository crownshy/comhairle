<script lang="ts">
	import { cn, type WithElementRef } from '$lib/utils';
	import type { HTMLTdAttributes } from 'svelte/elements';

	type BaseProps = WithElementRef<HTMLTdAttributes>;

	type Props = BaseProps &
		(
			| {
					truncate: number;
					title: string;
			  }
			| { truncate?: undefined; title?: undefined }
		);

	let {
		ref = $bindable(null),
		class: className,
		children,
		truncate,
		...restProps
	}: Props = $props();
</script>

<td
	bind:this={ref}
	data-slot="table-cell"
	class={cn(
		'w-0.5 border-spacing-8 bg-clip-padding py-4 pr-15 pl-2 align-middle whitespace-nowrap first:pl-5 last:w-auto last:pr-5 [&:has([role=checkbox])]:pr-0',
		className
	)}
	{...restProps}
>
	{#if truncate}
		<div class="truncate" style:width="{truncate}ch">
			{@render children?.()}
		</div>
	{:else}
		{@render children?.()}
	{/if}
</td>
