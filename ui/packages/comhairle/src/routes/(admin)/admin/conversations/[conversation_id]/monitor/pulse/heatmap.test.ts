import { describe, it, expect } from 'vitest';
import type { StepStartsByHour } from '@crownshy/api-client/api';
import { HOUR_SLOTS, WEEKDAYS, slotCounts, type Day, type HourRange } from './heatmap';

const start = (weekday: number, hour: number, count = 1): StepStartsByHour => ({
	weekday,
	hour,
	count
});

const countsFor = (starts: StepStartsByHour[]) => slotCounts(starts, WEEKDAYS, HOUR_SLOTS);

// Indices into WEEKDAYS (columns) and HOUR_SLOTS (rows).
const MONDAY = 0;
const TUESDAY = 1;
const WEDNESDAY = 2;
const SUNDAY = 6;
const MORNING = 0; // 6–9am
const LATE_MORNING = 1; // 9am–12pm
const EVENING = 4; // 6–9pm
const LATE_EVENING = 5; // 9pm–12am

const total = (grid: number[][]) => grid.flat().reduce((sum, count) => sum + count, 0);

describe('slotCounts', () => {
	it('is a grid of zeros, one row per slot and one column per day, without starts', () => {
		const grid = countsFor([]);

		expect(grid).toHaveLength(HOUR_SLOTS.length);
		expect(grid.every((row) => row.length === WEEKDAYS.length)).toBe(true);
		expect(total(grid)).toBe(0);
	});

	it('adds up every hour in a slot', () => {
		const grid = countsFor([start(2, 18, 3), start(2, 19, 4), start(2, 20, 5)]);

		expect(grid[EVENING][TUESDAY]).toBe(12);
	});

	it('counts the first and last hour of a slot, and the next hour in the next slot', () => {
		const grid = countsFor([start(1, 6), start(1, 8), start(1, 9)]);

		expect(grid[MORNING][MONDAY]).toBe(2);
		expect(grid[LATE_MORNING][MONDAY]).toBe(1);
	});

	it('keeps the same hour on different days apart', () => {
		const grid = countsFor([start(1, 19, 2), start(3, 19, 5), start(7, 19, 1)]);

		expect(grid[EVENING][MONDAY]).toBe(2);
		expect(grid[EVENING][WEDNESDAY]).toBe(5);
		expect(grid[EVENING][SUNDAY]).toBe(1);
		expect(grid[EVENING][TUESDAY]).toBe(0);
	});

	it('counts the last hour of the day in the late evening slot', () => {
		expect(countsFor([start(7, 23, 4)])[LATE_EVENING][SUNDAY]).toBe(4);
	});

	it('leaves out hours that are in no slot', () => {
		const night = [0, 1, 2, 3, 4, 5].map((hour) => start(1, hour, 10));

		expect(total(countsFor(night))).toBe(0);
	});

	it('leaves out weekdays that are not shown', () => {
		const workingWeek: Day[] = WEEKDAYS.slice(0, 5);
		const grid = slotCounts(
			[start(5, 19, 2), start(6, 19, 7), start(0, 19, 1), start(8, 19, 1)],
			workingWeek,
			HOUR_SLOTS
		);

		expect(grid[EVENING]).toEqual([0, 0, 0, 0, 2]);
	});

	it('places days by their ISO number, not by position', () => {
		const sundayFirst: Day[] = [WEEKDAYS[6], ...WEEKDAYS.slice(0, 6)];
		const grid = slotCounts([start(7, 19, 3), start(1, 19, 1)], sundayFirst, HOUR_SLOTS);

		expect(grid[EVENING][0]).toBe(3);
		expect(grid[EVENING][1]).toBe(1);
	});

	it('buckets by whatever slots it is given', () => {
		const twoHourSlots: HourRange[] = [
			{ label: '6–8pm', from: 18, to: 19 },
			{ label: '8–10pm', from: 20, to: 21 }
		];
		const grid = slotCounts(
			[start(1, 18), start(1, 19), start(1, 20), start(1, 21), start(1, 22)],
			WEEKDAYS,
			twoHourSlots
		);

		expect(grid.map((row) => row[MONDAY])).toEqual([2, 2]);
	});

	it('counts an hour once, in the first slot, when slots overlap', () => {
		const overlapping: HourRange[] = [
			{ label: 'early', from: 6, to: 12 },
			{ label: 'late', from: 12, to: 18 }
		];
		const grid = slotCounts([start(1, 12, 5)], WEEKDAYS, overlapping);

		expect(grid.map((row) => row[MONDAY])).toEqual([5, 0]);
	});

	it('gives the same grid whatever order the rows arrive in', () => {
		const starts = [start(2, 18, 3), start(5, 7, 1), start(2, 20, 5), start(7, 23, 2)];

		expect(countsFor([...starts].reverse())).toEqual(countsFor(starts));
	});
});
