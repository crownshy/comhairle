<script lang="ts">
	import { tick } from 'svelte';
	import { scrollStepToTop } from '$lib/utils/stepScroll';
	import { Portal } from 'bits-ui';
	import { Button } from '$lib/components/ui/button';
	import * as Card from '$lib/components/ui/card';
	import { Badge } from '$lib/components/ui/badge';
	import * as Tooltip from '$lib/components/ui/tooltip';
	import * as Accordion from '$lib/components/ui/accordion';
	import CheckCircle2 from '@lucide/svelte/icons/circle-check';
	import Info from '@lucide/svelte/icons/info';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import ContentRenderer from '$lib/components/RichTextEditor/ContentRenderer/ContentRenderer.svelte';
	import QuestionField from './components/QuestionField.svelte';
	import * as api from './prioritizationApi';
	import { requiredReviewCount, canLeaveStep } from './reviewGate';
	import type {
		ConversationInput,
		LocalizedProposal,
		Question,
		QuestionResponse,
		WorkflowStepInput
	} from './types';
	import { SvelteSet } from 'svelte/reactivity';
	import type { OnSequenceChange, ToolSequence } from '$lib/tools/toolSequence';
	import { m } from '$lib/paraglide/messages';

	type Props = {
		workflowStep: WorkflowStepInput;
		conversation: ConversationInput;
		participantId?: string;
		onDone: () => void;
		/** Drives the host step's top-nav "Next": true once the participant has
		 * reviewed the minimum number of proposals. Mirrors Polis / Thinking Space. */
		onCanContinueChange?: (canContinue: boolean) => void;
		onSequenceChange?: OnSequenceChange;
	};

	let {
		workflowStep,
		conversation,
		participantId = '',
		onDone,
		onCanContinueChange,
		onSequenceChange
	}: Props = $props();

	const stepId = $derived(workflowStep.id);
	const toolConfig = $derived(
		api.resolveToolConfig<string>(workflowStep, conversation.isLive ?? false)
	);
	let proposals = $state<LocalizedProposal[]>([]);
	let answers = $state<Record<string, Record<string, number | string>>>({}); // proposalId → questionId → value
	/** proposalId → sectionId → questionId → value */
	let sectionAnswers = $state<Record<string, Record<string, Record<string, number | string>>>>(
		{}
	);
	let submittedIds = $state<Set<string>>(new Set());
	/** Proposals whose review-stage answers diverged from the originally submitted values. Saved on Continue. */
	let dirtyIds = $state<Set<string>>(new Set());
	type LoadState = { kind: 'loading' } | { kind: 'ready' } | { kind: 'error'; message: string };
	let loadState = $state<LoadState>({ kind: 'loading' });
	let currentIndex = $state(0);
	let submitting = $state(false);
	let submitError = $state<string | null>(null);
	let savingReview = $state(false);
	let reviewError = $state<string | null>(null);
	// After advancing to the next proposal, bring the participant back to the top of the step.
	async function scrollToTop() {
		await tick();
		scrollStepToTop({ smooth: true });
	}

	/** Brief success interstitial shown between proposals so a submit registers as a
	 * distinct, deliberate moment rather than a silent form reset. */
	let showSubmitted = $state(false);
	const SUBMITTED_INTERSTITIAL_MS = 1100;

	function flashSubmittedInterstitial(): Promise<void> {
		showSubmitted = true;
		return new Promise((resolve) =>
			setTimeout(() => {
				showSubmitted = false;
				resolve();
			}, SUBMITTED_INTERSTITIAL_MS)
		);
	}

	/** Likert and slider answers are always required; free text only when the admin asks for it. */
	function isRequired(question: Question<string>): boolean {
		return question.type.kind !== 'text' || question.required;
	}
	const requiredQuestions = $derived<Question<string>[]>(toolConfig.questions.filter(isRequired));
	const requiredSectionQuestions = $derived<Question<string>[]>(
		toolConfig.sectionQuestions.filter(isRequired)
	);

	function isSubmittable(value: number | string | undefined): value is number | string {
		if (typeof value === 'number') return true;
		if (typeof value === 'string') return value.trim().length > 0;
		return false;
	}

	/** Flatten a proposal's proposal-level and per-section answers into the wire shape. */
	function buildResponses(proposal: LocalizedProposal): QuestionResponse[] {
		const pa = answers[proposal.id] ?? {};
		const proposalResponses: QuestionResponse[] = toolConfig.questions
			.filter((q) => isSubmittable(pa[q.id]))
			.map((q) => ({ questionId: q.id, value: pa[q.id] as number | string }));
		const sa = sectionAnswers[proposal.id] ?? {};
		const sectionResponses: QuestionResponse[] = proposal.sections.flatMap((section) => {
			const secVals = sa[section.id] ?? {};
			return toolConfig.sectionQuestions
				.filter((q) => isSubmittable(secVals[q.id]))
				.map((q) => ({
					questionId: q.id,
					sectionId: section.id,
					value: secVals[q.id] as number | string
				}));
		});
		return [...proposalResponses, ...sectionResponses];
	}

	function shuffle<T>(arr: T[]): T[] {
		const out = [...arr];
		for (let i = out.length - 1; i > 0; i--) {
			const j = Math.floor(Math.random() * (i + 1));
			[out[i], out[j]] = [out[j], out[i]];
		}
		return out;
	}

	async function loadProposalsAndProgress() {
		loadState = { kind: 'loading' };
		try {
			const raw = await api.listLocalizedProposals(stepId);
			const ordered = toolConfig.randomizeOrder ? shuffle(raw) : raw;
			proposals = ordered;

			/** Fetch existing responses per proposal in parallel. Filter to the current participant so we can lock proposals they've already answered. */
			const responseLists = await Promise.all(
				ordered.map((p) => api.listResponses(p.id).catch(() => []))
			);
			const submitted = new SvelteSet<string>();
			const restoredAnswers: Record<string, Record<string, number | string>> = {};
			const restoredSectionAnswers: Record<
				string,
				Record<string, Record<string, number | string>>
			> = {};
			ordered.forEach((proposal, i) => {
				const mine = responseLists[i].find((r) => r.userId === participantId);
				if (mine) {
					submitted.add(proposal.id);
					const proposalAnswers: Record<string, number | string> = {};
					const secAnswers: Record<string, Record<string, number | string>> = {};
					for (const r of mine.responses) {
						if (r.sectionId) {
							(secAnswers[r.sectionId] ??= {})[r.questionId] = r.value;
						} else {
							proposalAnswers[r.questionId] = r.value;
						}
					}
					restoredAnswers[proposal.id] = proposalAnswers;
					restoredSectionAnswers[proposal.id] = secAnswers;
				}
			});
			submittedIds = submitted;
			answers = restoredAnswers;
			sectionAnswers = restoredSectionAnswers;

			/** Jump to the first un-submitted proposal so returning users don't have to navigate past completed ones manually. */
			const firstUnsubmitted = ordered.findIndex((p) => !submitted.has(p.id));
			currentIndex = firstUnsubmitted === -1 ? ordered.length - 1 : firstUnsubmitted;

			loadState = { kind: 'ready' };
		} catch (e) {
			loadState = {
				kind: 'error',
				message: e instanceof Error ? e.message : m.prioritization_load_failed()
			};
		}
	}

	$effect(() => {
		void loadProposalsAndProgress();
	});

	let current = $derived(proposals[currentIndex] ?? null);
	let currentSubmitted = $derived(current ? submittedIds.has(current.id) : false);
	let currentAnswers = $derived(current ? (answers[current.id] ?? {}) : {});
	let currentSectionAnswers = $derived(current ? (sectionAnswers[current.id] ?? {}) : {});

	/** Set to true once the participant tries to submit, so we only surface
	 * "required" errors after an attempt rather than nagging up front. */
	let submitAttempted = $state(false);

	/** Keys of required questions still unanswered on the current proposal.
	 * Proposal-level questions key on `q.id`; per-section questions on `${section.id}:${q.id}`. */
	function sectionKey(sectionId: string, questionId: string): string {
		return `${sectionId}:${questionId}`;
	}

	let missingKeys = $derived.by(() => {
		const keys = new SvelteSet<string>();
		if (!current) return keys;
		for (const q of requiredQuestions) {
			if (!isSubmittable(currentAnswers[q.id])) keys.add(q.id);
		}
		for (const section of current.sections) {
			const sa = currentSectionAnswers[section.id] ?? {};
			for (const q of requiredSectionQuestions) {
				if (!isSubmittable(sa[q.id])) keys.add(sectionKey(section.id, q.id));
			}
		}
		return keys;
	});

	let isComplete = $derived(current !== null && missingKeys.size === 0);

	/** Only show the required-field errors once the user has attempted a submit
	 * and something is still missing; auto-clears as they fill the fields in. */
	let showRequiredErrors = $derived(submitAttempted && missingKeys.size > 0);

	let allDone = $derived(proposals.length > 0 && proposals.every((p) => submittedIds.has(p.id)));

	/** The "Your answers" list is opt-in. Once every proposal is answered we ask
	 * first, so a participant with nothing to change moves on without scrolling
	 * past the whole list to reach a Continue button. */
	let reviewingAnswers = $state(false);
	/** True when Back on the thanks card has reopened the submitted proposals. */
	let browsingProposals = $state(false);

	let answeredCountLine = $derived(
		proposals.length === 1
			? m.prioritization_answered_one()
			: m.prioritization_answered_all({ count: proposals.length })
	);

	let requiredReviews = $derived(
		requiredReviewCount(toolConfig.requiredReviews, proposals.length)
	);
	/** The gate. Closed until proposals load, so a fast participant cannot click
	 * past the step before there is anything to review. */
	let canContinue = $derived(
		canLeaveStep({
			reviewedCount: submittedIds.size,
			requiredReviews,
			proposalsLoaded: loadState.kind === 'ready'
		})
	);
	let reviewsRemaining = $derived(Math.max(requiredReviews - submittedIds.size, 0));
	let reviewProgressParams = $derived({
		reviewed: submittedIds.size,
		required: requiredReviews,
		remaining: reviewsRemaining
	});

	/** Drive the host step's top-nav "Next". Runs on load too, so a returning
	 * participant who already met the minimum can continue immediately. */
	$effect(() => {
		onCanContinueChange?.(canContinue);
	});

	function setAnswer(proposalId: string, questionId: string, value: number | string) {
		const next = { ...(answers[proposalId] ?? {}), [questionId]: value };
		answers = { ...answers, [proposalId]: next };
	}

	function setSectionAnswer(
		proposalId: string,
		sectionId: string,
		questionId: string,
		value: number | string
	) {
		const sections = { ...(sectionAnswers[proposalId] ?? {}) };
		sections[sectionId] = { ...(sections[sectionId] ?? {}), [questionId]: value };
		sectionAnswers = { ...sectionAnswers, [proposalId]: sections };
	}

	function markDirty(proposalId: string) {
		if (!dirtyIds.has(proposalId)) {
			dirtyIds = new Set([...dirtyIds, proposalId]);
		}
	}

	/** Same as setAnswer but also marks the proposal dirty so we know to upsert on Continue. */
	function setReviewAnswer(proposalId: string, questionId: string, value: number | string) {
		setAnswer(proposalId, questionId, value);
		markDirty(proposalId);
	}

	function setSectionReviewAnswer(
		proposalId: string,
		sectionId: string,
		questionId: string,
		value: number | string
	) {
		setSectionAnswer(proposalId, sectionId, questionId, value);
		markDirty(proposalId);
	}

	async function saveReviewEditsAndContinue() {
		if (savingReview) return;
		reviewError = null;
		if (dirtyIds.size === 0) {
			onDone();
			return;
		}
		savingReview = true;
		try {
			for (const proposalId of dirtyIds) {
				const proposal = proposals.find((p) => p.id === proposalId);
				if (!proposal) continue;
				await api.submitResponse(proposalId, buildResponses(proposal));
			}
			dirtyIds = new Set();
			onDone();
		} catch (e) {
			reviewError = e instanceof Error ? e.message : m.prioritization_save_changes_failed();
			// The thanks card can also save, so show the error next to the edits.
			reviewingAnswers = true;
		} finally {
			savingReview = false;
		}
	}

	async function submitCurrent() {
		if (!current || !isComplete || currentSubmitted) return;
		submitting = true;
		submitError = null;
		try {
			/** Include all answered questions (proposal-level + per-section). Required ones
			 * are blocked by isComplete; optional text left blank is skipped. */
			await api.submitResponse(current.id, buildResponses(current));
			submittedIds = new Set([...submittedIds, current.id]);
		} catch (e) {
			submitError = e instanceof Error ? e.message : m.prioritization_submit_failed();
		} finally {
			submitting = false;
		}
	}

	async function submitAndAdvance() {
		if (currentSubmitted || submitting || showSubmitted) return;
		/** Surface which required fields are missing rather than silently doing nothing. */
		if (!isComplete) {
			submitAttempted = true;
			await focusFirstMissingQuestion();
			return;
		}
		await submitCurrent();
		if (submitError) return;
		submitAttempted = false;
		/** Confirm the submission with a short interstitial before revealing what's next. */
		await flashSubmittedInterstitial();
		/** Move on if any proposals remain; the last submit instead flips to the
		 * "Your answers" summary (which takes template precedence). Either way scroll
		 * back to the top of the page so the transition is unmistakable. */
		if (currentIndex < proposals.length - 1) {
			currentIndex += 1;
		}
		await scrollToTop();
	}

	let proposalQuestions = $state<HTMLElement | null>(null);

	/** A radio group itself can't take focus, so focus its tabbable option instead. */
	async function focusFirstMissingQuestion() {
		await tick();
		const field = proposalQuestions?.querySelector<HTMLElement>('[aria-invalid="true"]');
		if (!field) return;
		const target = field.matches('[role="radiogroup"]')
			? (field.querySelector<HTMLElement>('[role="radio"][tabindex="0"]') ??
				field.querySelector<HTMLElement>('[role="radio"]'))
			: field;
		target?.focus();
	}

	function goBack() {
		if (currentIndex > 0 && !submitting) {
			submitAttempted = false;
			currentIndex -= 1;
		}
	}

	function goForward() {
		submitAttempted = false;
		currentIndex += 1;
	}

	function reviewMoreReason(count: number): string {
		if (count === 1) return m.prioritization_review_one_more_to_continue();
		return m.prioritization_review_more_to_continue({ count });
	}

	let isLastProposal = $derived(currentIndex === proposals.length - 1);

	function browseLastProposal() {
		browsingProposals = true;
		currentIndex = proposals.length - 1;
	}

	function returnToThanksCard() {
		browsingProposals = false;
	}

	// The pager walks the proposals, then the thanks card and review list (ADR-0047). Forward
	// on the thanks card saves any review edits, then completes the step through the gate.
	// Back on the thanks card reopens the last proposal.
	function proposalForward(): (() => void) | undefined {
		if (!currentSubmitted) return submitAndAdvance;
		if (isLastProposal) return allDone ? returnToThanksCard : undefined;
		return goForward;
	}

	let sequence = $derived.by<ToolSequence>(() => {
		if (loadState.kind !== 'ready' || proposals.length === 0) return {};
		if (allDone && reviewingAnswers) {
			return {
				next: dirtyIds.size > 0 ? () => void saveReviewEditsAndContinue() : undefined,
				previous: () => (reviewingAnswers = false),
				progress: 1
			};
		}
		if (allDone && !browsingProposals) {
			return {
				next: dirtyIds.size > 0 ? () => void saveReviewEditsAndContinue() : undefined,
				previous: browseLastProposal,
				progress: 1
			};
		}
		return {
			next: proposalForward(),
			previous: currentIndex > 0 ? goBack : undefined,
			blockedReason: canContinue ? undefined : reviewMoreReason(reviewsRemaining),
			progress: submittedIds.size / proposals.length,
			position: m.prioritization_proposal_x_of_y({
				current: currentIndex + 1,
				total: proposals.length
			})
		};
	});

	$effect(() => {
		onSequenceChange?.(sequence);
	});

	function formatAnswer(question: Question<string>, value: number | string | undefined): string {
		if (value === undefined || value === null || value === '') return '—';
		if (question.type.kind === 'likert' && typeof value === 'number') {
			const cat = question.type.categories.find((c) => c.value === value);
			return cat?.label ?? String(value);
		}
		if (question.type.kind === 'continuous' && typeof value === 'number') {
			return value.toFixed(2).replace(/\.?0+$/, '');
		}
		return String(value);
	}
