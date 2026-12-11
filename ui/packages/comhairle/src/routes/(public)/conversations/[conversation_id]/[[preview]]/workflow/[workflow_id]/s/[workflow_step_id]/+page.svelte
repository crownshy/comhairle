<script lang="ts">
	import * as Polis from '$lib/tools/polis/index.js';
	import * as HeyForm from '$lib/tools/heyform/index.js';
	import * as Learn from '$lib/tools/learn/index.js';
	import * as LivedExperience from '$lib/tools/lived_experince/index.js';
	import * as ThinkingSpace from '$lib/tools/thinking_space/index.js';
	import * as ElicitationBot from '$lib/tools/elicitation_bot/index.js';
	import * as Prioritization from '$lib/tools/prioritization/index.js';
	import * as DemographicsForm from '$lib/tools/demographics_form';
	import type { ComponentProps } from 'svelte';
	import { notifications } from '$lib/notifications.svelte';
	import { apiClient } from '@crownshy/api-client/client';
	import { m } from '$lib/paraglide/messages';
	import { cn } from '$lib/utils';
	import StepShell from './StepShell.svelte';
	import StepChrome from './StepChrome.svelte';
	import StepPager from './StepPager.svelte';
	import DataProtocolLink from './DataProtocolLink.svelte';
	import StepComplete from './StepComplete.svelte';
	import StepProceedBar from './StepProceedBar.svelte';
	import StepHeader from './StepHeader.svelte';
	import StepHeaderSkeleton from './StepHeaderSkeleton.svelte';
	import type { StepItem } from './stepItems';
	import type { ToolSequence } from '$lib/tools/toolSequence';
	import { STEP_COLUMN_CLASS } from './styles';
	import { tryCatchAsync } from '$lib/utils/errorHandling';
	import { IsIdle, watch } from 'runed';

	import { afterNavigate, goto } from '$app/navigation';
	import {
		thank_you_page,
		next_workflow_step_url,
		workflow_step_url,
		conversation_url
	} from '$lib/urls';
	import { page, navigating } from '$app/state';
	import LearnArticleSkeleton from '$lib/tools/learn/LearnArticleSkeleton.svelte';
	import { delayedFlag } from '$lib/utils/delayedFlag.svelte';
	import { MAIN_CONTENT_ID } from '$lib/utils/mainContent';
	import LearningAssistantSkeleton from '$lib/components/LearningAssistant/LearningAssistantSkeleton.svelte';
	import { workflowService } from '$lib/services/workflow.svelte';
	import { ws } from '$lib/api/websockets.svelte';
	import { PARTICIPANT_ACTIVITY_EVENT } from '$lib/utils/participantActivity';

	const url = $derived(page.url);
	const queryString = $derived(url.search);

	let { data } = $props();
	let {
		user,
		preview: isPreview,
		workflow_id,
		workflowStep,
		workflowSteps,
		conversation,
		availableDocuments,
		hasKnowledgeBaseDocs
	} = $derived(data);

	let toolConfig = $derived(
		conversation.isLive ? workflowStep.toolConfig : workflowStep.previewToolConfig
	);

	let pageTitle = $derived(workflowStep?.name ?? 'Workflow Step');

	let sortedSteps = $derived(workflowSteps.toSorted((a, b) => a.stepOrder - b.stepOrder));

	// Preview never writes progress, even on a live conversation, so the admin is not
	// enrolled as a participant by clicking through.
	let recordsProgress = $derived(conversation.isLive && !isPreview);
	let tracksActivity = $derived(recordsProgress && ws.connectionStatus === 'connected');

	// --- USER ACTIVITY ---
	const userIdle = new IsIdle({
		timeout: 90_000,
		events: [
			'mousemove',
			'mousedown',
			'resize',
			'keydown',
			'touchstart',
			'wheel',
			PARTICIPANT_ACTIVITY_EVENT
		]
	});
	watch(
		() => [workflowStep.id, tracksActivity] as const,
		([stepId, tracking]) => {
			if (!tracking) return;

			workflowService.startWorkflowStep(stepId);

			// Covers navigation case only. "finished" case is handled in
			// api::routes::user_progress when a step is completed
			return () => workflowService.finishWorkflowStep(stepId, 'navigation');
		}
	);
	watch(
		() => [userIdle.current, tracksActivity] as const,
		([isIdle, tracking]) => {
			if (!tracking) return;

			if (isIdle) {
				const inactiveSeconds = Math.round((Date.now() - userIdle.lastActive) / 1000);
				workflowService.markIdle(workflowStep.id, inactiveSeconds);
			} else {
				workflowService.startWorkflowStep(workflowStep.id);
			}
		}
	);

	let actualCurrentStep = $derived(
		recordsProgress
			? (sortedSteps.find((ws) => ws.progressStatus !== 'done') ?? null)
			: workflowStep
	);

	let isRevisiting = $derived(workflowStep.progressStatus === 'done');

	let stepItems = $derived<StepItem[]>(
		sortedSteps.map((ws) => {
			const isCurrent = actualCurrentStep ? ws.id === actualCurrentStep.id : false;
			const isCompleted = ws.progressStatus === 'done';
			const actualCurrentOrder = actualCurrentStep?.stepOrder ?? Infinity;
			const isBefore = ws.stepOrder < actualCurrentOrder;
			const canRevisit = ws.canRevisit;

			const passedThrough = isCompleted || isBefore;

			let status: StepItem['status'];
			if (isCurrent) {
				status = 'current';
			} else if (passedThrough && canRevisit) {
				status = 'completed';
			} else if (passedThrough) {
				status = 'completed-locked';
			} else {
				status = 'upcoming';
			}

			const href =
				status === 'completed'
					? workflow_step_url(conversation.id, workflow_id, ws.id, isPreview) +
						queryString
					: undefined;

			return { id: ws.id, name: ws.name, status, href };
		})
	);

	let viewedIndex = $derived(sortedSteps.findIndex((ws) => ws.id === workflowStep.id));

	let introUrl = $derived(conversation_url(conversation.id, isPreview) + queryString);

	// Mid-navigation `data` still describes the step we're leaving, so the skeleton is picked
	// from the destination's tool.
	let navigatingToToolType = $derived.by(() => {
		const targetId = navigating.to?.params?.workflow_step_id;
		if (!targetId) return undefined;
		const target = sortedSteps.find((ws) => ws.id === targetId);
		if (!target) return undefined;
		return conversation.isLive ? target.toolConfig?.type : target.previewToolConfig?.type;
	});

	let showNavigationSkeleton = delayedFlag(() => navigating.to !== null, 150);

	let prevStepHref = $derived.by(() => {
		if (viewedIndex <= 0) return undefined;
		const prevItem = stepItems[viewedIndex - 1];
		if (!prevItem || prevItem.status !== 'completed') return undefined;
		return prevItem.href;
	});

	// Tools report back through callbacks. Each report is tagged with its step so a report from
	// the step we just left can never leak into the next one.
	type StepScoped<T> = { stepId: string; value: T };

	let toolSequence = $state.raw<StepScoped<ToolSequence>>();
	let toolCanContinue = $state.raw<StepScoped<boolean>>();
	let submittingStepId = $state<string>();
	let completionScreenStepId = $state<string>();

	// This page stays mounted between steps, so a finished submit has to be cleared here or
	// coming Back to that step finds its pager still spinning and locked.
	afterNavigate(() => {
		submittingStepId = undefined;
		completionScreenStepId = undefined;
	});

	function forThisStep<T>(scoped: StepScoped<T> | undefined): T | undefined {
		return scoped?.stepId === workflowStep.id ? scoped.value : undefined;
	}

	let currentSequence = $derived(forThisStep(toolSequence));
	let currentNextAction = $derived(currentSequence?.next);
	let currentPrevAction = $derived(currentSequence?.previous);
	let toolNeedsNoSignal = $derived.by(() => {
		const type = toolConfig?.type;
		return type === Learn.TOOL_NAME || type === LivedExperience.TOOL_NAME;
	});
	let canProceed = $derived(forThisStep(toolCanContinue) ?? toolNeedsNoSignal);
	let isSubmitting = $derived(submittingStepId === workflowStep.id);
	let isOnCompletionScreen = $derived(completionScreenStepId === workflowStep.id);

	// Empty until the tool reports progress, and full while the step completes so the bar moves
	// the moment Next is pressed (ADR-0047).
	let fill = $derived(
		isRevisiting || isSubmitting || isOnCompletionScreen ? 1 : (currentSequence?.progress ?? 0)
	);

	function handleSequenceChange(sequence: ToolSequence) {
		toolSequence = { stepId: workflowStep.id, value: sequence };
	}

	function handleCanContinueChange(value: boolean) {
		toolCanContinue = { stepId: workflowStep.id, value };
	}

	// A tool's own pages come before the step boundary (ADR-0047).
	let stepCanAdvance = $derived(currentNextAction !== undefined || canProceed || isRevisiting);
	let canGoBack = $derived(currentPrevAction !== undefined || prevStepHref !== undefined);
	let canGoForward = $derived(stepCanAdvance || !workflowStep.required);
	let forwardMode = $derived<ComponentProps<typeof StepPager>['forwardMode']>(
		stepCanAdvance || workflowStep.required ? 'next' : 'skip'
	);

	// Every destination keeps the current query string (such as ?embed=true), and the lint rule
	// only accepts a bare resolve() call, so `resolve(...) + queryString` would still fail it.
	function navigateTo(href: string, options?: Parameters<typeof goto>[1]) {
		// eslint-disable-next-line svelte/no-navigation-without-resolve
		return goto(href, options);
	}

	function goBack() {
		if (currentPrevAction) {
			currentPrevAction();
			return;
		}
		if (prevStepHref) navigateTo(prevStepHref);
	}

	function goForward() {
		if (currentNextAction) {
			currentNextAction();
			return;
		}
		// A skip skips the completion screen too (ADR-0064).
		if (forwardMode === 'skip') {
			proceed();
			return;
		}
		showCompletionScreen();
	}

	// Progress is written on Proceed, not here (ADR-0064).
	function showCompletionScreen() {
		completionScreenStepId = workflowStep.id;
	}

	// Mirrors where proceed() lands, so the last step's button reads Finish.
	let proceedFinishesWorkflow = $derived.by(() => {
		const laterSteps = sortedSteps.slice(viewedIndex + 1);
		if (isRevisiting) {
			return actualCurrentStep === null && !laterSteps.some((ws) => ws.canRevisit);
		}
		if (recordsProgress) {
			return sortedSteps.every(
				(ws) => ws.id === workflowStep.id || ws.progressStatus === 'done'
			);
		}
		return laterSteps.length === 0;
	});

	function goToThankYouPage() {
		return navigateTo(thank_you_page(conversation.id, workflow_id, isPreview) + queryString);
	}

	function goToNextRevisitableStep() {
		const currentIdx = sortedSteps.findIndex((ws) => ws.id === workflowStep.id);
		const nextRevisitable = sortedSteps.slice(currentIdx + 1).find((ws) => ws.canRevisit);
		const target = nextRevisitable ?? actualCurrentStep;
		if (!target) return goToThankYouPage();
		return navigateTo(
			workflow_step_url(conversation.id, workflow_id, target.id, isPreview) + queryString
		);
	}

	async function completeLiveStep() {
		await apiClient.SetUserProgress(
			{ status: 'done' },
			{
				params: {
					workflow_id: workflowStep.workflowId,
					conversation_id: conversation.id,
					workflow_step_id: workflowStep.id
				},
				headers: { 'Content-Type': 'application/json' }
			}
		);

		// Not invalidate(): this page's load would redirect a finished step to /next,
		// rejecting the invalidate and firing a spurious error toast.
		await navigateTo(
			next_workflow_step_url(conversation.id, workflowStep.workflowId) + queryString,
			{ invalidateAll: true }
		);
	}

	function goToNextPreviewStep() {
		const next = workflowSteps.find((w) => w.stepOrder === workflowStep.stepOrder + 1);
		if (!next) return goToThankYouPage();
		return navigateTo(
			workflow_step_url(conversation.id, workflow_id, next.id, isPreview) + queryString
		);
	}

	async function proceed() {
		if (isSubmitting) return;
		submittingStepId = workflowStep.id;

		const completed = await tryCatchAsync<void, Error>(() => {
			if (isRevisiting) return goToNextRevisitableStep();
			if (recordsProgress) return completeLiveStep();
			return goToNextPreviewStep();
		});

		if (completed.err !== null) {
			notifications.send({
				message: 'Something unexpected happened. Try again shortly',
				priority: 'ERROR'
			});
		}
		submittingStepId = undefined;
	}
