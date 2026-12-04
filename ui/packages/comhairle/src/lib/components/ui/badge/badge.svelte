<script lang="ts" module>
	import { type VariantProps, tv } from 'tailwind-variants';

	export const badgeVariants = tv({
		base: 'text-foreground font-semibold inline-flex items-center justify-center gap-1 rounded-full px-[0.95em] py-[0.2em] text-xs font-medium shadow-xs transition-[color,box-shadow] focus-visible:ring-ring/50 focus-visible:ring-[3px] [&>svg]:pointer-events-none [&>svg]:size-3',
		variants: {
			variant: {
				default: 'bg-primary/20',
				primary: 'bg-primary text-primary-foreground',
				secondary: 'bg-muted text-muted-foreground',
				draft: 'bg-muted',
				destructive: 'bg-destructive text-white outline-destructive',
				outline: 'bg-primary/20 text-base-foreground',
				card: 'bg-card text-card-foreground'
			}
		},
		defaultVariants: {
			variant: 'default'
		}
	});

	export type BadgeVariant = VariantProps<typeof badgeVariants>['variant'];
	export type BadgeColour =
		| 'red'
		| 'orange'
		| 'yellow'
		| 'green'
		| 'light-blue'
		| 'blue'
		| 'purple'
		| 'pink'
		| 'brown'
		| 'grey'
		| `custom:${string}`;
</script>

<script lang="ts">
	import type { HTMLAnchorAttributes } from 'svelte/elements';
	import { cn, type WithElementRef } from '$lib/utils.js';
	import { getFontSizeClass, type fontSize } from '$lib/types/font-size';

	type Props = Omit<WithElementRef<HTMLAnchorAttributes>, 'color'> & {
		variant?: BadgeVariant;
		color?: BadgeColour;
		size?: fontSize;
		selected?: boolean;
	};

	let {
		ref = $bindable(null),
		href,
		class: className,
		variant = 'default',
		color,
		size,
		selected,
		children,
		...restProps
	}: Props = $props();

	function getOklch(color: Props['color']): string {
		switch (color) {
			case 'red':
				// Red-500
				return 'oklch(63.7% 0.237 25.331)';
			case 'orange':
				// Orange-500
				return 'oklch(70.5% 0.213 47.604)';
			case 'yellow':
				// Amber-500
				return 'oklch(76.9% 0.188 70.08)';
			case 'green':
				// Emerald-500
				return 'oklch(69.6% 0.17 162.48)';
			case 'light-blue':
				return 'oklch(68.5% 0.169 237.323)';
			case 'blue':
				// Blue-500
				return 'oklch(62.3% 0.214 259.815)';
			case 'purple':
				// Violet-500
				return 'oklch(54.1% 0.281 293.009)';
			case 'pink':
				// Pink-500
				return 'oklch(65.6% 0.241 354.308)';
			case 'brown':
				// Taupe-500
				return 'oklch(54.7% 0.021 43.1)';
			case 'grey':
				// Stone-500
				return 'oklch(55.4% 0 none)';
			default:
				// Return grey if we can't parse the custom colour
				return color?.split(':')[1] ?? 'oklch(55.4% 0 none)';
		}
	}
</script>

<svelte:element
	this={href ? 'a' : 'span'}
	bind:this={ref}
	data-slot="badge"
	{href}
	class={cn(
		badgeVariants({ variant }),
		color && 'badge ',
		selected && 'selected',
		size && getFontSizeClass(size),
		className
	)}
	style:--color={getOklch(color)}
	{...restProps}
>
	{@render children?.()}
</svelte:element>

<style>
	.badge {
		--blended-color: oklch(from var(--color) l c h / 0.9);
		border: 2px solid transparent;
		color: color-mix(in oklch, var(--color) 90%, var(--color-foreground) 30%);
		background-color: oklch(from var(--color) l c h / 0.1);

		&.selected {
			border-color: var(--blended-color);
		}
	}
</style>
