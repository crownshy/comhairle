import { fromDate, toCalendarDate, type CalendarDate } from '@internationalized/date';

export type ClosingTiming = {
	tense: 'closes' | 'closed';
	amount: number;
	unit: 'day' | 'month' | 'year';
};

const MONTHS_PER_YEAR = 12;

function calendarDay(instant: Date, timeZone: string): CalendarDate {
	return toCalendarDate(fromDate(instant, timeZone));
}

/** Whole calendar months from `earlier` to `later`, so 31 Jan to 28 Feb is still 0. */
function wholeMonthsBetween(earlier: CalendarDate, later: CalendarDate): number {
	const months = (later.year - earlier.year) * MONTHS_PER_YEAR + later.month - earlier.month;
	return later.day < earlier.day ? months - 1 : months;
}

function timeSinceClose(
	closed: CalendarDate,
	today: CalendarDate
): Pick<ClosingTiming, 'amount' | 'unit'> {
	const months = wholeMonthsBetween(closed, today);
	if (months >= MONTHS_PER_YEAR) {
		return { amount: Math.floor(months / MONTHS_PER_YEAR), unit: 'year' };
	}
	if (months >= 1) return { amount: months, unit: 'month' };
	return { amount: today.compare(closed), unit: 'day' };
}

/**
 * When a conversation closes, for the card meta row. Open conversations count in days, as in
 * the design; closed ones switch to whole calendar months or years. The close date is only a plan (nothing closes a conversation when it passes), so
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

	const today = calendarDay(now, timeZone);
	const closeDay = calendarDay(date, timeZone);
	if (!hasPassed) return { tense: 'closes', amount: closeDay.compare(today), unit: 'day' };
	return { tense: 'closed', ...timeSinceClose(closeDay, today) };
}

/** "in 5 days", "tomorrow", "today", "3 months ago", in the given locale. */
export function formatClosingTiming(timing: ClosingTiming, locale: string): string {
	const signedAmount = timing.tense === 'closes' ? timing.amount : -timing.amount;
	return new Intl.RelativeTimeFormat(locale, { numeric: 'auto' }).format(
		signedAmount,
		timing.unit
	);
}
