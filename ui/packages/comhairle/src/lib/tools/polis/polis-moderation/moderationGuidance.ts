import type { Tour } from '$lib/tours/types';

/** Route params for the full moderation guide: when to accept, reject or split, with an example policy. */
export const MODERATION_GUIDE_PARAMS = { guide_id: 'advanced', topic_id: 'moderation-in-depth' };

/** Why we moderate, opening the moderation rules. */
export const MODERATION_AIM =
	'Our aim is to help every participant be heard, in their own words, in a space that is safe and fair for everyone. When moderating, judge whether a statement is votable and safe, not whether you agree with it.';

export type ModerationPrinciple = { title: string; description: string };

export const MODERATION_PRINCIPLES: ModerationPrinciple[] = [
	{
		title: 'Keep people’s own words',
		description: 'Only change a statement so people can vote on it. Never change what it means.'
	},
	{
		title: 'Explain every rejection',
		description:
			'Record a reason each time you reject a statement, so every decision can be reviewed and explained.'
	},
	{
		title: 'Assume good intent',
		description: 'Remember there’s a real person behind each statement, trying to be heard.'
	},
	{
		title: 'Treat every view the same',
		description: 'Apply the same rules to every view, including ones you disagree with.'
	},
	{
		title: 'Protect people from harm',
		description:
			'Ask whether a statement could hurt or threaten anyone who reads it, and reject it if so.'
	}
];

export type ModerationRule = { topic: string; do: string; never: string };

/** What good moderation looks like, each paired with the behaviour that undermines trust. */
export const MODERATION_RULES: ModerationRule[] = [
	{
		topic: 'Views you disagree with',
		do: 'Accept views you disagree with, including criticism of the organisers.',
		never: 'Reject a statement because you disagree with it or find it uncomfortable.'
	},
	{
		topic: 'Tone and style',
		do: 'Accept blunt, informal or imperfect writing when the point is clear.',
		never: 'Reword a statement to make it softer, stronger or more polite.'
	},
	{
		topic: 'Editing',
		do: 'Edit only so people can vote on it, for example by splitting a statement that makes two points.',
		never: 'Tidy up, shorten or “improve” a statement, or change it to sound more like your own view.'
	},
	{
		topic: 'Consistency',
		do: 'Make the same decision on similar statements, whoever wrote them and whenever they arrive.',
		never: 'Leave statements waiting to slow down a view that’s gaining support.'
	},
	{
		topic: 'When it’s not your call',
		do: 'If you’re not sure, leave the statement waiting and ask a colleague.',
		never: 'Moderate a statement you wrote, or one you have a personal stake in.'
	}
];

/** Shown once, after the rules first close, so moderators know where to open them again. */
export const MODERATION_RULES_POINTER: Tour = {
	id: 'admin-moderation-rules-pointer',
	doneLabel: 'Got it',
	steps: [
		{
			element: '[data-tour="moderation-rules"]',
			title: 'Moderation rules are here any time',
			description: 'Open them again whenever you want a refresher.',
			side: 'bottom',
			align: 'start'
		}
	]
};
