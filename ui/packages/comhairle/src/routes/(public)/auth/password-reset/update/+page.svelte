<script lang="ts">
	import LiveRegion from '$lib/components/LiveRegion.svelte';
	import { AuthPage } from '$lib/profile';
	import type { PageProps } from './$types';
	import { m } from '$lib/paraglide/messages';
	import * as Form from '$lib/components/ui/form';
	import { LoadingButton } from '$lib/components/ui/button';
	import PasswordInput from '$lib/components/ui/password-input/password-input.svelte';
	import { defaults, superForm } from 'sveltekit-superforms';
	import { zod, zodClient } from 'sveltekit-superforms/adapters';
	import { passwordResetUpdateFormSchema } from '$lib/profile/schema';
	import { apiClient } from '@crownshy/api-client/client';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { useLoading } from '$lib/hooks/use-loading.svelte';
	import { key } from '$lib/utils/invalidationKey';

	let { data }: PageProps = $props();

	const form = superForm(defaults(zod(passwordResetUpdateFormSchema)), {
		validators: zodClient(passwordResetUpdateFormSchema),
		taintedMessage: false,
		onSubmit: passwordResetUpdate
	});

	const { form: formData, validateForm, enhance } = form;
	let responseMessage: string | null = $state(null);
	const loader = useLoading();

	async function passwordResetUpdate() {
		let result = await validateForm({ update: true });
		if (result.valid) {
			let { password, confirmPassword } = result.data;
			await loader.run(async () => {
				responseMessage = null;
				try {
					await apiClient.PasswordResetUpdate({
						password,
						confirm_password: confirmPassword,
						token: data.token
					});
					await goto(resolve('/auth/password-reset/success'), {
						invalidate: [key('user')]
					});
				} catch (e) {
					responseMessage = e.response?.data?.err || m.something_went_wrong();
				}
			});
		}
	}
</script>

<svelte:head>
	<title>Update Password - Comhairle</title>
</svelte:head>

<AuthPage>
	<section>
		<form class="space-y-4" use:enhance method="POST">
			<h1 class="text-xl font-bold">{m.create_new_password_heading()}</h1>
			{#if responseMessage}
				<LiveRegion kind="alert" class="text-destructive text-sm"
					>{responseMessage}</LiveRegion
				>
			{/if}
			<Form.Field {form} name="password">
				<Form.Control>
					{#snippet children({ props })}
						<Form.Label>{m.new_password()}</Form.Label>
						<PasswordInput
							bind:value={$formData.password}
							{...props}
							autocomplete="new-password"
							placeholder={m.new_password()}
						/>
					{/snippet}
				</Form.Control>
				<Form.FieldErrors />
			</Form.Field>
			<Form.Field {form} name="confirmPassword">
				<Form.Control>
					{#snippet children({ props })}
						<Form.Label>{m.confirm_password()}</Form.Label>
						<PasswordInput
							bind:value={$formData.confirmPassword}
							{...props}
							autocomplete="new-password"
							placeholder={m.confirm_password()}
						/>
					{/snippet}
				</Form.Control>
				<Form.FieldErrors />
			</Form.Field>
			<LoadingButton type="submit" loading={loader.loading}>
				{m.submit()}
			</LoadingButton>
		</form>
	</section>
</AuthPage>
