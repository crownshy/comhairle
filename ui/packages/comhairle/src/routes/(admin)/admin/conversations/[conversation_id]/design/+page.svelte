<script lang="ts">
	import type { WorkflowStepWithTranslationsDto } from '@crownshy/api-client/api';
	import { tick } from 'svelte';
	import { invalidate } from '$app/navigation';
	import { apiClient } from '@crownshy/api-client/client';
	import { notifications } from '$lib/notifications.svelte';
	import { saveTranslation } from '$lib/components/Translation/translationUtils';
	import DraggableList from '$lib/components/DraggableList.svelte';
	import { Button } from '$lib/components/ui/button';
	import * as DropdownMenu from '$lib/components/ui/dropdown-menu';
	import * as AlertDialog from '$lib/components/ui/alert-dialog';
	import { toolMeta, toolInfoUrl, canRevisitTool, type ToolType } from '$lib/tool_meta';
	import type { ConversationTemplate } from '$lib/conversation_templates';
	import TemplatePickerDialog from '$lib/components/TemplatePickerDialog.svelte';
	import { newStepHighlight } from '$lib/stores/newStepHighlight.svelte';
	import { moveItem } from '$lib/utils/reorder';
	import { cn } from '$lib/utils';
	import Pencil from '@lucide/svelte/icons/pencil';
	import Trash2 from '@lucide/svelte/icons/trash-2';
	import ChevronDown from '@lucide/svelte/icons/chevron-down';
	import ArrowUp from '@lucide/svelte/icons/arrow-up';
	import ArrowDown from '@lucide/svelte/icons/arrow-down';
	import MoreVertical from '@lucide/svelte/icons/ellipsis-vertical';
	import Plus from '@lucide/svelte/icons/plus';
	import Import from '@lucide/svelte/icons/import';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import GripVertical from '@lucide/svelte/icons/grip-vertical';
	import Info from '@lucide/svelte/icons/info';
	import { resolve } from '$app/paths';
	import { Skeleton } from '$lib/components/ui/skeleton';
	import { getAddStepDialogContext } from './context';
	import { key } from '$lib/utils/invalidationKey';
	import { DEFAULT_LOCALE } from '$lib/utils/constants';
	import { tryCatchAsync, tryFetch } from '$lib/utils/errorHandling';
	import { permissions } from '$lib/permissions.svelte';
	import ErrorMessage from '$lib/components/ErrorMessage.svelte';
	import { useTour } from '$lib/tours/useTour.svelte';
	import { processDesignTour } from './tour';
	import FileInput from '$lib/components/FileInput.svelte';
	import * as Dialog from '$lib/components/ui/dialog';
	import Spinner from '$lib/components/ui/spinner/spinner.svelte';
	import { Badge } from '$lib/components/ui/badge';

	useTour(() => processDesignTour);

	const { data } = $props();
	const { conversation } = $derived(data);

	const canUpdate = $derived(
		permissions.can('conversation', 'conversation_update', conversation.id)
	);
	const canTranslate = $derived(canUpdate && permissions.can('system', 'translate'));

	const addStepDialogContext = getAddStepDialogContext();

	let workflow = $derived(data.workflows[0]);
	let reorderedSteps = $state<WorkflowStepWithTranslationsDto[] | undefined>(undefined);

	// FIX: Change to use https://svelte.dev/docs/svelte/declaration-tags, once we update to Svelte 5.56
	$effect(() => {
		data.streamedWorkflows.then((result) => {
			if (result.ok !== null) {
				reorderedSteps = result.ok.current.steps;
			}
		});
	});

	// --- Ephemeral UI state ---
	let editingId = $state<string | null>(null);
	let editValue = $state('');
	let boardEl = $state<HTMLDivElement | null>(null);

	// --- Templates (re-seed the whole workflow) ---
	// The workflow doesn't persist which template it came from, and steps drift once
	// the admin edits them, so the trigger reads "Choose from templates" rather than
	// naming a current template it can't actually know.
	type TemplateChoice = { kind: 'blank' } | { kind: 'template'; template: ConversationTemplate };

	let templatePickerOpen = $state(false);
	let pendingChoice = $state<TemplateChoice | null>(null);
	let templateDialogOpen = $state(false);
	let applyingTemplate = $state(false);

	let pendingLabel = $derived(
		pendingChoice?.kind === 'template' ? pendingChoice.template.name : 'Blank'
	);

	/**
	 * Stage a choice. An empty workflow has nothing to destroy, so it skips straight
	 * past the replace-warning instead of asking about steps that don't exist.
	 */
	function chooseTemplate(choice: TemplateChoice) {
		if (!canUpdate) return;
		pendingChoice = choice;
		templatePickerOpen = false;
		if (reorderedSteps?.length === 0) {
			applyTemplate();
		} else {
			templateDialogOpen = true;
		}
	}

	async function applyTemplate() {
		if (!canUpdate) return;
		const choice = pendingChoice;
		if (!choice) return;
		if (reorderedSteps === undefined) return;

		applyingTemplate = true;

		const result = await tryCatchAsync(async (ok, err) => {
			for (let i = 0; i < reorderedSteps!.length; i++) {
				const step = reorderedSteps![i];
				const response = await tryCatchAsync(() =>
					apiClient.DeleteConversationWorkflowStep(undefined, {
						params: {
							conversation_id: conversation.id,
							workflow_id: workflow.id,
							workflow_step_id: step.id
						}
					})
				);

				if (response.err !== null) {
					console.error(response.err);
					notifications.send({
						priority: 'ERROR',
						message: 'Failed to delete steps, please try again'
					});
					throw err(response.err);
				}
			}

			// Templates may also declare creationEvents, but those belong to conversation
			// creation; re-templating an existing conversation only touches its steps.
			const steps = choice.kind === 'blank' ? [] : choice.template.creationSteps;

			for (let i = 0; i < steps.length; i++) {
				const step = steps[i];
				const response = await tryCatchAsync(() =>
					apiClient.CreateConversationWorkflowStep(
						{
							name: step.name,
							description: step.description,
							is_offline: step.is_offline,
							activation_rule: 'manual',
							step_order: i + 1,
							// Template configs are structurally looser than the endpoint's
							// zod-inferred union (string vs literal `type`).
							tool_setup: step.tool_setup as Parameters<
								typeof apiClient.CreateConversationWorkflowStep
							>[0]['tool_setup'],
							required: step.required
						},
						{
							params: {
								conversation_id: conversation.id,
								workflow_id: workflow.id
							}
						}
					)
				);

				if (response.err !== null) {
					console.error(response.err);
					notifications.send({
						priority: 'ERROR',
						message: 'Failed to create steps, please try again'
					});
					throw err(response.err);
				}
			}

			return ok(true);
		});

		await invalidate(key('admin/conversation/design/workflow'));
		applyingTemplate = false;
		pendingChoice = null;
		templateDialogOpen = false;

		if (result.err !== null) {
			notifications.send({ priority: 'ERROR', message: 'Failed to apply template' });
			return;
		}

		notifications.send({ priority: 'INFO', message: 'Template applied' });
	}

	function stepType(step: WorkflowStepWithTranslationsDto): ToolType | undefined {
		return step.previewToolConfig?.type ?? step.toolConfig?.type;
	}

	async function patchStep(step: WorkflowStepWithTranslationsDto, body: Record<string, unknown>) {
		if (!canUpdate) return;
		await apiClient.UpdateConversationWorkflowStep(body, {
			params: {
				conversation_id: conversation.id,
				workflow_id: workflow.id,
				workflow_step_id: step.id
			}
		});
	}

	// --- Reorder (drag + buttons share the same commit) ---
	function handleReorder(next: WorkflowStepWithTranslationsDto[]) {
		if (!canUpdate) return;
		reorderedSteps = next;
	}

	async function handleCommit(next: WorkflowStepWithTranslationsDto[]) {
		if (!canUpdate) return;
		for (let i = 0; i < next.length; i++) {
			const step = next[i];
			if (step.stepOrder !== i + 1) {
				try {
					await patchStep(step, { step_order: i + 1 });
				} catch (e) {
					console.error(e);
					notifications.send({ priority: 'ERROR', message: 'Failed to reorder steps' });
					await invalidate(key('admin/conversation/design/workflow'));
					return;
				}
			}
		}
		await invalidate(key('admin/conversation/design/workflow'));
	}

	// Non-drag reorder: keyboard/click alternative for devices where drag is awkward.
	function moveStep(index: number, direction: -1 | 1) {
		if (!canUpdate || !reorderedSteps) {
			return;
		}
		const next = moveItem(reorderedSteps, index, direction);
		if (next === reorderedSteps) return;
		reorderedSteps = next;
		handleCommit(next);
	}

	// --- Required / revisitable ---
	type StepFlag = 'required' | 'canRevisit';
	const FLAG_FIELD: Record<StepFlag, string> = {
		required: 'required',
		canRevisit: 'can_revisit'
	};

	async function setStepFlag(
		step: WorkflowStepWithTranslationsDto,
		flag: StepFlag,
		value: boolean
	) {
		if (!canUpdate || !reorderedSteps) return;
		const previous = reorderedSteps;
		// Show the change straight away, and put it back if the save fails.
		reorderedSteps = reorderedSteps.map((candidate) =>
			candidate.id === step.id ? { ...candidate, [flag]: value } : candidate
		);
		const result = await tryCatchAsync(() => patchStep(step, { [FLAG_FIELD[flag]]: value }));
		if (result.err !== null) {
			reorderedSteps = previous;
			notifications.send({
				priority: 'ERROR',
				message: 'Could not update the step. Please try again.'
			});
			return;
		}
		await invalidate(key('admin/conversation/design/workflow'));
	}

	// --- Inline name edit ---
	function startEdit(step: WorkflowStepWithTranslationsDto) {
		if (!canTranslate) return;
		editingId = step.id;
		editValue = step.name;
	}

	async function commitEdit(step: WorkflowStepWithTranslationsDto) {
		if (!canTranslate) return;
		const name = editValue.trim();
		editingId = null;
		if (!name || name === step.name) return;
		// The step name is translated text content, saved via the translation endpoint
		// (keyed by its textContent id) — not a plain `name` field on the step.
		const textContentId = step.translations?.name?.textContent?.id;
		if (!textContentId) {
			notifications.send({ priority: 'ERROR', message: 'Failed to rename step' });
			return;
		}

		const result = await tryCatchAsync(() =>
			saveTranslation(textContentId, conversation.primaryLocale ?? DEFAULT_LOCALE, name)
		);

		if (result.err !== null) {
			console.error(result.err);
			notifications.send({ priority: 'ERROR', message: 'Failed to rename step' });
			return;
		}

		await invalidate(key('admin/conversation/workflow'));
	}

	// --- Delete ---
	async function deleteStep(step: WorkflowStepWithTranslationsDto) {
		if (!canUpdate) return;
		const result = await tryCatchAsync(() =>
			apiClient.DeleteConversationWorkflowStep(undefined, {
				params: {
					conversation_id: conversation.id,
					workflow_id: workflow.id,
					workflow_step_id: step.id
				}
			})
		);

		if (result.err !== null) {
			console.error(result.err);
			notifications.send({ priority: 'ERROR', message: 'Failed to delete step' });
			return;
		}

		await invalidate(key('admin/conversation/workflow'));
		notifications.send({ priority: 'INFO', message: 'Step deleted' });
	}

	// --- Scroll a step just created via the AddStepDialog into view and briefly highlight
	//     it, so it's clear which card is the one just added (the dialog is owned by the
	//     layout, so it hands the new id over via `newStepHighlight`). ---
	let highlightedStepId = $state<string | null>(null);
	// Plain handle so the highlight's own timer isn't torn down when this effect re-runs
	// after we clear `newStepHighlight` below.
	let highlightTimer: ReturnType<typeof setTimeout> | undefined;

	$effect(() => {
		const pending = newStepHighlight.id;
		if (!pending) return;
		// Wait until the invalidated steps actually include the new one.
		if (!reorderedSteps?.some((s) => s.id === pending)) return;
		newStepHighlight.clear();
		highlightedStepId = pending;
		tick().then(() => {
			boardEl
				?.querySelector(`[data-step-id="${pending}"]`)
				?.scrollIntoView({ behavior: 'smooth', block: 'center' });
		});
		clearTimeout(highlightTimer);
		highlightTimer = setTimeout(() => {
			if (highlightedStepId === pending) highlightedStepId = null;
		}, 2500);
	});

	let importFile = $state<File | null>(null);
	let openImportModal = $state(false);
	let importing = $state(false);

	async function importWorkflowStep(file: File) {
		if (importing) return;
		importing = true;
		const formData = new FormData();
		formData.append('file', file);

		const response = await tryFetch(
			`/api/conversation/${conversation.id}/workflow/${workflow.id}/workflow_step/import`,
			{ method: 'POST', body: formData }
		);

		if (response.err !== null) {
			importing = false;
			return notifications.send({
				priority: 'ERROR',
				message: response.err.message
			});
		}

		importing = false;
		openImportModal = false;
		importFile = null;
		const refreshed = await tryCatchAsync(() => invalidate(key('admin/conversation/workflow')));
		if (refreshed.err !== null) {
			notifications.send({ priority: 'ERROR', message: 'Step imported, but refresh failed' });
		}
	}
