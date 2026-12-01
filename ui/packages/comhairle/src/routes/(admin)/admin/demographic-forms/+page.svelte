<script lang="ts">
	import { resolve } from '$app/paths';
	import Callout from '$lib/components/Callout.svelte';
	import SectionHeader from '$lib/components/SectionHeader.svelte';
	import TabContent from '$lib/components/TabContent.svelte';
	import Button from '$lib/components/ui/button/button.svelte';
	import { ChevronRight } from '@lucide/svelte';

	const { data } = $props();
</script>

<SectionHeader
	content={{
		eyebrow: 'Forms',
		title: 'Demographic forms',
		description:
			'Build questions, put them together into forms, then add a form to any conversation as a demographic step.'
	}}
>
	{#snippet actions()}
		{#if data.isSuperAdmin}
			<Button
				href={resolve('/(admin)/admin/demographic-forms/[organization_id]/questions', {
					organization_id: 'default'
				})}
			>
				Edit default questions
			</Button>
		{/if}
	{/snippet}
</SectionHeader>

<TabContent>
	{#if data.userOrganizations.length === 0}
		<Callout variant="primary" class="px-7 py-5">
			<h2 class="text-lg font-semibold">No organisations yet</h2>
			<p class="text-muted-foreground text-base">
				You are not a member of an organisation, so there are no demographic forms to manage
				yet.
			</p>
		</Callout>
	{:else}
		<h2 class="text-muted-foreground text-l font-semibold">Select an organisation</h2>
		<section class="pt-3">
			{#each data.userOrganizations as userOrganization (userOrganization.organization.id)}
				<a
					href={resolve('/(admin)/admin/demographic-forms/[organization_id]', {
						organization_id: userOrganization.organization.id
					})}
					class="border-border bg-card hover:bg-accent/30 even:bg-muted/20 block border px-8 py-6 first:rounded-t-xl last:rounded-b-xl"
				>
					<div class="flex flex-row items-center justify-between gap-x-5 pr-5">
						<div class="flex flex-col">
							<span class="text-xl font-medium">
								{userOrganization.organization.name}
							</span>
							<span class="text-muted-foreground prose">
								{userOrganization.organization.description}
							</span>
						</div>
						<span>
							<ChevronRight class="h-8 w-8" strokeWidth={1.2} />
						</span>
					</div>
				</a>
			{/each}
		</section>
	{/if}
</TabContent>
