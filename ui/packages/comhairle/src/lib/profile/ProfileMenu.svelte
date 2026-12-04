<script lang="ts">
	import { logOut } from '$lib/utils/logout';
	import * as Avatar from '$lib/components/ui/avatar';
	import * as DropdownMenu from '$lib/components/ui/dropdown-menu';
	import { buttonVariants } from '$lib/components/ui/button';
	import LoginButtons from './LoginButtons.svelte';
	import { userInitials } from '$lib/utils';
	import { Badge } from '$lib/components/ui/badge';
	import Bell from '@lucide/svelte/icons/bell';
	import LogOut from '@lucide/svelte/icons/log-out';
	import Settings from '@lucide/svelte/icons/settings';
	import Moon from '@lucide/svelte/icons/moon';
	import Sun from '@lucide/svelte/icons/sun';
	import ChevronsUpDown from '@lucide/svelte/icons/chevrons-up-down';
	import { themeStore } from '$lib/stores/theme.svelte';
	import { notificationService } from '$lib/services/notifications.svelte';
	import { m } from '$lib/paraglide/messages';
	import { resolve } from '$app/paths';
	import type { UserDto } from '@crownshy/api-client/api';

	type Props = {
		user: UserDto | null | undefined;
		triggerVariant?: 'outline' | 'nav';
	};
	const { user, triggerVariant = 'outline' }: Props = $props();

	let user_initials = $derived(userInitials(user?.username ?? ''));
</script>

{#snippet unreadBadge()}
	{#if notificationService.unreadCount > 0}
		<Badge aria-hidden="true">{notificationService.unreadCount}</Badge>
		<span class="sr-only">
			{m.unread_notifications_count({ count: notificationService.unreadCount })}
		</span>
	{/if}
{/snippet}

{#if user}
	<DropdownMenu.Root>
		<DropdownMenu.Trigger
			class={buttonVariants({
				variant: triggerVariant,
				class: 'dark:bg-accent dark:hover:bg-secondary py-5 hover:bg-white/90'
			})}
		>
			<Avatar.Root class="mr-4 h-6 w-6">
				{#if user.avatarUrl}
					<Avatar.Image src={user.avatarUrl} alt="" />
				{/if}
				<Avatar.Fallback class="text-foreground" aria-hidden="true">
					{user_initials}
				</Avatar.Fallback>
			</Avatar.Root>
			<span class="text-foreground text-base font-normal">
				{user.authType === 'guest' ? m.guest() : user.username}
			</span>
			{@render unreadBadge()}
			<ChevronsUpDown class="text-card-foreground size-3" aria-hidden="true" />
		</DropdownMenu.Trigger>
		<DropdownMenu.Content>
			{#if user.authType === 'guest'}
				<DropdownMenu.Label
					>{m.your_guest_id({ guestCode: user.guestCode ?? '' })}</DropdownMenu.Label
				>
				<DropdownMenu.Separator />
			{/if}
			<DropdownMenu.Group>
				<DropdownMenu.Item>
					{#snippet child({ props })}
						<a {...props} href={resolve('/settings')}><Settings />{m.settings()}</a>
					{/snippet}
				</DropdownMenu.Item>
				<DropdownMenu.Item onSelect={() => themeStore.toggleMode()}>
					{#if themeStore.isDark}
						<Sun />{m.theme_light_mode()}
					{:else}
						<Moon />{m.theme_dark_mode()}
					{/if}
				</DropdownMenu.Item>
				<DropdownMenu.Item>
					{#snippet child({ props })}
						<a {...props} href={resolve('/notifications')}>
							<Bell />{m.notifications()}
							{@render unreadBadge()}
						</a>
					{/snippet}
				</DropdownMenu.Item>
				<DropdownMenu.Item onSelect={logOut}>
					<LogOut />{m.logout()}
				</DropdownMenu.Item>
			</DropdownMenu.Group>
		</DropdownMenu.Content>
	</DropdownMenu.Root>
{:else}
	<LoginButtons />
{/if}
