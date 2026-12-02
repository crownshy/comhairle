<script lang="ts">
	import { Badge } from '$lib/components/ui/badge';
	import TagBadge from './TagBadge.svelte';
	import Copy from '@lucide/svelte/icons/copy';
	import { Button } from '$lib/components/ui/button';
	import * as Table from '$lib/components/ui/table';
	import {
		SPECIAL_CATEGORY_TAG,
		specialCategoryCount,
		type SavedForm,
		type SavedQuestion
	} from './demographicModel';
	import Callout from '$lib/components/Callout.svelte';
	import { Plus } from '@lucide/svelte';

	type Props = {
		forms: SavedForm[];
		canEdit: boolean;
		questions: SavedQuestion[];
		highlightId?: string | null;
		onNew: () => void;
		onEdit: (formId: string) => void;
		onCopy: (formId: string) => void;
	};

	let { forms, questions, canEdit, onNew, onEdit, onCopy }: Props = $props();
</script>

{#if forms.length === 0}
	{#if canEdit}
		<Callout
			variant="muted"
			class="mx-auto flex flex-col items-center gap-y-3 border-dashed p-8"
		>
			No forms exist for this organisation yet
			<Button icon={Plus} onclick={onNew}>Add a new form</Button>
		</Callout>
	{/if}
{:else}
	<Table.Root>
		<Table.Header>
			<Table.Row>
				<Table.Head>Form</Table.Head>
				<Table.Head>Questions</Table.Head>
				<Table.Head>Status</Table.Head>
				{#if canEdit}
					<Table.Head>
						<span class="sr-only">Actions</span>
					</Table.Head>
				{/if}
			</Table.Row>
		</Table.Header>
		<Table.Body>
			{#each forms as form (form.id)}
				{@const special = specialCategoryCount(form, questions)}
				<Table.Row>
					<Table.Cell class="text-base font-semibold">
						<div class="w-28 truncate" title={form.name}>
							{#if form.publishedVersion === null}
								<Button
									type="button"
									variant="link"
									class="p-0 text-base font-medium"
									title="Continue editing this draft"
									onclick={() => onEdit(form.id)}
								>
									{form.name}
								</Button>
							{:else}
								{form.name}
							{/if}
						</div>
					</Table.Cell>
					<Table.Cell>
						<div class="flex flex-col items-start gap-1">
							<span class="text-muted-foreground text-sm font-medium">
								{form.questions.length} questions
							</span>
							{#if special > 0}
								<TagBadge
									tag={SPECIAL_CATEGORY_TAG}
									label="{special} special category"
								/>
							{/if}
						</div>
					</Table.Cell>
					<Table.Cell>
						<div class="flex flex-col items-start gap-1">
							<Badge variant={form.publishedVersion === null ? 'draft' : 'primary'}>
								{form.publishedVersion === null
									? 'Draft'
									: `Published v${form.publishedVersion}`}
							</Badge>
							{#if form.draftVersion !== null && form.publishedVersion !== null}
								<Badge variant="draft">Draft v{form.draftVersion}</Badge>
							{/if}
						</div>
					</Table.Cell>
					{#if canEdit}
						<Table.Cell>
							<div class="flex items-center justify-end gap-2">
								<Button
									variant="ghost"
									size="sm"
									class="text-foreground/80"
									onclick={() => onEdit(form.id)}
								>
									Edit
								</Button>
								<Button
									variant="ghost"
									size="icon"
									class="text-foreground/80 size-8"
									title="Duplicate form"
									aria-label={`Duplicate ${form.name}`}
									onclick={() => onCopy(form.id)}
									icon={Copy}
								/>
							</div>
						</Table.Cell>
					{/if}
				</Table.Row>
			{/each}
		</Table.Body>
	</Table.Root>
{/if}
