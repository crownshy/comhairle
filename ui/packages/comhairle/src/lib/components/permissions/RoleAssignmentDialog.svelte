<script lang="ts">
	import type { Snapshot } from '@crownshy/api-client/api';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import { Button } from '$lib/components/ui/button';
	import { Textarea } from '$lib/components/ui/textarea';
	import { Label } from '$lib/components/ui/label';
	import { Badge } from '$lib/components/ui/badge';
	import { Checkbox } from '$lib/components/ui/checkbox';
	import * as Dialog from '$lib/components/ui/dialog';
	import { snakeToStartCase } from '$lib/utils/casingUtils';
	import { cn } from '$lib/utils';
	import {
		parseEmails,
		roleDescription,
		type RoleManagement,
		type RoleRecipient,
		type RoleResourceType
	} from './roleAssignments';

	type Props = {
		open: boolean;
		recipient: RoleRecipient | null;
		snapshot: Snapshot | null;
		selectedRoles: string[];
		loading: boolean;
		saving: boolean;
		error: string;
		newKind: 'user' | 'organization';
		email: string;
		organizationId: string;
		canAdmin: boolean;
		roleData: RoleManagement['ok'];
		resourceType: RoleResourceType;
		hasChanges: boolean;
		onToggleRole: (role: string, checked: boolean) => void;
		onSave: () => Promise<void>;
		onReload: (recipient: RoleRecipient) => Promise<void>;
	};

	let {
		open = $bindable(),
		recipient,
		snapshot,
		selectedRoles,
		loading,
		saving,
		error,
		newKind = $bindable(),
		email = $bindable(),
		organizationId = $bindable(),
		canAdmin,
		roleData,
		resourceType,
		hasChanges,
		onToggleRole,
		onSave,
		onReload
	}: Props = $props();

	const kindOptions = [
		{ value: 'user', label: 'Person', hint: 'Invite by email' },
		{ value: 'organization', label: 'Organization', hint: 'Everyone in it' }
	] as const;
</script>

