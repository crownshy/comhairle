import type { StepStartsByHour } from '@crownshy/api-client/api';

export type Day = {
	label: string;
	dayNo: number;
};

export const WEEKDAYS: Day[] = [
	{ label: 'Mon', dayNo: 1 },
	{ label: 'Tue', dayNo: 2 },
	{ label: 'Wed', dayNo: 3 },
	{ label: 'Thu', dayNo: 4 },
	{ label: 'Fri', dayNo: 5 },
	{ label: 'Sat', dayNo: 6 },
	{ label: 'Sun', dayNo: 7 }
];

export type HourRange = {
	label: string;
	from: number;
	to: number;
};

export const HOUR_SLOTS: HourRange[] = [
	{ label: '6–9am', from: 6, to: 8 },
	{ label: '9–12pm', from: 9, to: 11 },
	{ label: '12–3pm', from: 12, to: 14 },
	{ label: '3–6pm', from: 15, to: 17 },
	{ label: '6–9pm', from: 18, to: 20 },
	{ label: '9-12am', from: 21, to: 23 }
];

/** Step starts summed into [slotIndex][dayIndex]. Hours outside every slot are left out */
export function slotCounts(
	starts: StepStartsByHour[],
	days: Day[],
	slots: HourRange[]
): number[][] {
	const grid = slots.map(() => days.map(() => 0));
	const dayIndexByCode = new Map(days.map((day, index) => [day.dayNo, index]));

	for (const { weekday, hour, count } of starts) {
		const dayIndex = dayIndexByCode.get(weekday);
		const slotIndex = slots.findIndex((slot) => hour >= slot.from && hour <= slot.to);

		if (dayIndex === undefined || slotIndex === -1) continue;

		grid[slotIndex][dayIndex] += count;
	}

	return grid;
}

export function busiestSlotLabel(grid: number[][], days: Day[], slots: HourRange[]): string {
	let busiest = { slotIndex: -1, dayIndex: -1, count: 0 };

	grid.forEach((row, slotIndex) =>
		row.forEach((count, dayIndex) => {
			if (count > busiest.count) busiest = { slotIndex, dayIndex, count };
		})
	);

	if (busiest.slotIndex === -1) return '';

	return `${days[busiest.dayIndex].label}, ${slots[busiest.slotIndex].label}`;
}
