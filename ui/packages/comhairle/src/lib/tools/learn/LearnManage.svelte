<script lang="ts">
	import {
		type ConversationWithTranslations,
		type ComhairleDocument
	} from '@crownshy/api-client/api';
	import { apiClient } from '@crownshy/api-client/client';
	import { invalidate } from '$app/navigation';
	import { notifications } from '$lib/notifications.svelte';
	import { Button } from '$lib/components/ui/button';
	import TranslatableField from '$lib/components/Translation/TranslatableField.svelte';
	import { createLearnSource } from './createLearnSource.svelte';
	import { Skeleton } from '$lib/components/ui/skeleton';
	import DraggableList from '$lib/components/DraggableList.svelte';
	import { tryCatchAsync } from '$lib/utils/errorHandling';
	import { onMount } from 'svelte';
	import GripVertical from '@lucide/svelte/icons/grip-vertical';
	import Info from '@lucide/svelte/icons/info';
	import Trash2 from '@lucide/svelte/icons/trash-2';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import { dragHandle } from 'svelte-dnd-action';
	import Pages, { type ExtendedLocalizedPage } from './Pages.svelte';
	import type {
		InstancedToolConfig,
		WorkflowStepWithTranslationsAndTool
	} from '$lib/tools/types';
	import * as Tooltip from '$lib/components/ui/tooltip';
	import { guardUnsavedChanges } from '$lib/utils/unsavedChangesGuard.svelte';
	import type { Locale } from '$lib/paraglide/runtime';
	import { key } from '$lib/utils/invalidationKey';
	import { permissions } from '$lib/permissions.svelte';
	import ContentRenderer from '$lib/components/RichTextEditor/ContentRenderer/ContentRenderer.svelte';
	import type { EmbeddableStep } from '$lib/components/RichTextEditor/ReportEmbedControls.svelte';

	interface Props {
		conversationId: string;
		conversation: ConversationWithTranslations;
		workflowStep: WorkflowStepWithTranslationsAndTool<'learn'>;
		isLive: boolean;
		/** Earlier steps whose live results a page can embed (ADR-0075). */
		reportEmbedSteps?: EmbeddableStep[];
	}

	let {
		conversationId,
		conversation,
		workflowStep,
		isLive,
		reportEmbedSteps = []
	}: Props = $props();
	const canEdit = $derived(
		permissions.can('conversation', 'conversation_update', conversationId)
	);

	let isInitialLoad = $state(true);
	let primaryLocale = $derived<Locale>((conversation.primaryLocale as Locale) ?? 'en');
	let supportedLanguages = $derived<Locale[]>(
		(conversation.supportedLanguages as Locale[]) ?? ['en']
	);

	// FIX: Remove this after the types have been fixed on the backend
	type LearnToolConfig = Exclude<InstancedToolConfig<'learn'>, 'pages'> & {
		pages: ExtendedLocalizedPage[][];
	};
	let sourceConfig: LearnToolConfig = $derived(
		(isLive ? workflowStep.toolConfig : workflowStep.previewToolConfig) as LearnToolConfig
	);

	const pages = new Pages();

	// Learn's page model plugs into the shared TranslatableField via this adapter (ADR-0005): the
	// field renders the current page as if it were any other translatable field.
	const translationSource = createLearnSource({
		pages,
		getScope: () => ({ type: 'conversation', id: conversationId }),
		getPrimaryLocale: () => primaryLocale,
		getSupportedLanguages: () => supportedLanguages
	});

	// Warn on refresh / navigate-away while a page edit hasn't finished saving. `areDirty` stays true
	// until a save succeeds (and after a failed save), so this covers the mid-save refresh case.
	guardUnsavedChanges(() => pages.areDirty);

	async function save(pagesToSave: ExtendedLocalizedPage[][]) {
		if (!canEdit) throw new Error('Edit access is required to save Learn pages');
		const configToSave: Props['workflowStep']['toolConfig'] = {
			type: 'learn',
			pages: pagesToSave
		};

		const response = await tryCatchAsync(() =>
			apiClient.UpdateConversationWorkflowStep(
				isLive ? { tool_config: configToSave } : { preview_tool_config: configToSave },
				{
					params: {
						workflow_id: workflowStep.workflowId,
						conversation_id: conversationId,
						workflow_step_id: workflowStep.id
					}
				}
			)
		);

		if (response.err !== null) {
			notifications.send({ message: 'Failed to save changes', priority: 'ERROR' });
			// Bail before markSaved() so the page stays dirty and the user's edits survive for a retry;
			// Pages catches this and flips saveState to 'error'.
			throw response.err;
		}

		await invalidate(key('admin/conversation'));
		pages.markSaved();
	}

	pages.saveHandler(() => save(pages.toLocalizedPages()));

	pages.onMarkSaved(() => {
		lastPropsConfig = JSON.stringify({
			pages: sourceConfig?.pages
		});
	});

	onMount(() => {
		pages.load(sourceConfig?.pages ?? []);
	});

	let lastPropsConfig = $state<string>('');
	$effect(() => {
		const propsConfig = JSON.stringify({
			pages: sourceConfig.pages
		});
		if (propsConfig !== lastPropsConfig && !pages.areDirty) {
			pages.load(sourceConfig.pages);
			lastPropsConfig = propsConfig;
			if (isInitialLoad && pages.count > 0) {
				isInitialLoad = false;
			}
		}
	});

	// --- Document list for inline source document picker ---
	let availableDocuments = $state<ComhairleDocument[]>([]);

	$effect(() => {
		if (!conversationId) return;
		apiClient
			.ListDocuments({ params: { conversation_id: conversationId } })
			.then((docs) => {
				availableDocuments = docs.filter((d) => d.parse_status === 'DONE');
			})
			.catch(() => {
				availableDocuments = [];
			});
	});