<Dialog.Root bind:open>
	<Dialog.Content
		class="flex max-h-[90dvh] flex-col overflow-hidden sm:max-w-lg"
		showCloseButton={!saving}
		onInteractOutside={(event) => {
			if (saving) event.preventDefault();
		}}
		onEscapeKeydown={(event) => {
			if (saving) event.preventDefault();
		}}
	>
		<Dialog.Header class="pr-6">
			<Dialog.Title
				>{recipient ? `Edit roles for ${recipient.name}` : 'Add people'}</Dialog.Title
			>
			<Dialog.Description
				>{recipient
					? recipient.detail
					: 'Choose who to add and what they can do.'}</Dialog.Description
			>
		</Dialog.Header>
		<form
			class="flex min-h-0 flex-1 flex-col gap-6"
			onsubmit={(event) => {
				event.preventDefault();
				onSave();
			}}
		>
			<div class="min-h-0 flex-1 space-y-6 overflow-y-auto">
				{#if !recipient}
					<fieldset class="space-y-2" disabled={saving || !canAdmin}>
						<legend class="mb-2 text-base font-semibold">Add a</legend>
						<div class="grid grid-cols-2 gap-2">
							{#each kindOptions as option (option.value)}
								<label
									class={cn(
										'border-border has-focus-visible:ring-ring flex cursor-pointer flex-col rounded-lg border p-3 transition-colors has-focus-visible:ring-2',
										newKind === option.value
											? 'border-primary bg-primary/10'
											: 'hover:bg-muted'
									)}
								>
									<input
										type="radio"
										name="recipient-type"
										value={option.value}
										bind:group={newKind}
										class="sr-only"
									/>
									<span class="text-base font-medium">{option.label}</span>
									<span class="text-muted-foreground text-base"
										>{option.hint}</span
									>
								</label>
							{/each}
						</div>
					</fieldset>
					{#if newKind === 'user'}<div class="space-y-2">
							<Label for="recipient-email">Emails</Label>
							<Textarea
								id="recipient-email"
								bind:value={email}
								required
								rows={3}
								placeholder="name@example.com"
								disabled={saving || !canAdmin}
							/>
							<p class="text-muted-foreground text-base">
								Separate several addresses with commas or new lines.
							</p>
						</div>
					{:else}<div class="space-y-2">
							<Label for="recipient-organization">Organization</Label>
							<select
								id="recipient-organization"
								bind:value={organizationId}
								required
								disabled={saving || !canAdmin}
								class="border-input bg-background h-10 w-full rounded-md border px-3 text-base"
							>
								<option value="" disabled>Select organization</option>
								{#each roleData?.organizations ?? [] as organization (organization.id)}
									<option value={organization.id}>{organization.name}</option>
								{/each}
							</select>
						</div>{/if}
				{/if}
				{#if loading}<p class="flex items-center gap-2 text-base" role="status">
						<LoaderCircle class="size-4 animate-spin" /> Loading roles
					</p>
				{:else}
					<fieldset
						disabled={!canAdmin || saving || (recipient !== null && snapshot === null)}
						class="space-y-3"
					>
						<legend class="mb-3 text-base font-semibold">Roles</legend>
						{#each roleData?.roles ?? [] as role (role)}
							{@const isSelected = selectedRoles.includes(role)}
							{@const description = roleDescription(resourceType, role)}
							<Label
								for={`assignment-${role}`}
								class={cn(
									'border-border flex cursor-pointer items-start gap-3 rounded-lg border p-3 leading-normal font-normal transition-colors',
									isSelected ? 'border-primary bg-primary/10' : 'hover:bg-muted'
								)}
							>
								<Checkbox
									id={`assignment-${role}`}
									class="mt-1"
									checked={isSelected}
									disabled={!canAdmin ||
										saving ||
										(recipient !== null && snapshot === null)}
									onCheckedChange={(checked) => onToggleRole(role, checked)}
								/>
								<span class="flex flex-col gap-0.5">
									<span class="text-base font-medium"
										>{snakeToStartCase(role)}</span
									>
									{#if description}
										<span class="text-muted-foreground text-base"
											>{description}</span
										>
									{/if}
								</span>
							</Label>
						{/each}
					</fieldset>
				{/if}
				{#if snapshot?.inherited.length}<div class="space-y-3">
						<h4 class="text-base font-semibold">Inherited roles</h4>
						{#each snapshot.inherited as inherited (inherited.group_id)}<div>
								<p class="text-muted-foreground text-base">
									{inherited.group_name}
								</p>
								<div class="mt-1 flex flex-wrap gap-1">
									{#each inherited.roles as role (role)}<Badge
											variant="outline"
											class="text-base">{snakeToStartCase(role)}</Badge
										>{/each}
								</div>
							</div>{/each}
					</div>{/if}
				{#if error}<p class="text-destructive text-base" role="alert">{error}</p>
					{#if recipient}<Button
							type="button"
							variant="outline"
							disabled={saving || !canAdmin}
							onclick={() => recipient && onReload(recipient)}
							>Reload assignments</Button
						>{/if}{/if}
			</div>
			<Dialog.Footer class="border-border shrink-0 border-t pt-4">
				<Button
					type="button"
					variant="outline"
					disabled={saving}
					onclick={() => (open = false)}>Cancel</Button
				>
				<Button
					type="submit"
					disabled={!canAdmin ||
						loading ||
						saving ||
						!hasChanges ||
						(!recipient && selectedRoles.length === 0) ||
						(!recipient && newKind === 'user' && parseEmails(email).length === 0) ||
						(recipient !== null && snapshot === null)}
				>
					{#if saving}
						<LoaderCircle class="size-4 animate-spin" />
					{/if}
					Save changes
				</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>