</script>

<svelte:head>
	<title>{pageTitle} - Comhairle</title>
</svelte:head>

{#if conversation && workflowStep && user}
	<StepShell class="min-h-0 grow">
		{#snippet header()}
			<div class="bg-background">
				<StepChrome
					steps={stepItems}
					currentIndex={viewedIndex}
					{fill}
					position={isOnCompletionScreen ? undefined : currentSequence?.position}
					{introUrl}
					preview={isPreview}
				/>
			</div>
		{/snippet}

		{#snippet content()}
			<!-- The step name scrolls away with the tool so it never sits over the tool's
			     content, and phones get the room back (ADR-0063). It stays put while Proceed
			     navigates away from the completion screen. -->
			{#if showNavigationSkeleton.current && !isOnCompletionScreen}
				<StepHeaderSkeleton />
			{:else}
				<StepHeader
					title={workflowStep.name}
					description={workflowStep.description}
					{availableDocuments}
					conversationId={conversation.id}
				/>
			{/if}
			<div class={cn(STEP_COLUMN_CLASS, 'flex grow flex-col pt-2')}>
				<!-- SvelteKit keeps this page mounted between steps, so the key drops the last tool's state. -->
				{#key workflowStep.id}
					{#if isOnCompletionScreen}
						<StepComplete />
					{:else if showNavigationSkeleton.current}
						{#if navigatingToToolType === HeyForm.TOOL_NAME}
							<HeyForm.UserUISkeleton />
						{:else}
							<LearnArticleSkeleton />
							{#if conversation?.chatBotId && conversation.enableQaChatBot && hasKnowledgeBaseDocs}
								<div class="mx-auto mt-6 w-full max-w-[65ch]">
									<LearningAssistantSkeleton />
								</div>
							{/if}
						{/if}
					{:else if toolConfig?.type === Learn.TOOL_NAME}
						<Learn.UserUI
							pages={toolConfig.pages}
							onSequenceChange={handleSequenceChange}
							{conversation}
							{availableDocuments}
							{hasKnowledgeBaseDocs}
							previewEmbeds={isPreview && !conversation.isLive}
						/>
					{:else if toolConfig?.type === Polis.TOOL_NAME}
						<Polis.UserUI
							user_id={user.id}
							polis_id={toolConfig.poll_id}
							polis_url={toolConfig.server_url}
							requiredVotes={toolConfig.required_votes}
							workflowStepId={workflowStep.id}
							{isPreview}
							onCanContinueChange={handleCanContinueChange}
							onSequenceChange={handleSequenceChange}
							onDone={showCompletionScreen}
							topic={toolConfig.topic}
							strictModeration={toolConfig.strict_moderation}
							showOnboarding={toolConfig.show_onboarding}
						/>
					{:else if toolConfig?.type === HeyForm.TOOL_NAME}
						<HeyForm.UserUI
							userId={user.id}
							surveyId={toolConfig.survey_id}
							surveyURL={toolConfig.survey_url}
							serverURL={toolConfig.server_url}
							onDone={showCompletionScreen}
							onSequenceChange={handleSequenceChange}
						/>
					{:else if toolConfig?.type === LivedExperience.TOOL_NAME}
						<LivedExperience.UserUI onSequenceChange={handleSequenceChange} />
					{:else if toolConfig?.type === ThinkingSpace.TOOL_NAME}
						<ThinkingSpace.UserUI
							workflowStepId={workflowStep.id}
							workflowId={workflowStep.workflowId}
							conversationId={conversation.id}
							userId={user.id}
							topic={toolConfig.topic}
							rootQuestions={toolConfig.root_questions}
							followUpRoundsCount={toolConfig.follow_up_rounds_count}
							requestUserSharePermission={workflowStep.requestUserSharePermission}
							initialPermissionToShareWithOrganizers={data.permissionToShareWithOrganizers}
							progressStatus={workflowStep.progressStatus}
							onDone={showCompletionScreen}
							onCanContinueChange={handleCanContinueChange}
							onSequenceChange={handleSequenceChange}
						/>
					{:else if toolConfig?.type === ElicitationBot.TOOL_NAME}
						<ElicitationBot.UserUI
							conversationId={conversation.id}
							workflowId={workflowStep.workflowId}
							workflowStepId={workflowStep.id}
							userId={user.id}
							topic={toolConfig.topic}
							onDone={showCompletionScreen}
							onCanContinueChange={handleCanContinueChange}
						/>
					{:else if toolConfig?.type === Prioritization.TOOL_NAME}
						<Prioritization.UserUI
							{workflowStep}
							conversation={{
								primaryLocale: conversation.primaryLocale,
								isLive: conversation.isLive,
								supportedLanguages: conversation.supportedLanguages
							}}
							participantId={user.id}
							onDone={showCompletionScreen}
							onCanContinueChange={handleCanContinueChange}
							onSequenceChange={handleSequenceChange}
						/>
					{:else if toolConfig?.type === 'demographicform'}
						<DemographicsForm.UserUI
							organizationId={conversation.organizationId}
							formId={toolConfig.form_id}
							onDone={showCompletionScreen}
							onSequenceChange={handleSequenceChange}
						/>
					{/if}
				{/key}
			</div>
		{/snippet}

		{#snippet bar()}
			{#if isOnCompletionScreen}
				<StepProceedBar
					finishes={proceedFinishesWorkflow}
					loading={isSubmitting}
					onProceed={proceed}
				/>
			{:else}
				<StepPager
					{forwardMode}
					nextLabel={currentNextAction ? currentSequence?.nextLabel : undefined}
					{canGoBack}
					{canGoForward}
					loading={isSubmitting}
					blockedReason={currentSequence?.blockedReason}
					onBack={goBack}
					onForward={goForward}
				>
					{#snippet aside()}
						<DataProtocolLink
							stepName={workflowStep.name}
							text={workflowStep.dataProtocol}
							toolType={toolConfig?.type}
							{availableDocuments}
							conversationId={conversation.id}
						/>
					{/snippet}
				</StepPager>
			{/if}
		{/snippet}
	</StepShell>
{:else}
	<main id={MAIN_CONTENT_ID} tabindex="-1" class="outline-none">
		<h1>{m.step_not_found()}</h1>
	</main>
{/if}
