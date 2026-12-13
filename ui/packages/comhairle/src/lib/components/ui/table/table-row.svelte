<script lang="ts">
	import { cn, type WithElementRef } from '$lib/utils';
	import type { HTMLAttributes } from 'svelte/elements';

	type BaseProps = WithElementRef<HTMLAttributes<HTMLTableRowElement>>;
	type NonButtonProps = {
		as?: undefined;
	};
	type ButtonProps = {
		as: 'button';
		'aria-label': NonNullable<HTMLAttributes<HTMLTableRowElement>['aria-label']>;
		onclick: NonNullable<HTMLAttributes<HTMLTableRowElement>['onclick']>;
	};
	type Props = BaseProps & (NonButtonProps | ButtonProps);

	let {
		ref = $bindable(),
		class: className,
		children,
		as,
		onkeydown,
		...restProps
	}: Props = $props();

	function asButton(): HTMLAttributes<HTMLTableRowElement> {
		return {
			role: 'button',
			tabindex: 0
		};
	}

	function find(
		ref: HTMLElement | null | undefined,
		direction: 'next' | 'prev'
	): HTMLElement | null {
		if (!ref) {
			return null;
		}

		const sibling = (
			direction === 'next' ? ref.nextElementSibling : ref.previousElementSibling
		) as HTMLElement | null;

		if (sibling?.tabIndex !== undefined && sibling.tabIndex > -1) {
			return sibling;
		}

		return find(sibling, direction);
	}
</script>

<tr
	bind:this={ref}
	data-slot="table-row"
	class={cn(
		'hover:[&,&>svelte-css-wrapper]:[&>th,td]:bg-muted/50 focus-visible:[&,&>svelte-css-wrapper]:[&>th,td]:bg-muted/50 data-[state=selected]:bg-muted outline-red box-border border-b -outline-offset-2! transition-colors',
		as === 'button' && 'cursor-pointer',
		className
	)}
	{...as === 'button' ? asButton() : {}}
	onkeydown={(e) => {
		if (as === 'button') {
			if (e.key === 'Enter') ref?.click();
			if (e.key === 'ArrowUp') find(ref, 'prev')?.focus();
			if (e.key === 'ArrowDown') find(ref, 'next')?.focus();
		}
		onkeydown?.(e);
	}}
	{...restProps}
>
	{@render children?.()}
</tr>
