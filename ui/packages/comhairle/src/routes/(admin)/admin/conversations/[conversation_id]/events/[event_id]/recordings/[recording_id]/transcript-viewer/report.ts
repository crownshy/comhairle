/**
 * Adapts a recording's `report.json` into the Topic/Subtopic/Claim/Quote
 * shapes `ThemeSection.svelte` renders, and formats it as markdown for
 * download.
 *
 * Two possible shapes on disk, detected at parse time:
 *
 * - **Legacy TTTC shape** (`result.tree`): the old categorization webhook
 *   payload (see `fixtures/tttc-report.json`), nested topics -> subtopics ->
 *   flat claims (`{ claim, quote, commentId }`, one quote per claim). Kept
 *   working indefinitely since at least one production recording already has
 *   a successfully-written report in this shape from before the
 *   categorization service ran out of credits.
 * - **New sensemakar shape** (`result.themes` / `result.statements`): flat
 *   themes with statements carrying `theme_ids` and
 *   `source_utterance_indices`, written directly by
 *   `generate_sensemaking_report_inner` with no webhook envelope.
 */

export interface ReportDataEntry {
	id?: string;
	comment?: string;
	interview?: string;
}

export interface ReportClaim {
	claim?: string;
	quote?: string;
	claimId?: string;
	commentId?: string;
	topicName?: string;
	subtopicName?: string;
	duplicated?: boolean;
}

export interface ReportSubtopicNode {
	subtopicName?: string;
	subtopicShortDescription?: string;
	claimsCount?: number;
	claims?: ReportClaim[];
}

export interface ReportTopicNode {
	topicName?: string;
	topicSummary?: string;
	topicShortDescription?: string;
	claimsCount?: number;
	subtopics?: ReportSubtopicNode[];
}

export interface ReportTheme {
	id: string;
	title: string;
	description?: string;
}

export interface ReportStatement {
	id: string;
	text: string;
	speaker_id: string;
	theme_ids: string[];
	source_utterance_indices: number[];
}

export interface ReportResult {
	title?: string;
	description?: string;
	question?: string;
	date?: string;
	data?: ReportDataEntry[];
	tree?: ReportTopicNode[];
	themes?: ReportTheme[];
	statements?: ReportStatement[];
}

/**
 * Unwraps the stored report payload down to the `result` object.
 *
 * Handles the legacy webhook envelope (`{ event, jobId, status, result,
 * analytics }`) and the fact that comhairle used to persist that envelope
 * double-JSON-encoded, so a fetch of an old `report.json` returns a JSON
 * string of JSON, not an object. New-shape reports are written directly
 * (no envelope, no double-encoding), so this is a no-op passthrough for them.
 */
export function normalizeReport(raw: unknown): ReportResult {
	let value: unknown = raw;

	if (typeof value === 'string') {
		try {
			value = JSON.parse(value);
		} catch {
			return {};
		}
	}

	if (value && typeof value === 'object' && 'result' in value) {
		value = (value as { result: unknown }).result;
	}

	return (value as ReportResult) ?? {};
}

/** True when `result` is the new flat themes/statements shape. */
function isThemeShape(result: ReportResult): boolean {
	return Array.isArray(result.themes) || Array.isArray(result.statements);
}

export interface Quote {
	text: string;
	reference?: { sourceId?: string };
}
export interface Claim {
	title: string;
	quotes?: Quote[];
}
export interface Subtopic {
	id: string;
	title: string;
	description?: string;
	claims?: Claim[];
}
export interface Topic {
	id: string;
	title: string;
}

/** Topic chips: one per entry in `result.tree`, keyed by topic name. */
export function topicsFromTree(tree: ReportTopicNode[] = []): Topic[] {
	return tree.map((topic) => ({
		id: topic.topicName ?? '',
		title: topic.topicName ?? 'Untitled topic'
	}));
}

/**
 * Every subtopic across every topic, flattened for the theme-section list.
 * Each flat `ReportClaim` becomes its own `Claim` carrying exactly one
 * `Quote`, since comhairle's claims are already one-claim-one-quote.
 */
export function subtopicsFromTree(tree: ReportTopicNode[] = []): Subtopic[] {
	return tree.flatMap((topic) =>
		(topic.subtopics ?? []).map((subtopic) => ({
			id: `${topic.topicName ?? ''}::${subtopic.subtopicName ?? ''}`,
			title: subtopic.subtopicName ?? 'Untitled subtopic',
			description: subtopic.subtopicShortDescription,
			claims: (subtopic.claims ?? []).map((claim) => ({
				title: claim.claim ?? '',
				quotes: claim.quote
					? [{ text: claim.quote, reference: { sourceId: claim.commentId } }]
					: []
			}))
		}))
	);
}

