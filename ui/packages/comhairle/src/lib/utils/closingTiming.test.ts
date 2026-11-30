import { describe, expect, it } from 'vitest';
import { closingTiming, formatClosingTiming } from './closingTiming';

const NOW = new Date(2026, 10, 30, 15, 0);

function localDate(year: number, month: number, day: number, hour = 12): string {
	return new Date(year, month, day, hour).toISOString();
}

describe('closingTiming', () => {
	it('shows nothing without a close date', () => {
		expect(closingTiming(null, false, NOW)).toBeNull();
		expect(closingTiming(undefined, true, NOW)).toBeNull();
	});

	it('shows nothing for an unreadable date', () => {
		expect(closingTiming('not a date', false, NOW)).toBeNull();
	});

	it('counts calendar days, not 24 hour blocks', () => {
		expect(closingTiming(localDate(2026, 11, 1, 1), false, NOW)).toEqual({
			tense: 'closes',
			amount: 1,
			unit: 'day'
		});
	});

	it('closes today when the date is later today', () => {
		expect(closingTiming(localDate(2026, 10, 30, 23), false, NOW)).toEqual({
			tense: 'closes',
			amount: 0,
			unit: 'day'
		});
	});

	it('keeps counting in days for open conversations far ahead', () => {
		expect(closingTiming(localDate(2027, 2, 1), false, NOW)).toEqual({
			tense: 'closes',
			amount: 91,
			unit: 'day'
		});
	});

	it('shows nothing for a finished conversation whose close date is still ahead', () => {
		expect(closingTiming(localDate(2026, 11, 5), true, NOW)).toBeNull();
	});

	it('says closed for a past date, live or finished', () => {
		const expected = { tense: 'closed', amount: 3, unit: 'day' };
		expect(closingTiming(localDate(2026, 10, 27), true, NOW)).toEqual(expected);
		expect(closingTiming(localDate(2026, 10, 27), false, NOW)).toEqual(expected);
	});

	it('switches to months and years for older closes', () => {
		expect(closingTiming(localDate(2026, 9, 1), true, NOW)).toMatchObject({
			amount: 2,
			unit: 'month'
		});
		expect(closingTiming(localDate(2024, 10, 1), true, NOW)).toMatchObject({
			amount: 2,
			unit: 'year'
		});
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
