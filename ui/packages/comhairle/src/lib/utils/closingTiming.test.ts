import { describe, expect, it } from 'vitest';
import { closingTiming, formatClosingTiming } from './closingTiming';
import { PLATFORM_TIME_ZONE } from './date-time';

const NOW = new Date('2026-11-30T15:00:00Z');

function timing(closeDate: string | null | undefined, isComplete: boolean, now = NOW) {
	return closingTiming(closeDate, isComplete, now, PLATFORM_TIME_ZONE);
}

describe('closingTiming', () => {
	it('shows nothing without a close date', () => {
		expect(timing(null, false)).toBeNull();
		expect(timing(undefined, true)).toBeNull();
	});

	it('shows nothing for an unreadable date', () => {
		expect(timing('not a date', false)).toBeNull();
	});

	it('counts calendar days, not 24 hour blocks', () => {
		expect(timing('2026-12-01T01:00:00Z', false)).toEqual({
			tense: 'closes',
			amount: 1,
			unit: 'day'
		});
	});

	it('closes today when the close time is later today', () => {
		expect(timing('2026-11-30T23:00:00Z', false)).toEqual({
			tense: 'closes',
			amount: 0,
			unit: 'day'
		});
	});

	it('keeps counting in days for open conversations far ahead', () => {
		expect(timing('2027-03-01T12:00:00Z', false)).toEqual({
			tense: 'closes',
			amount: 91,
			unit: 'day'
		});
	});

	it('counts days in the given time zone, not UTC', () => {
		const summerNoon = new Date('2026-07-01T12:00:00Z');
		// 23:30 UTC is 00:30 the next day in London during British Summer Time.
		expect(timing('2026-07-01T23:30:00Z', false, summerNoon)).toMatchObject({ amount: 1 });
	});

	it('shows nothing for an open conversation past its close time', () => {
		expect(timing('2026-11-30T09:00:00Z', false)).toBeNull();
		expect(timing('2026-11-27T12:00:00Z', false)).toBeNull();
	});

	it('shows nothing for a finished conversation whose close time is still ahead', () => {
		expect(timing('2026-11-30T23:00:00Z', true)).toBeNull();
		expect(timing('2026-12-05T12:00:00Z', true)).toBeNull();
	});

	it('says closed for a finished conversation past its close time', () => {
		expect(timing('2026-11-27T12:00:00Z', true)).toEqual({
			tense: 'closed',
			amount: 3,
			unit: 'day'
		});
		expect(timing('2026-11-30T09:00:00Z', true)).toEqual({
			tense: 'closed',
			amount: 0,
			unit: 'day'
		});
	});

	it('switches to whole calendar months and years for older closes', () => {
		expect(timing('2026-10-30T12:00:00Z', true)).toMatchObject({ amount: 1, unit: 'month' });
		expect(timing('2026-09-01T12:00:00Z', true)).toMatchObject({ amount: 2, unit: 'month' });
		expect(timing('2024-11-01T12:00:00Z', true)).toMatchObject({ amount: 2, unit: 'year' });
	});

	it('keeps counting days until a full calendar month has passed', () => {
		expect(timing('2026-10-31T12:00:00Z', true)).toMatchObject({ amount: 30, unit: 'day' });
	});

	it('says one year, not twelve months, from a year back', () => {
		expect(timing('2025-12-05T12:00:00Z', true)).toMatchObject({ amount: 11, unit: 'month' });
		expect(timing('2025-11-30T12:00:00Z', true)).toMatchObject({ amount: 1, unit: 'year' });
	});
});

describe('formatClosingTiming', () => {
	it('uses words for today and tomorrow', () => {
		expect(formatClosingTiming({ tense: 'closes', amount: 0, unit: 'day' }, 'en')).toBe(
			'today'
		);
		expect(formatClosingTiming({ tense: 'closes', amount: 1, unit: 'day' }, 'en')).toBe(
			'tomorrow'
		);
	});

	it('reads forwards for closes and backwards for closed', () => {
		expect(formatClosingTiming({ tense: 'closes', amount: 5, unit: 'day' }, 'en')).toBe(
			'in 5 days'
		);
		expect(formatClosingTiming({ tense: 'closed', amount: 3, unit: 'month' }, 'en')).toBe(
			'3 months ago'
		);
	});
});