</script>

<div class="mx-auto w-full max-w-200">
	{#if loadState.kind === 'loading'}
		<div class="text-muted-foreground flex items-center justify-center gap-2 py-12">
			<LoaderCircle class="h-5 w-5 animate-spin" />
			{m.prioritization_loading_proposals()}
		</div>
	{:else if loadState.kind === 'error'}
		<Card.Root>
			<Card.Content class="space-y-3 py-8 text-center">
				<p class="text-destructive">{loadState.message}</p>
				<Button variant="outline" onclick={() => void loadProposalsAndProgress()}
					>{m.try_again()}</Button
				>
			</Card.Content>
		</Card.Root>
	{:else if proposals.length === 0}
		<Card.Root>
			<Card.Content class="py-10 text-center">
				<p class="text-muted-foreground">{m.prioritization_no_proposals()}</p>
			</Card.Content>
		</Card.Root>
	{:else if allDone && !reviewingAnswers && !browsingProposals}
		<Card.Root>
			<Card.Content class="flex flex-col items-center gap-5 py-10 text-center">
				<CheckCircle2 class="text-primary size-10" />
				<div class="space-y-1">
					<h2 class="text-lg font-semibold">{m.prioritization_thanks_title()}</h2>
					<p class="text-muted-foreground text-base">
						{answeredCountLine}
						{m.prioritization_review_or_continue()}
					</p>
				</div>
				<Button
					variant="outline"
					class="w-full sm:w-auto"
					onclick={() => (reviewingAnswers = true)}
				>
					{m.prioritization_review_my_answers()}
				</Button>
			</Card.Content>
		</Card.Root>
	{:else if allDone && reviewingAnswers}
		<div class="space-y-6">
			<div class="space-y-1 text-center">
				<h2 class="mt-5 text-lg font-semibold">{m.thinking_space_your_answers()}</h2>
				<p class="text-foreground text-sm">
					{m.prioritization_review_hint()}
				</p>
			</div>

			<Accordion.Root type="multiple" class="space-y-3">
				{#each proposals as proposal (proposal.id)}
					{@const proposalAnswers = answers[proposal.id] ?? {}}
					{@const proposalSectionAnswers = sectionAnswers[proposal.id] ?? {}}
					{@const firstRequired = requiredQuestions[0]}
					{@const summary = firstRequired
						? formatAnswer(firstRequired, proposalAnswers[firstRequired.id])
						: ''}
					<Card.Root class="gap-0 overflow-hidden py-0">
						<Accordion.Item value={proposal.id} class="border-b-0">
							<Accordion.Trigger class="px-4 py-3 hover:no-underline">
								<div
									class="flex w-full items-center justify-between gap-3 text-left"
								>
									<span class="font-medium"
										>{proposal.title ||
											m.prioritization_untitled_proposal()}</span
									>
									<div class="flex shrink-0 items-center gap-1.5">
										{#if dirtyIds.has(proposal.id)}
											<Badge variant="outline" class="shrink-0"
												>{m.prioritization_edited()}</Badge
											>
										{/if}
										{#if summary}
											<Badge variant="secondary" class="shrink-0"
												>{summary}</Badge
											>
										{/if}
									</div>
								</div>
							</Accordion.Trigger>
							<Accordion.Content class="bg-primary/10 space-y-8 px-4 py-4">
								{#each proposal.sections as section (section.id)}
									{#if toolConfig.sectionQuestions.length > 0}
										<div class="space-y-6">
											{#if section.body}
												<div class="prose text-base">
													<ContentRenderer content={section.body} />
												</div>
											{/if}
											<div class="space-y-6">
												{#each toolConfig.sectionQuestions as question (question.id)}
													<QuestionField
														{question}
														value={(proposalSectionAnswers[
															section.id
														] ?? {})[question.id] ?? null}
														onChange={(v) =>
															setSectionReviewAnswer(
																proposal.id,
																section.id,
																question.id,
																v
															)}
													/>
												{/each}
											</div>
										</div>
									{/if}
								{/each}
								{#if toolConfig.questions.length > 0}
									<div
										class="space-y-6 {toolConfig.sectionQuestions.length > 0
											? 'border-t pt-6'
											: ''}"
									>
										{#each toolConfig.questions as question (question.id)}
											<QuestionField
												{question}
												value={proposalAnswers[question.id] ?? null}
												onChange={(v) =>
													setReviewAnswer(proposal.id, question.id, v)}
											/>
										{/each}
									</div>
								{/if}
							</Accordion.Content>
						</Accordion.Item>
					</Card.Root>
				{/each}
			</Accordion.Root>

			{#if savingReview}
				<p class="text-muted-foreground flex items-center justify-end gap-2 text-base">
					<LoaderCircle class="h-4 w-4 animate-spin" />
					{m.prioritization_saving_changes()}
				</p>
			{/if}
			{#if reviewError}
				<p class="text-destructive text-right text-base">{reviewError}</p>
			{/if}
		</div>
	{:else if current}
		<div class="space-y-6" bind:this={proposalQuestions}>
			<Card.Root>
				<Card.Header>
					<div class="pile">
						<Card.Title class="justify-self-start text-left text-xl"
							>{current.title || m.prioritization_untitled_proposal()}</Card.Title
						>
						{#if currentSubmitted}
							<div class="flex shrink-0 items-center gap-1.5 justify-self-end">
								<Badge variant="secondary">
									<CheckCircle2 class="mr-1 h-3 w-3" />
									{m.prioritization_submitted()}
								</Badge>
								<Tooltip.Provider delayDuration={150}>
									<Tooltip.Root>
										<Tooltip.Trigger
											class="text-muted-foreground hover:text-foreground inline-flex size-6 items-center justify-center rounded-full"
											aria-label={m.prioritization_submitted_info_label()}
										>
											<Info class="size-4" />
										</Tooltip.Trigger>
										<Tooltip.Content class="max-w-xs text-sm">
											{m.prioritization_already_submitted_tooltip()}
										</Tooltip.Content>
									</Tooltip.Root>
								</Tooltip.Provider>
							</div>
						{/if}
					</div>
				</Card.Header>
				<Card.Content class="space-y-8">
					{#each current.sections as section (section.id)}
						<div class="space-y-6">
							{#if section.body}
								<div class="prose text-base">
									<ContentRenderer content={section.body} />
								</div>
							{/if}
							{#if toolConfig.sectionQuestions.length > 0}
								<div class="space-y-6">
									{#each toolConfig.sectionQuestions as question (question.id)}
										<QuestionField
											{question}
											value={(currentSectionAnswers[section.id] ?? {})[
												question.id
											] ?? null}
											disabled={currentSubmitted}
											invalid={showRequiredErrors &&
												missingKeys.has(
													sectionKey(section.id, question.id)
												)}
											onChange={(v) =>
												setSectionAnswer(
													current.id,
													section.id,
													question.id,
													v
												)}
										/>
									{/each}
								</div>
							{/if}
						</div>
					{/each}

					{#if toolConfig.questions.length > 0}
						<div class="space-y-6 border-t pt-6">
							{#each toolConfig.questions as question (question.id)}
								<QuestionField
									{question}
									value={currentAnswers[question.id] ?? null}
									disabled={currentSubmitted}
									invalid={showRequiredErrors && missingKeys.has(question.id)}
									onChange={(v) => setAnswer(current.id, question.id, v)}
								/>
							{/each}
						</div>
					{/if}

					{#if toolConfig.questions.length === 0 && toolConfig.sectionQuestions.length === 0}
						<p class="text-muted-foreground text-sm">
							{m.prioritization_no_questions()}
						</p>
					{/if}
				</Card.Content>
			</Card.Root>

			{#if submitting}
				<p class="text-muted-foreground flex items-center justify-end gap-2 text-base">
					<LoaderCircle class="h-4 w-4 animate-spin" />
					{m.prioritization_submitting()}
				</p>
			{/if}
			{#if canContinue && !allDone}
				<div
					class="flex flex-col gap-2 border-t pt-4 sm:flex-row sm:items-center sm:justify-between"
				>
					<p class="text-muted-foreground text-base">
						{m.prioritization_submit_or_skip_hint()}
					</p>
					<Button
						variant="outline"
						class="shrink-0"
						onclick={onDone}
						disabled={submitting}
					>
						{m.prioritization_skip_step()}
					</Button>
				</div>
			{:else if !canContinue && requiredReviews > 0}
				<p class="text-muted-foreground text-right text-base">
					{reviewsRemaining > 1
						? m.prioritization_reviewed_progress_many(reviewProgressParams)
						: m.prioritization_reviewed_progress_one(reviewProgressParams)}
				</p>
			{/if}
			{#if showRequiredErrors}
				<p role="alert" class="text-destructive text-right text-sm">
					{missingKeys.size > 1
						? m.prioritization_answer_highlighted_many()
						: m.prioritization_answer_highlighted_one()}
				</p>
			{/if}
			{#if submitError}
				<p role="alert" class="text-destructive text-right text-sm">{submitError}</p>
			{/if}
		</div>
	{/if}
</div>

{#if showSubmitted}
	<Portal>
		<div
			class="bg-background/70 animate-in fade-in-0 fixed inset-0 z-100 flex items-center justify-center backdrop-blur-sm duration-200 motion-reduce:animate-none"
			role="status"
			aria-live="polite"
		>
			<div
				class="bg-card border-border animate-in zoom-in-95 fade-in-0 flex flex-col items-center gap-3 rounded-2xl border px-10 py-8 text-center shadow-lg duration-200 motion-reduce:animate-none"
			>
				<CheckCircle2 class="text-primary size-12" />
				<span class="text-foreground text-lg font-semibold"
					>{m.prioritization_response_submitted()}</span
				>
			</div>
		</div>
	</Portal>
{/if}