const UNSORTED_THEME_ID = '__unsorted__';

/** Topic chips for the new shape: one per theme. */
export function topicsFromThemes(themes: ReportTheme[] = []): Topic[] {
	return themes.map((theme) => ({ id: theme.id, title: theme.title }));
}

/**
 * One section per theme (the new pipeline is flat, no topic/subtopic
 * nesting), each claiming every statement assigned to it. A statement with
 * no `theme_ids` lands in a trailing "Unsorted" section instead of silently
 * disappearing. A claim's quote text doubles as its own label, so `title` is
 * left blank - there's no separate short-claim-vs-verbatim-quote distinction
 * in this shape the way there was in the legacy TTTC claims.
 */
export function subtopicsFromThemes(
	themes: ReportTheme[] = [],
	statements: ReportStatement[] = []
): Subtopic[] {
	const sections = new Map<string, Subtopic>(
		themes.map((theme) => [
			theme.id,
			{ id: theme.id, title: theme.title, description: theme.description, claims: [] }
		])
	);
	const unsorted: Subtopic = { id: UNSORTED_THEME_ID, title: 'Unsorted', claims: [] };

	for (const statement of statements) {
		const claim: Claim = {
			title: '',
			quotes: [
				{
					text: statement.text,
					reference: {
						sourceId:
							statement.source_utterance_indices.length > 0
								? String(statement.source_utterance_indices[0])
								: undefined
					}
				}
			]
		};

		const themeIds = statement.theme_ids.length > 0 ? statement.theme_ids : [UNSORTED_THEME_ID];
		for (const themeId of themeIds) {
			const section = sections.get(themeId) ?? unsorted;
			section.claims?.push(claim);
		}
	}

	const result = [...sections.values()];
	if ((unsorted.claims?.length ?? 0) > 0) result.push(unsorted);
	return result;
}

/** Topic chips, shape-detected. */
export function topicsFromReport(result: ReportResult): Topic[] {
	return isThemeShape(result) ? topicsFromThemes(result.themes) : topicsFromTree(result.tree);
}

/** Theme-section list, shape-detected. */
export function subtopicsFromReport(result: ReportResult): Subtopic[] {
	return isThemeShape(result)
		? subtopicsFromThemes(result.themes, result.statements)
		: subtopicsFromTree(result.tree);
}

/**
 * Clears a quote's `sourceId` if it doesn't resolve to a transcript
 * timestamp, so `ThemeSection` renders it as a plain quote instead of a
 * "VIEW IN CONTEXT" link that does nothing.
 *
 * Legacy reports generated before `commentId` became the source event's
 * index (see `process_video_call_transcriptions.rs`) carry a random UUID
 * instead, which will never appear in `sourceIdToTime` - this is what keeps
 * those old recordings' reports from showing a dead seek affordance. New
 * reports' `sourceId`s are always a real transcript index, so this is a
 * no-op for them as long as the transcript loaded successfully.
 */
export function resolveSeekableQuotes(
	subtopics: Subtopic[],
	sourceIdToTime: Map<string, number>
): Subtopic[] {
	return subtopics.map((subtopic) => ({
		...subtopic,
		claims: subtopic.claims?.map((claim) => ({
			...claim,
			quotes: claim.quotes?.map((quote) => ({
				...quote,
				reference:
					quote.reference?.sourceId && sourceIdToTime.has(quote.reference.sourceId)
						? quote.reference
						: undefined
			}))
		}))
	}));
}

export interface TranscriptEvent {
	text?: string;
	start_time?: number;
	speaker_id?: string;
}

export interface TranscriptData {
	events?: TranscriptEvent[];
}

