<script lang="ts">
	import * as Dialog from '$lib/components/ui/dialog';
	import * as Form from '$lib/components/ui/form';
	import { Input } from '$lib/components/ui/input';
	import { PasswordInput } from '$lib/components/ui/password-input';
	import { Button } from '$lib/components/ui/button';
	import { apiClient } from '@crownshy/api-client/client';
	import { notifications } from '$lib/notifications.svelte';
	import { superForm } from 'sveltekit-superforms';
	import { zodClient } from 'sveltekit-superforms/adapters';
	import { upgradeAccountSchema } from './schema';
	import type { UserDto } from '@crownshy/api-client/api';
	import UserCheck from '@lucide/svelte/icons/user-check';
	import Mail from '@lucide/svelte/icons/mail';
	import Lock from '@lucide/svelte/icons/lock';
	import { invalidate } from '$app/navigation';
	import { key } from '$lib/utils/invalidationKey';
	import type { Snippet } from 'svelte';
	import { tryCatchAsync } from '$lib/utils/errorHandling';
	import { m } from '$lib/paraglide/messages';

	type UpgradeError = { response?: { data?: { err?: string; message?: string } } };

	type Props = {
		open?: boolean;
		onSuccess?: (upgradedUser: UserDto) => void;
		currentUser: UserDto;
		/** Replaces the default "Upgrade Account" button. Spread `props` onto your trigger element. */
		trigger?: Snippet<[{ props: Record<string, unknown> }]>;
	};

	let { open = $bindable(false), onSuccess = () => {}, currentUser, trigger }: Props = $props();

	let saving = $state(false);

	const form = superForm(
		{
			username: currentUser?.username || '',
			email: '',
			password: '',
			confirmPassword: ''
		},
		{
			validators: zodClient(upgradeAccountSchema),
			taintedMessage: false,
			validationMethod: 'oninput',
			// Submit through the API only; the pages using this modal have no form action.
			onSubmit: async ({ cancel }) => {
				cancel();
				await handleUpgrade();
			}
		}
	);

	const { form: formData, enhance, validateForm } = form;

	async function handleUpgrade() {
		const result = await validateForm({ update: true });
		if (!result.valid) return;

		saving = true;
		const upgrade = await tryCatchAsync<UserDto, UpgradeError>(() =>
			apiClient.UpgradeAccount({
				username: result.data.username,
				email: result.data.email,
				password: result.data.password
			})
		);
		saving = false;

		if (upgrade.err !== null) {
			notifications.send({
				message:
					upgrade.err.response?.data?.err ||
					upgrade.err.response?.data?.message ||
					m.upgrade_account_failed(),
				priority: 'ERROR'
			});
			return;
		}

		notifications.send({
			message: m.upgrade_account_success(),
			priority: 'SUCCESS'
		});

		open = false;
		await invalidate(key('user'));
		onSuccess(upgrade.ok);
	}
</script>

<Dialog.Root bind:open>
	<Dialog.Trigger>
		{#snippet child({ props })}
			{#if trigger}
				{@render trigger({ props })}
			{:else}
				<Button {...props} class="w-full" variant="secondary"
					>{m.upgrade_account_button()}</Button
				>
			{/if}
		{/snippet}
	</Dialog.Trigger>
	<Dialog.Content class="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-md">
		<Dialog.Header>
			<Dialog.Title class="flex items-center gap-2">
				<UserCheck class="h-5 w-5" />
				{m.upgrade_account_title()}
			</Dialog.Title>
			<Dialog.Description>
				{m.upgrade_account_description()}
			</Dialog.Description>
		</Dialog.Header>

		<form method="POST" class="space-y-4" use:enhance>
			<Form.Field {form} name="username" class="space-y-2">
				<Form.Control>
					{#snippet children({ props })}
						<Form.Label class="flex items-center gap-2">
							<UserCheck class="h-4 w-4" />
							{m.username()}
						</Form.Label>
						<Input
							{...props}
							bind:value={$formData.username}
							placeholder={m.upgrade_account_username_placeholder()}
							disabled={saving}
						/>
						<Form.FieldErrors />
					{/snippet}
				</Form.Control>
			</Form.Field>

			<Form.Field {form} name="email" class="space-y-2">
				<Form.Control>
					{#snippet children({ props })}
						<Form.Label class="flex items-center gap-2">
							<Mail class="h-4 w-4" />
							{m.email_placeholder()}
						</Form.Label>
						<Input
							{...props}
							type="email"
							bind:value={$formData.email}
							placeholder={m.upgrade_account_email_placeholder()}
							disabled={saving}
						/>
						<Form.FieldErrors />
					{/snippet}
				</Form.Control>
			</Form.Field>

			<Form.Field {form} name="password" class="space-y-2">
				<Form.Control>
					{#snippet children({ props })}
						<Form.Label class="flex items-center gap-2">
							<Lock class="h-4 w-4" />
							{m.password()}
						</Form.Label>
						<PasswordInput
							{...props}
							bind:value={$formData.password}
							placeholder={m.upgrade_account_password_placeholder()}
							disabled={saving}
						/>
						<Form.FieldErrors />
					{/snippet}
				</Form.Control>
			</Form.Field>

			<Form.Field {form} name="confirmPassword" class="space-y-2">
				<Form.Control>
					{#snippet children({ props })}
						<Form.Label class="flex items-center gap-2">
							<Lock class="h-4 w-4" />
							{m.confirm_password()}
						</Form.Label>
						<PasswordInput
							{...props}
							bind:value={$formData.confirmPassword}
							placeholder={m.upgrade_account_confirm_password_placeholder()}
							disabled={saving}
						/>
						<Form.FieldErrors />
					{/snippet}
				</Form.Control>
			</Form.Field>

			<Dialog.Footer class="flex justify-between gap-2 pt-4">
				<Button variant="outline" onclick={() => (open = false)} disabled={saving}
					>{m.cancel()}</Button
				>
				<Button type="submit" disabled={saving} class="flex items-center gap-2">
					{#if saving}
						{m.upgrade_account_upgrading()}
					{:else}
						<UserCheck class="h-4 w-4" />
						{m.upgrade_account_button()}
					{/if}
				</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>
