export type ClosingTiming = {
	tense: 'closes' | 'closed';
	amount: number;
	unit: 'day' | 'month' | 'year';
};

const MS_PER_DAY = 24 * 60 * 60 * 1000;
const DAYS_PER_MONTH = 30;
const DAYS_PER_YEAR = 365;

function startOfDay(date: Date): number {
	return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

/** Whole calendar days from `now` to `date`, negative when `date` is in the past. */
function calendarDaysBetween(now: Date, date: Date): number {
	return Math.round((startOfDay(date) - startOfDay(now)) / MS_PER_DAY);
}

function largestUnit(days: number): Pick<ClosingTiming, 'amount' | 'unit'> {
	if (days >= DAYS_PER_YEAR) return { amount: Math.floor(days / DAYS_PER_YEAR), unit: 'year' };
	if (days >= DAYS_PER_MONTH) return { amount: Math.floor(days / DAYS_PER_MONTH), unit: 'month' };
	return { amount: days, unit: 'day' };
}

/**
 * When a conversation closes, for the card meta row. Open conversations always count in days,
 * as in the design. Closed ones switch to months or years so an old one doesn't read
 * "Closed 400 days ago". A finished conversation with a close date still ahead was closed
 * early, so it shows nothing rather than a wrong "Closes in".
 */
export function closingTiming(
	closeDate: string | null | undefined,
	isComplete: boolean,
	now: Date
): ClosingTiming | null {
	if (!closeDate) return null;
	const date = new Date(closeDate);
	if (Number.isNaN(date.getTime())) return null;

	const days = calendarDaysBetween(now, date);
	if (days >= 0) {
		return isComplete ? null : { tense: 'closes', amount: days, unit: 'day' };
	}
	return { tense: 'closed', ...largestUnit(-days) };
}

/** "in 5 days", "tomorrow", "today", "3 months ago", in the given locale. */
export function formatClosingTiming(timing: ClosingTiming, locale: string): string {
	const signedAmount = timing.tense === 'closes' ? timing.amount : -timing.amount;
	return new Intl.RelativeTimeFormat(locale, { numeric: 'auto' }).format(
		signedAmount,
		timing.unit
	);
}