/** Convert seconds to MM:SS format. */
function formatTimestamp(seconds: number): string {
	const total = Math.floor(seconds);
	const minutes = Math.floor(total / 60);
	const secs = total % 60;
	return `${String(minutes).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

/**
 * Format the transcript as markdown, grouping consecutive events by the same
 * speaker into a single paragraph with a leading timestamp.
 */
export function formatTranscriptMarkdown(transcript: TranscriptData): string {
	let md = '# Full Transcript\n\n';

	const events = transcript.events ?? [];
	let currentSpeaker: string | null = null;
	let speakerText: string[] = [];

	const flush = () => {
		if (currentSpeaker !== null && speakerText.length > 0) {
			md += `\n**${currentSpeaker}**: ${speakerText.join(' ')}\n`;
		}
	};

	for (const event of events) {
		const speaker = event.speaker_id ?? 'unknown';
		const text = (event.text ?? '').trim();
		const startTime = event.start_time ?? 0;

		if (speaker !== currentSpeaker) {
			flush();
			currentSpeaker = speaker;
			speakerText = [`[${formatTimestamp(startTime)}] ${text}`];
		} else {
			speakerText.push(text);
		}
	}

	flush();

	return md;
}

/** Format a single legacy claim with its quote and speaker attribution. */
function formatClaim(claim: ReportClaim, commentById: Map<string, ReportDataEntry>): string {
	let md = `- **${claim.claim ?? 'Untitled claim'}**\n\n`;

	if (claim.quote) {
		const speaker = claim.commentId
			? (commentById.get(claim.commentId)?.interview ?? 'unknown')
			: 'unknown';
		md += `  > "${claim.quote}"\n`;
		md += `  > - *${speaker}*\n\n`;
	}

	return md;
}

/** Format a legacy subtopic with its claims. */
function formatSubtopic(
	subtopic: ReportSubtopicNode,
	commentById: Map<string, ReportDataEntry>
): string {
	let md = '';

	const title = subtopic.subtopicName ?? 'Untitled subtopic';
	const description = subtopic.subtopicShortDescription ?? '';

	md += `### ${title}\n\n`;
	if (description && description !== title) {
		md += `${description}\n\n`;
	}

	for (const claim of subtopic.claims ?? []) {
		md += formatClaim(claim, commentById);
	}

	return md;
}

/** Format a legacy topic with its subtopics. */
function formatTopic(topic: ReportTopicNode, commentById: Map<string, ReportDataEntry>): string {
	let md = '';

	const title = topic.topicName ?? 'Untitled topic';
	const description = topic.topicShortDescription ?? '';
	const summary = topic.topicSummary ?? '';

	md += `## ${title}\n\n`;

	if (description && description !== title) {
		md += `*${description}*\n\n`;
	}

	if (summary) {
		md += `**Summary**: ${summary}\n\n`;
	}

	for (const subtopic of topic.subtopics ?? []) {
		md += formatSubtopic(subtopic, commentById);
	}

	md += '---\n\n';
	return md;
}

/** Format the legacy tree-shaped report as markdown. */
function formatLegacyReportMarkdown(result: ReportResult): string {
	let md = '';
	const commentById = new Map((result.data ?? []).map((entry) => [entry.id ?? '', entry]));

	const tree = result.tree ?? [];
	if (tree.length > 0) {
		md += '# Analysis Topics\n\n';
		for (const topic of tree) {
			md += formatTopic(topic, commentById);
		}
	}

	return md;
}

/** Format the new flat themes/statements report as markdown. */
function formatThemeReportMarkdown(result: ReportResult): string {
	const themes = result.themes ?? [];
	const statements = result.statements ?? [];

	const byTheme = new Map<string, ReportStatement[]>();
	const unsorted: ReportStatement[] = [];
	for (const statement of statements) {
		if (statement.theme_ids.length === 0) {
			unsorted.push(statement);
			continue;
		}
		for (const themeId of statement.theme_ids) {
			const list = byTheme.get(themeId) ?? [];
			list.push(statement);
			byTheme.set(themeId, list);
		}
	}

	let md = '';
	if (themes.length > 0) {
		md += '# Analysis Themes\n\n';
		for (const theme of themes) {
			md += `## ${theme.title}\n\n`;
			if (theme.description && theme.description !== theme.title) {
				md += `*${theme.description}*\n\n`;
			}
			for (const statement of byTheme.get(theme.id) ?? []) {
				md += `- "${statement.text}"\n`;
				md += `  - *${statement.speaker_id}*\n\n`;
			}
			md += '---\n\n';
		}
	}

	if (unsorted.length > 0) {
		md += '## Unsorted\n\n';
		for (const statement of unsorted) {
			md += `- "${statement.text}"\n`;
			md += `  - *${statement.speaker_id}*\n\n`;
		}
	}

	return md;
}

/** Format the report as markdown, shape-detected. */
export function formatReportMarkdown(raw: unknown): string {
	const result = normalizeReport(raw);

	let md = '';
	const title = result.title ?? 'Event Report';
	const description = result.description ?? '';

	md += `# ${title}\n\n`;
	if (description) {
		md += `${description}\n\n`;
	}
	md += '---\n\n';

	md += isThemeShape(result)
		? formatThemeReportMarkdown(result)
		: formatLegacyReportMarkdown(result);

	return md;
}

/** Trigger a browser download for the given markdown text. */
export function downloadMarkdown(filename: string, markdown: string): void {
	const blob = new Blob([markdown], { type: 'text/markdown;charset=utf-8' });
	const url = URL.createObjectURL(blob);
	const a = document.createElement('a');
	a.href = url;
	a.download = filename.endsWith('.md') ? filename : `${filename}.md`;
	document.body.appendChild(a);
	a.click();
	a.remove();
	URL.revokeObjectURL(url);
}
