<script lang="ts">
	import * as Card from '$lib/components/ui/card';
	import { cn } from '$lib/utils';
	import type { StepStartsByHour } from '@crownshy/api-client/api';
	import type { Day, HourRange } from './heatmap';
	import { busiestSlotLabel, slotCounts } from './heatmap';

	type Props = {
		days: Day[];
		hourSlots: HourRange[];
		counts: StepStartsByHour[];
	};

	let { days, hourSlots, counts }: Props = $props();

	let grid = $derived(slotCounts(counts, days, hourSlots));
	let busiestLabel = $derived(busiestSlotLabel(grid, days, hourSlots));

	function shadeClass(count: number): string {
		if (count >= 25) return 'bg-primary text-primary-foreground';
		if (count >= 12) return 'bg-primary/70 text-primary-foreground';
		if (count >= 7) return 'bg-primary/35';
		if (count >= 3) return 'bg-primary/15';
		return 'bg-muted text-muted-foreground';
	}
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>When people take part</Card.Title>
		{#if busiestLabel}
			<Card.Description class="text-base">
				Busiest: <strong class="text-foreground">{busiestLabel}</strong>.
			</Card.Description>
		{/if}
	</Card.Header>
	<Card.Content class="overflow-x-auto">
		<!-- Days across the top, times of day down the side. counts stays [day][slot]. -->
		<table class="w-full min-w-[480px] border-separate border-spacing-1 text-sm">
			<thead>
				<tr>
					<th class="w-20"><span class="sr-only">Time of day</span></th>
					{#each days as day (day.dayNo)}
						<th scope="col" class="text-muted-foreground font-normal">{day.label}</th>
					{/each}
				</tr>
			</thead>
			<tbody>
				{#each hourSlots as slot, slotIndex (slot.label)}
					<tr>
						<th scope="row" class="text-left font-normal whitespace-nowrap"
							>{slot.label}</th
						>
						{#each days as day, dayIndex (day.dayNo)}
							{@const count = grid[slotIndex][dayIndex]}
							<td class={cn('h-9 rounded text-center', shadeClass(count))}>{count}</td
							>
						{/each}
					</tr>
				{/each}
			</tbody>
		</table>
	</Card.Content>
	<Card.Footer class="text-muted-foreground text-sm">
		Steps started in each slot since launch.
	</Card.Footer>
</Card.Root>
