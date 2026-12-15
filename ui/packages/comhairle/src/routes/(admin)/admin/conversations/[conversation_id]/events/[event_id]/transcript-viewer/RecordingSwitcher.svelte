<script lang="ts">
	import * as Popover from '$lib/components/ui/popover';
	import ChevronDown from '@lucide/svelte/icons/chevron-down';
	import Check from '@lucide/svelte/icons/check';
	import Trash2 from '@lucide/svelte/icons/trash-2';

	interface RecordingRef {
		id: string;
		name: string;
	}

	interface Props {
		name: string;
		recordings: RecordingRef[];
		currentId: string;
		onSelect: (id: string) => void;
		onDelete?: (recording: RecordingRef) => void;
		editable?: boolean;
	}

	let { name, recordings, currentId, onSelect, onDelete, editable = true }: Props = $props();

	let open = $state(false);
</script>

<Popover.Root bind:open>
	<Popover.Trigger
		class="text-foreground flex max-w-full min-w-0 items-center gap-2 text-left text-4xl font-bold outline-none"
	>
		<span class="min-w-0 break-words">{name}</span>
		<ChevronDown class="text-primary size-6 shrink-0" />
	</Popover.Trigger>
	<Popover.Content
		align="start"
		sideOffset={8}
		class="border-muted-foreground/20 w-72 overflow-hidden rounded-2xl border p-0 shadow-lg"
	>
		{#each recordings as rec (rec.id)}
			{@const active = rec.id === currentId}
			<div class="border-border flex items-center gap-2 border-b">
				<button
					type="button"
					onclick={() => {
						onSelect(rec.id);
						open = false;
					}}
					class={`flex flex-1 items-center justify-between gap-2 px-5 py-4 text-left text-xl font-bold ${active ? 'text-primary' : 'text-foreground hover:bg-muted'}`}
				>
					<span class="truncate">{rec.name}</span>
					{#if active}
						<Check class="size-4 shrink-0" />
					{/if}
				</button>
				{#if editable && onDelete}
					<button
						type="button"
						title="Delete recording"
						aria-label="Delete recording {rec.name}"
						onclick={() => onDelete(rec)}
						class="text-muted-foreground hover:text-destructive shrink-0 px-3"
					>
						<Trash2 class="size-4" />
					</button>
				{/if}
			</div>
		{/each}
	</Popover.Content>
</Popover.Root>