</script>

<svelte:head>
	<title>Design {conversation.title} - Comhairle Admin</title>
</svelte:head>

<!-- Full-bleed surface; the design tab has no page padding. overflow-hidden makes this
	 an independent scroll boundary so the list can't push the sidebar-inset past the
	 viewport. Only the inner column scrolls. -->
<div class="bg-admin-background flex min-h-0 w-full flex-1 overflow-hidden">
	<div bind:this={boardEl} class="min-h-0 flex-1 overflow-auto">
		<!-- Same gutter and centred column as TabContent. -->
		<div class="px-gutter pt-page-top pb-8">
			<div class="max-w-admin mx-auto flex w-full flex-col gap-4">
				<!-- Toolbar. The section header above provides the page title. -->
				<div class="flex shrink-0 items-center justify-between gap-2">
					<h2 class="text-xl font-bold">Process steps</h2>
					<DropdownMenu.Root>
						<DropdownMenu.Trigger
							data-tour="choose-template"
							class="bg-card border-primary text-primary flex h-8 shrink-0 items-center gap-2 self-end rounded-full border px-3 py-4 text-sm font-medium shadow-sm sm:self-auto"
						>
							Choose from templates
							<ChevronDown class="size-3" />
						</DropdownMenu.Trigger>
						<DropdownMenu.Content align="end" class="w-56">
							<DropdownMenu.Item
								disabled={reorderedSteps?.length === 0}
								onSelect={() => chooseTemplate({ kind: 'blank' })}
							>
								Start from blank
							</DropdownMenu.Item>
							<DropdownMenu.Item onSelect={() => (templatePickerOpen = true)}>
								Choose from templates
							</DropdownMenu.Item>
						</DropdownMenu.Content>
					</DropdownMenu.Root>
				</div>

				{#await data.streamedWorkflows}
					{#each { length: 3 }}
						<div
							class="border-border bg-card flex items-center gap-4 rounded-xl border p-4"
						>
							<Skeleton class="bg-primary/10 size-5 shrink-0 rounded" />
							<Skeleton class="bg-primary/20 size-6 shrink-0 rounded-lg" />
							<div class="flex min-w-0 flex-1 flex-col gap-2">
								<Skeleton class="bg-primary/15 h-5 w-48 max-w-full rounded-md" />
								<Skeleton class="bg-primary/10 h-4 w-24 rounded-md" />
							</div>
							<Skeleton class="bg-primary/10 size-9 shrink-0 rounded-md" />
						</div>
					{/each}
				{:then workflows}
					{#if workflows.err !== null}
						<ErrorMessage>Could not load workflows, please try again</ErrorMessage>
					{:else if workflows.ok.current.steps.length === 0}
						<div
							class="border-border bg-card text-muted-foreground flex flex-col items-center justify-center gap-3 rounded-xl border border-dashed p-12 text-center"
						>
							<p class="text-sm">No steps yet. Add your first step to get started.</p>
							<Button onclick={() => addStepDialogContext.open()}>
								<Plus class="size-4" />
								Add step
							</Button>
						</div>
					{:else}
						{#if reorderedSteps !== undefined}
							<p data-tour="step-flags-key" class="text-muted-foreground text-sm">
								<span class="text-destructive" aria-hidden="true">*</span> Required:
								participants can't skip it.
								<span class="font-medium">Revisitable:</span> participants can go back
								to it
							</p>
							<DraggableList
								items={reorderedSteps}
								onReorder={handleReorder}
								onCommit={handleCommit}
								dragDisabled={editingId !== null}
								dropTargetStyle={{}}
								class="flex flex-col gap-2.5"
								flipDurationMs={200}
							>
								{#snippet children(step, index)}
									{@const type = stepType(step)}
									{@const meta = toolMeta(type)}
									{@const revisitAllowed = canRevisitTool(type)}
									<!-- Single-row card. The step name is a stretched link making the whole card navigate to Configure; the actions menu sits above it (z-10) so its clicks win. Pointer cursor + hover lift read as clickable. -->
									<div
										data-step-id={step.id}
										class={cn(
											'bg-card group hover:border-primary/50 border-border relative flex cursor-pointer items-center gap-4 rounded-xl border p-4 transition-all hover:shadow-md',
											highlightedStepId === step.id &&
												'ring-primary ring-offset-muted ring-2 ring-offset-2'
										)}
									>
										<!-- Drag handle. The whole card is draggable; this grip is the affordance that signals it. Sits above the stretched link. -->
										<GripVertical
											class="text-muted-foreground group-hover:text-foreground relative z-10 size-5 shrink-0 cursor-grab transition-colors"
											aria-hidden="true"
										/>

										<div
											class="bg-primary text-primary-foreground flex size-6 shrink-0 items-center justify-center rounded-lg text-sm font-bold"
										>
											{index + 1}
										</div>

										<div class="flex min-w-0 flex-1 flex-col">
											{#if editingId === step.id}
												<!-- svelte-ignore a11y_autofocus -->
												<input
													autofocus
													bind:value={editValue}
													onblur={() => commitEdit(step)}
													onkeydown={(e) => {
														if (e.key === 'Enter') commitEdit(step);
														if (e.key === 'Escape') editingId = null;
													}}
													class="border-input relative z-10 rounded border px-1 text-base outline-none"
												/>
											{:else}
												<div class="flex min-w-0 items-baseline gap-1">
													<a
														href={resolve(
															'/(admin)/admin/conversations/[conversation_id]/design/step/[step_id]',
															{
																conversation_id: conversation.id,
																step_id: step.id
															}
														)}
														class="text-foreground group-hover:text-primary truncate text-lg font-medium transition-colors outline-none after:absolute after:inset-0 after:content-['']"
													>
														{step.name}
													</a>{#if step.required}
														<span
															class="text-destructive shrink-0 text-lg font-medium"
															aria-hidden="true">*</span
														>
													{/if}
												</div>
											{/if}
											<div class="flex flex-wrap items-center gap-2">
												<span class="text-primary text-sm font-medium">
													{meta?.displayName ?? type}
												</span>{#if step.canRevisit}
													<Badge variant="secondary" class="text-sm"
														>Revisitable</Badge
													>
												{/if}
											</div>
										</div>

										<!-- Inline reorder arrows: a desktop-only quick path that reveals on card hover / keyboard focus. Duplicates the Move up/down menu items (kept for touch and the menu-driven flow). -->
										<div
											class="relative z-10 hidden shrink-0 items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100 sm:flex"
										>
											<button
												type="button"
												aria-label="Move step up"
												disabled={index === 0}
												onclick={() => moveStep(index, -1)}
												class="text-muted-foreground hover:text-foreground hover:bg-accent flex size-8 items-center justify-center rounded-md transition-colors disabled:pointer-events-none disabled:opacity-30"
											>
												<ArrowUp class="size-4" />
											</button>
											<button
												type="button"
												aria-label="Move step down"
												disabled={index ===
													(reorderedSteps?.length ?? 1) - 1}
												onclick={() => moveStep(index, 1)}
												class="text-muted-foreground hover:text-foreground hover:bg-accent flex size-8 items-center justify-center rounded-md transition-colors disabled:pointer-events-none disabled:opacity-30"
											>
												<ArrowDown class="size-4" />
											</button>
										</div>

										<!-- Actions menu (above the stretched link). All step actions live here to keep the card uncluttered; the whole card is draggable, and Move up/down provide a no-drag reorder path. -->
										<div class="relative z-10 shrink-0">
											<DropdownMenu.Root>
												<DropdownMenu.Trigger
													aria-label="Step actions"
													class="text-muted-foreground hover:text-foreground hover:bg-accent flex size-9 items-center justify-center rounded-md transition-colors"
												>
													<MoreVertical class="size-5" />
												</DropdownMenu.Trigger>
												<DropdownMenu.Content align="end">
													<DropdownMenu.Item
														disabled={index === 0}
														onSelect={() => moveStep(index, -1)}
													>
														<ArrowUp class="size-4" /> Move up
													</DropdownMenu.Item>
													<DropdownMenu.Item
														disabled={index ===
															(reorderedSteps?.length ?? 1) - 1}
														onSelect={() => moveStep(index, 1)}
													>
														<ArrowDown class="size-4" /> Move down
													</DropdownMenu.Item>
													<DropdownMenu.Item
														onSelect={() => startEdit(step)}
													>
														<Pencil class="size-4" /> Rename
													</DropdownMenu.Item>
													{#if type === 'heyform' || type === 'learn'}
														<DropdownMenu.Item>
															<!-- eslint-disable svelte/no-navigation-without-resolve -- toolInfoUrl returns a resolved path -->
															<a
																href={`/api/conversation/${conversation.id}/workflow/${workflow.id}/workflow_step/${step.id}/export`}
																download
																class="flex w-full items-center gap-2"
															>
																<Info class="size-4" /> Export
															</a>
															<!-- eslint-enable svelte/no-navigation-without-resolve -->
														</DropdownMenu.Item>
													{/if}
													<DropdownMenu.Separator />
													<DropdownMenu.CheckboxItem
														checked={step.required}
														disabled={!canUpdate}
														onCheckedChange={(value) =>
															setStepFlag(step, 'required', value)}
													>
														Required
													</DropdownMenu.CheckboxItem>
													<DropdownMenu.CheckboxItem
														checked={revisitAllowed && step.canRevisit}
														disabled={!canUpdate || !revisitAllowed}
														onCheckedChange={(value) =>
															setStepFlag(step, 'canRevisit', value)}
													>
														Revisitable
													</DropdownMenu.CheckboxItem>

													<DropdownMenu.Separator />
													<DropdownMenu.Item>
														<!-- eslint-disable svelte/no-navigation-without-resolve -- toolInfoUrl returns a resolved path -->
														<a
															href={toolInfoUrl(type)}
															target="_blank"
															class="flex w-full items-center gap-2"
														>
															<Info class="size-4" /> Learn more
														</a>
														<!-- eslint-enable svelte/no-navigation-without-resolve -->
													</DropdownMenu.Item>
													<DropdownMenu.Separator />
													<DropdownMenu.Item
														class="text-destructive"
														onSelect={() => deleteStep(step)}
													>
														<Trash2 class="size-4" /> Delete
													</DropdownMenu.Item>
												</DropdownMenu.Content>
											</DropdownMenu.Root>
										</div>
									</div>
								{/snippet}
							</DraggableList>
						{/if}

						<div>
							<Button variant="outline" onclick={() => addStepDialogContext.open()}>
								<Plus class="size-4" />
								Add step
							</Button>
							<Button
								variant="ghost"
								onclick={() => (openImportModal = true)}
								title="Import step from JSON export file"
							>
								<Import class="size-4" />
								Import step
							</Button>
						</div>
					{/if}
				{/await}
			</div>
		</div>
	</div>
</div>

<TemplatePickerDialog
	bind:open={templatePickerOpen}
	submitting={applyingTemplate}
	description="Select a workflow template from the options below. Applying it replaces the steps this conversation has now."
	confirmLabel="Apply template"
	onConfirm={(template) => chooseTemplate({ kind: 'template', template })}
/>

<Dialog.Root
	open={openImportModal}
	onOpenChange={(open) => {
		if (importing) return;
		openImportModal = open;
		if (!open) importFile = null;
	}}
>
	<Dialog.Content class="sm:max-w-md">
		<Dialog.Header>
			<Dialog.Title>Select a file to import from</Dialog.Title>
		</Dialog.Header>
		<FileInput
			name="import_files"
			accept=".json"
			disabled={importing}
			onfile={(file) => (importFile = file)}
			oninvalidfile={() => (importFile = null)}
		/>
		<Dialog.Footer class="gap-2 sm:gap-2">
			<Button
				disabled={!importFile || importing}
				onclick={() => importFile && importWorkflowStep(importFile)}
				>{#if importing}<Spinner />{:else}Import{/if}</Button
			>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>

<AlertDialog.Root bind:open={templateDialogOpen}>
	<AlertDialog.Content>
		<AlertDialog.Header>
			<AlertDialog.Title>Apply the “{pendingLabel}” template?</AlertDialog.Title>
			<AlertDialog.Description>
				This replaces the entire workflow. Every current step, its configuration and any
				collected data will be permanently deleted and cannot be recovered.
			</AlertDialog.Description>
		</AlertDialog.Header>
		<AlertDialog.Footer class="flex-col-reverse sm:flex-row">
			<AlertDialog.Cancel class="w-full sm:w-auto" disabled={applyingTemplate}>
				Cancel
			</AlertDialog.Cancel>
			<AlertDialog.Action
				class="bg-destructive hover:bg-destructive/90 w-full text-white sm:w-auto"
				disabled={!canUpdate || applyingTemplate}
				onclick={(e) => {
					e.preventDefault();
					applyTemplate();
				}}
			>
				{#if applyingTemplate}
					<LoaderCircle class="mr-2 size-4 animate-spin" />
				{/if}
				Replace workflow
			</AlertDialog.Action>
		</AlertDialog.Footer>
	</AlertDialog.Content>
</AlertDialog.Root>
