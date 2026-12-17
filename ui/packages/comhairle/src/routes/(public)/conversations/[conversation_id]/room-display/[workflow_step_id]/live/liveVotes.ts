/**
 * Vote bars for the Room display. The demo counts votes cast so far, because its
 * report comments hold end-of-run totals. Shares are of members present, not voters.
 */

import { m } from '$lib/paraglide/messages';
import { computeMemberVoteBars, groupLabel } from '$lib/tools/polis/report';
import type { MemberVotePercent, ReportComment, ReportGroup } from '$lib/tools/polis/reportTypes';
import type { RoomDisplaySource } from '../source';
import type { DisplayState, MapNode } from '../types';

function bar(label: string, nodes: MapNode[], state: DisplayState, tid: number): MemberVotePercent {
	const byNode = state.votesByTid.get(tid);
	let agrees = 0;
	let disagrees = 0;
	let passes = 0;
	let members = 0;
	for (const node of nodes) {
		members += node.memberCount;
		const vote = byNode?.get(node.id);
		if (vote === 'agree') agrees += node.memberCount;
		else if (vote === 'disagree') disagrees += node.memberCount;
		else if (vote === 'pass') passes += node.memberCount;
	}
	const share = (n: number) => (members > 0 ? (n / members) * 100 : 0);
	return {
		label,
		agreed: share(agrees),
		disagreed: share(disagrees),
		passed: share(passes),
		notVoted: share(Math.max(0, members - agrees - disagrees - passes))
	};
}

/** Overall plus one bar per opinion group, for one statement, as of `state`. */
export function liveVoteBars(
	state: DisplayState,
	groups: ReportGroup[],
	tid: number
): { overall: MemberVotePercent; groups: MemberVotePercent[] } {
	return {
		overall: bar(m.room_display_bar_overall(), state.nodes, state, tid),
		groups: groups.map((g) =>
			bar(
				m.room_display_group_label({ group: groupLabel(g.group_id) }),
				state.nodes.filter((n) => n.groupId === g.group_id),
				state,
				tid
			)
		)
	};
}

/** Participants present per opinion group, as of `state`. */
export function presentByGroup(state: DisplayState, groups: ReportGroup[]): Map<number, number> {
	const counts = new Map<number, number>(groups.map((g) => [g.group_id, 0]));
	for (const node of state.nodes) {
		if (node.groupId === null) continue;
		counts.set(node.groupId, (counts.get(node.groupId) ?? 0) + node.memberCount);
	}
	return counts;
}

/**
 * The same bars read from the report comment, for the live source. Exact numbers come
 * from the report, not from the apportioned dots (ADR-0040).
 */
export function reportVoteBars(
	comment: ReportComment,
	groups: ReportGroup[]
): { overall: MemberVotePercent; groups: MemberVotePercent[] } {
	const bars = computeMemberVoteBars(comment, groups);
	return {
		overall: { ...bars.overall, label: m.room_display_bar_overall() },
		groups: bars.groups.map((bar, i) => ({
			...bar,
			label: m.room_display_group_label({ group: groupLabel(groups[i].group_id) })
		}))
	};
}

export function voteBarsFor(
	source: Pick<RoomDisplaySource, 'state' | 'groups' | 'voteMatrix'>,
	comment: ReportComment
): { overall: MemberVotePercent; groups: MemberVotePercent[] } {
	return source.voteMatrix === 'per-participant'
		? liveVoteBars(source.state, source.groups, comment.tid)
		: reportVoteBars(comment, source.groups);
}
