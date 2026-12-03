<script lang="ts">
	import { resolve } from '$app/paths';
	import TabStripItem from '$lib/components/TabStripItem.svelte';
	import TabStripShell from '$lib/components/TabStripShell.svelte';
	import { kebabToSentenceCase } from '$lib/utils/casingUtils';

	type Props = {
		organizationId: string;
	};

	let { organizationId }: Props = $props();

	const tabs = ['forms', 'questions'] as const;
</script>

<TabStripShell ariaLabel="Demographics navigation">
	{#each tabs as tab (tab)}
		<TabStripItem
			href={resolve(`/(admin)/admin/demographic-forms/[organization_id]/${tab}`, {
				organization_id: organizationId
			})}
			isActive={(pathname) => pathname.endsWith(tab)}
		>
			{kebabToSentenceCase(tab)}
		</TabStripItem>
	{/each}
</TabStripShell>
