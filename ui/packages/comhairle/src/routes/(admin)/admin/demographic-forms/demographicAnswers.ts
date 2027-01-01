export const PREFER_NOT_TO_SAY = 'Prefer not to say';
export const OTHER_CHOICE = 'Other (please specify)';

export type Answer = { selected: string[]; otherText: string; text: string };

export const emptyAnswer = (): Answer => ({ selected: [], otherText: '', text: '' });
