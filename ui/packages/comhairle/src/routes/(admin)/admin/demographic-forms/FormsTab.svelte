<script lang="ts">
	import { Badge } from '$lib/components/ui/badge';
	import TagBadge from './TagBadge.svelte';
	import Copy from '@lucide/svelte/icons/copy';
	import { Button } from '$lib/components/ui/button';
	import * as Table from '$lib/components/ui/table';
	import {
		SPECIAL_CATEGORY_TAG,
		shortId,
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

	let { forms, questions, canEdit, highlightId = null, onNew, onEdit, onCopy }: Props = $props();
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
	<div
		class="border-border bg-card overflow-hidden rounded-xl border [&_td]:py-3 [&_td]:align-middle [&_tr>*:first-child]:pl-4 [&_tr>*:last-child]:pr-4"
	>
		<Table.Root>
			<Table.Header class="bg-muted">
				<Table.Row>
					<Table.Head>ID</Table.Head>
					<Table.Head>Form</Table.Head>
					<Table.Head>Questions</Table.Head>
					<Table.Head>Status</Table.Head>
					{#if canEdit}<Table.Head class="w-24"
							><span class="sr-only">Actions</span></Table.Head
						>{/if}
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each forms as form (form.id)}
					{@const special = specialCategoryCount(form, questions)}
					<Table.Row
						class={form.id === highlightId ? 'bg-primary/15 hover:bg-primary/15' : ''}
					>
						<Table.Cell class="text-muted-foreground font-mono text-sm">
							{shortId('F', form.id)}
						</Table.Cell>
						<Table.Cell>
							{#if form.publishedVersion === null}
								<button
									type="button"
									class="text-primary hover:text-primary/80 rounded text-left text-base font-medium hover:underline focus-visible:ring-2 focus-visible:outline-none"
									title="Continue editing this draft"
									onclick={() => onEdit(form.id)}
								>
									{form.name}
								</button>
							{:else}
								<span class="text-base font-medium">{form.name}</span>
							{/if}
						</Table.Cell>
						<Table.Cell>
							<div class="flex flex-col items-start gap-1">
								<span class="text-base">{form.questions.length} questions</span>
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
								<Badge
									variant={form.publishedVersion === null ? 'draft' : 'primary'}
								>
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
								<div class="flex items-center gap-2">
									<Button
										variant="outline"
										size="sm"
										onclick={() => onEdit(form.id)}>Edit</Button
									>
									<Button
										variant="outline"
										size="icon"
										class="size-8"
										title="Duplicate form"
										aria-label={`Duplicate ${form.name}`}
										onclick={() => onCopy(form.id)}
									>
										<Copy class="size-4" />
									</Button>
								</div>
							</Table.Cell>
						{/if}
					</Table.Row>
				{/each}
			</Table.Body>
		</Table.Root>
	</div>
{/if}
