import { fromDate, toCalendarDate } from '@internationalized/date';

export type ClosingTiming = {
	tense: 'closes' | 'closed';
	amount: number;
	unit: 'day' | 'month' | 'year';
};

const DAYS_PER_MONTH = 30;
const DAYS_PER_YEAR = 365;

/** Whole calendar days from `now` to `date` in `timeZone`, negative when `date` is in the past. */
function calendarDaysBetween(now: Date, date: Date, timeZone: string): number {
	const today = toCalendarDate(fromDate(now, timeZone));
	return toCalendarDate(fromDate(date, timeZone)).compare(today);
}

function largestUnit(days: number): Pick<ClosingTiming, 'amount' | 'unit'> {
	if (days >= DAYS_PER_YEAR) return { amount: Math.floor(days / DAYS_PER_YEAR), unit: 'year' };
	if (days >= DAYS_PER_MONTH) return { amount: Math.floor(days / DAYS_PER_MONTH), unit: 'month' };
	return { amount: days, unit: 'day' };
}

/**
 * When a conversation closes, for the card meta row. Open conversations count in days, as in
 * the design; closed ones switch to months or years so an old one doesn't read "Closed 400
 * days ago". The close date is only a plan (nothing closes a conversation when it passes), so
 * the label shows nothing when the date and `isComplete` disagree. Days are counted in
 * `timeZone` so the server render and the browser agree on "today".
 */
export function closingTiming(
	closeDate: string | null | undefined,
	isComplete: boolean,
	now: Date,
	timeZone: string
): ClosingTiming | null {
	if (!closeDate) return null;
	const date = new Date(closeDate);
	if (Number.isNaN(date.getTime())) return null;

	const hasPassed = date.getTime() <= now.getTime();
	if (hasPassed !== isComplete) return null;

	const days = calendarDaysBetween(now, date, timeZone);
	if (!hasPassed) return { tense: 'closes', amount: days, unit: 'day' };
	return { tense: 'closed', ...largestUnit(Math.abs(days)) };
}

/** "in 5 days", "tomorrow", "today", "3 months ago", in the given locale. */
export function formatClosingTiming(timing: ClosingTiming, locale: string): string {
	const signedAmount = timing.tense === 'closes' ? timing.amount : -timing.amount;
	return new Intl.RelativeTimeFormat(locale, { numeric: 'auto' }).format(
		signedAmount,
		timing.unit
	);
}
