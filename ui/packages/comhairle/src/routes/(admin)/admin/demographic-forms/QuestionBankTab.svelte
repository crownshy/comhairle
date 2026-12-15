<script lang="ts">
	import Copy from '@lucide/svelte/icons/copy';
	import { Badge } from '$lib/components/ui/badge';
	import TagBadge, { SPECIAL_CATEGORY_ID, SPECIAL_CATEGORY_NAME } from './TagBadge.svelte';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import * as Table from '$lib/components/ui/table';
	import { QUESTION_KIND_LABELS, type SavedQuestion } from './demographicModel';
	import Callout from '$lib/components/Callout.svelte';
	import { Plus } from '@lucide/svelte';
	import FilterBadges from '$lib/components/FilterBadges.svelte';
	import QueryParams from '$lib/interfaces/QueryParams.svelte';
	import type { DemographicFormsParams } from '$lib/interfaces/QueryParams.types';
	import type { Option } from '$lib/components/EasyForm';
	import BinaryTree from '$lib/data-structures/BinaryTree';
	import { typed } from '$lib/utils/types';

	type Props = {
		questions: SavedQuestion[];
		managingDefaults: boolean;
		canEdit: boolean;
		canEditDefaults?: boolean;
		onNew: () => void;
		onEdit: (questionId: string) => void;
		onDuplicate: (questionId: string) => void;
		highlightId?: string | null;
	};

	let {
		questions,
		managingDefaults,
		canEdit,
		canEditDefaults = false,
		onNew,
		onEdit,
		onDuplicate
	}: Props = $props();

	let search = $state('');

	const options = $derived.by<Option[]>(() => {
		const binaryTree = new BinaryTree<string, Option>();
		for (const question of questions) {
			for (const tag of question.tags) {
				binaryTree.insert(tag.name, [tag.id, tag.name]);
			}
			if (question.specialCategory) {
				binaryTree.insert(SPECIAL_CATEGORY_ID, [
					SPECIAL_CATEGORY_ID,
					SPECIAL_CATEGORY_NAME
				]);
			}
		}
		return typed<Option[]>([['', 'All']]).concat(binaryTree.toArray());
	});

	const visible = $derived.by(() => {
		const filter = QueryParams.get<DemographicFormsParams>('filter');
		return questions.filter((question) => {
			if (filter) {
				if (filter === SPECIAL_CATEGORY_ID) {
					if (!question.specialCategory) {
						return false;
					}
				} else if (question.tags.find((tag) => tag.id === filter) === undefined) {
					return false;
				}
			}
			return question.text.toLowerCase().includes(search.trim().toLowerCase());
		});
	});
</script>

{#if questions.length === 0}
	{#if canEdit}
		<Callout
			variant="muted"
			class="mx-auto flex flex-col items-center gap-y-3 border-dashed p-8"
		>
			No questions exist for this organisation yet
			<Button icon={Plus} onclick={onNew}>
				Add a new {managingDefaults ? 'default ' : ''}question
			</Button>
		</Callout>
	{/if}
{:else}
	<div class="mb-4 flex flex-wrap items-center justify-between gap-3">
		<FilterBadges param="filter" {options} label="Question filter">
			{#snippet children(label, isActive)}
				<TagBadge tag={label} selected={isActive} />
			{/snippet}
		</FilterBadges>
		<Input
			class="w-64"
			bind:value={search}
			placeholder="Search questions"
			aria-label="Search questions"
		/>
	</div>

	<Table.Root>
		<Table.Header>
			<Table.Row>
				<Table.Head>Question</Table.Head>
				<Table.Head>Question type</Table.Head>
				<Table.Head>Version</Table.Head>
				<Table.Head>Demographic category</Table.Head>
				{#if canEdit}
					<Table.Head>
						<span class="sr-only">Is default?</span>
					</Table.Head>
				{/if}
			</Table.Row>
		</Table.Header>
		<Table.Body>
			{#each visible as question (question.id)}
				<Table.Row
					data-row-id={question.id}
					{...(!question.isDefault && canEdit) || (question.isDefault && canEditDefaults)
						? {
								as: 'button',
								'aria-label': `Edit ${question.text}`,
								onclick: () => onEdit(question.id)
							}
						: { as: undefined }}
				>
					<Table.Cell class="font-semibold" title={question.text}>
						<div class="flex w-58 items-center gap-x-2">
							<div class="truncate">
								{question.text}
							</div>
							{#if canEdit}
								<Button
									variant="ghost"
									size="icon"
									class="text-foreground/80 size-8"
									title="Duplicate question"
									aria-label={`Duplicate ${question.text}`}
									onclick={(e) => {
										e.stopPropagation();
										onDuplicate(question.id);
									}}
									icon={Copy}
								/>
							{/if}
						</div>
					</Table.Cell>
					<Table.Cell class="text-muted-foreground text-sm">
						{QUESTION_KIND_LABELS[question.kind]}
					</Table.Cell>
					<Table.Cell>
						<Badge variant={question.publishedVersion === null ? 'draft' : 'primary'}>
							{question.publishedVersion === null
								? 'Unpublished'
								: `v${question.publishedVersion}`}
							{#if question.draftVersion !== null}
								, draft v{question.draftVersion}
							{/if}
						</Badge>
					</Table.Cell>
					<Table.Cell>
						<div class="flex flex-wrap gap-1">
							{#each question.tags as tag (tag.id)}
								<TagBadge tag={tag.name} />
							{/each}
							{#if question.specialCategory}
								<TagBadge tag={SPECIAL_CATEGORY_NAME} />
							{/if}
						</div>
					</Table.Cell>
					{#if canEdit}
						<Table.Cell>
							{#if question.isDefault}
								<Badge variant="secondary" class="text-xs">Default</Badge>
							{/if}
						</Table.Cell>
					{/if}
				</Table.Row>
			{/each}
		</Table.Body>
	</Table.Root>
{/if}
