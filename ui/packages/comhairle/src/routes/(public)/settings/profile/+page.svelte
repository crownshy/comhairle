<script lang="ts">
	import UpgradeAccountModal from '$lib/components/UpgradeAccountModal/UpgradeAccountModal.svelte';
	import PageHeader from '$lib/components/PageHeader.svelte';
	import UserDetailsForm from '$lib/components/UserDetailsForm/UserDetailsForm.svelte';
	import { Spinner } from '$lib/components/ui/spinner';
	import ErrorMessage from '$lib/components/ErrorMessage.svelte';
	import { m } from '$lib/paraglide/messages';

	let { data } = $props();
	let { user } = $derived(data);
</script>

<PageHeader title={m.settings_profile_title()} description={m.settings_profile_description()} />

<section>
	{#if user.authType === 'guest'}
		<div class="space-y-6">
			<div class="text-center">
				<div class="text-muted-foreground mb-4">
					{m.settings_profile_guest_signed_in()}
				</div>
				<h3 class="my-4 text-center text-2xl font-bold">{user.guestCode}</h3>
			</div>

			<div class=" bg-card p-6">
				<h4 class="mb-2 font-semibold">{m.settings_profile_upgrade_title()}</h4>
				<p class="text-muted-foreground mb-4 text-sm">
					{m.settings_profile_upgrade_body()}
				</p>
				<div class="flex w-full flex-row items-end justify-center md:justify-end">
					<UpgradeAccountModal
						onSuccess={(upgradedUser) => void (user = upgradedUser)}
						currentUser={user}
					/>
				</div>
			</div>
		</div>
	{:else}
		<UserDetailsForm {user} />

		<div class="space-y-6 border-b py-5">
			<div>
				<h2 class="text-lg font-medium">{m.settings_profile_demographics_title()}</h2>
				<p class="text-muted-foreground text-sm">
					{m.settings_profile_demographics_body()}
				</p>
			</div>
			{#await data.streamedMyResponses}
				<div class="flex flex-row items-center gap-x-2">
					<Spinner />
					<span>{m.settings_profile_loading_responses()}</span>
				</div>
			{:then myResponses}
				{#if myResponses.err !== null}
					{console.error(myResponses.err)}
					<ErrorMessage>{m.settings_profile_responses_error()}</ErrorMessage>
				{:else}
					{#each myResponses.ok as response (response.question)}
						<div class="mb-5 flex flex-col gap-y-1">
							<span class="text-muted-foreground text-sm font-medium">
								{response.question}
							</span>
							{response.answer}
						</div>
					{:else}
						<span class="text-muted-foreground italic"
							>{m.settings_profile_no_responses()}</span
						>
					{/each}
				{/if}
			{/await}
		</div>
	{/if}
</section>
