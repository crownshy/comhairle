import { PLATFORM_TIME_ZONE, utcTimeToLocal } from '$lib/utils/date-time';
<<<<<<<< HEAD:ui/packages/comhairle/src/routes/(admin)/admin/conversations/[conversation_id]/monitor/pulse/journeyStyles.ts
import type { JourneyStepVisit, ParticipantJourney } from './buildLivePulse';
|||||||| parent of 05407a44b (2125 refactoring based on PR feedback for monitor live pulse hookup):ui/packages/comhairle/src/routes/(admin)/admin/conversations/[conversation_id]/monitor/journeyStyles.ts
import type { JourneyStepVisit, ParticipantJourney } from './pulse/buildLivePulse';
========
import type { JourneyStepVisit, ParticipantJourney } from './buildLivePulse
>>>>>>>> 05407a44b (2125 refactoring based on PR feedback for monitor live pulse hookup):ui/packages/comhairle/src/routes/(admin)/admin/conversations/[conversation_id]/monitor/journeyStyles.ts

/** Shared by the journey bars and the selected-journey detail so their colours always match. */

export function isFinished(journey: ParticipantJourney): boolean {
	return journey.stepVisits.every((visit) => visit.status === 'done');
}

/** Background class for one step's segment. */
export function segmentClass(
	journey: ParticipantJourney,
	visit: JourneyStepVisit,
	index: number
): string {
	if (visit.status === 'left') return 'bg-amber-500';
	// Reached the end: the last step turns green.
	if (isFinished(journey) && index === journey.stepVisits.length - 1) return 'bg-green-500';
	if (visit.status === 'in_progress') return 'bg-primary';
	// Finished steps are muted so the live (pulsing) step and drop-offs stand out.
	// Two greys alternate so neighbouring steps stay distinguishable.
	return index % 2 === 0 ? 'bg-muted-foreground/45' : 'bg-muted-foreground/25';
}

export function visitStartLabel(visit: JourneyStepVisit): string {
	if (!visit.startedAt) return '';
	return visit.startedBeforeToday
		? 'Before today'
		: utcTimeToLocal(visit.startedAt, PLATFORM_TIME_ZONE);
}

export function visitEndLabel(visit: JourneyStepVisit): string {
	if (visit.live || !visit.lastActiveAt) return 'now';
	return utcTimeToLocal(visit.lastActiveAt, PLATFORM_TIME_ZONE);
}