</script>

<!-- Controls -->
<div class="flex flex-col gap-4">
	<!-- Top row: Page controls -->
	<div data-tour="learn-pages" class="flex items-center justify-between gap-4">
		<div class="flex items-center gap-2">
			{#if isInitialLoad}
				<Skeleton class="h-10 w-45" />
				<Skeleton class="h-10 w-24" />
				<Skeleton class="h-10 w-28" />
			{:else if canEdit}
				<DraggableList
					items={pages.order}
					onReorder={(order) => {
						if (canEdit) pages.reorder(order);
					}}
					class="bg-muted flex flex-row flex-wrap items-center gap-2 rounded-md p-2"
				>
					{#snippet children(item, i)}
						{@const itemId = Number(item.id)}
						<Button
							size="sm"
							variant={itemId === pages.currentId ? 'default' : 'secondary'}
							onclick={() => pages.switchTo(itemId)}
							class="rounded-md border border-transparent px-4 py-4"
						>
							<div use:dragHandle>
								<GripVertical
									class="cursor-grab {itemId === pages.currentId
										? 'text-primary-foreground'
										: ''}"
									size={16}
								/>
							</div>
							Page {i + 1}
						</Button>
					{/snippet}
				</DraggableList>
				<Button
					variant="ghost"
					size="sm"
					onclick={() => {
						if (canEdit) pages.new(primaryLocale);
					}}>+ Add Page</Button
				>
				<Tooltip.Root>
					<Tooltip.Trigger>
						{#snippet child({ props })}
							{#if pages.count >= 5}
								<TriangleAlert size={22} class="text-amber-400" {...props} />
							{:else}
								<Info size={22} {...props} />
							{/if}
						{/snippet}
					</Tooltip.Trigger>
					<Tooltip.Content
						>Most conversations work best with 5 pages or fewer</Tooltip.Content
					>
				</Tooltip.Root>
			{:else}
				<div class="flex flex-wrap items-center gap-2">
					{#each pages.order as item, index (item.id)}
						<Button
							size="sm"
							variant={Number(item.id) === pages.currentId ? 'default' : 'secondary'}
							onclick={() => pages.switchTo(Number(item.id))}
						>
							Page {index + 1}
						</Button>
					{/each}
				</div>
			{/if}
		</div>
	</div>

	<!-- Primary content editor + translation badges + dialog -->
	<div data-tour="learn-editor">
		{#if isInitialLoad}
			<div class="flex flex-col gap-2">
				<div class="overflow-hidden rounded-lg border">
					<div class="bg-muted/30 flex items-center gap-1 border-b p-2">
						<Skeleton class="h-8 w-8 rounded" />
						<Skeleton class="h-8 w-8 rounded" />
						<Skeleton class="h-8 w-8 rounded" />
					</div>
					<div class="p-4" style="min-height: 300px;">
						<Skeleton class="mb-3 h-4 w-3/4" />
						<Skeleton class="mb-3 h-4 w-full" />
						<Skeleton class="mb-3 h-4 w-5/6" />
						<Skeleton class="h-4 w-2/3" />
					</div>
				</div>
				<div class="flex gap-2">
					<Skeleton class="h-7 w-24 rounded-full" />
					<Skeleton class="h-7 w-24 rounded-full" />
				</div>
			</div>
		{:else if canEdit}
			<TranslatableField
				source={translationSource}
				{primaryLocale}
				{supportedLanguages}
				editorType="rich"
				minHeight="300px"
				dialogMinHeight="250px"
				dialogTitle="Translate"
				{availableDocuments}
				{conversationId}
				{reportEmbedSteps}
				reportEmbedSurface="learn"
			/>
		{:else}
			<div class="bg-card border-border rounded-lg border p-4">
				<ContentRenderer
					content={translationSource.contents[primaryLocale] ?? ''}
					{availableDocuments}
					{conversationId}
				/>
			</div>
		{/if}
	</div>
	{#if canEdit && pages.count > 1}
		<Button
			variant="destructiveOutline"
			onclick={() => {
				if (canEdit) pages.current.delete();
			}}><Trash2 /> Delete Page</Button
		>
	{/if}
</div>
