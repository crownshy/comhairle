<script lang="ts">
	import { Button } from '$lib/components/ui/button';
	import { Badge } from '$lib/components/ui/badge';
	import {
		Card,
		CardContent,
		CardDescription,
		CardHeader,
		CardTitle
	} from '$lib/components/ui/card';
	import { Separator } from '$lib/components/ui/separator';
	import { apiClient } from '@crownshy/api-client/client';
	import { notifications as notificationService } from '$lib/notifications.svelte';
	import { invalidate } from '$app/navigation';
	import { key } from '$lib/utils/invalidationKey';
	import ConversationContextImage from '$lib/components/ConversationContextImage.svelte';
	import Bell from '@lucide/svelte/icons/bell';
	import BellRing from '@lucide/svelte/icons/bell-ring';
	import Check from '@lucide/svelte/icons/check';
	import CheckCheck from '@lucide/svelte/icons/check-check';
	import Info from '@lucide/svelte/icons/info';
	import Calendar from '@lucide/svelte/icons/calendar';
	import Eye from '@lucide/svelte/icons/eye';
	import EyeOff from '@lucide/svelte/icons/eye-off';
	import type { NotificationWithDelivery } from '@crownshy/api-client/api';
	import { formatDistanceToNow } from 'date-fns';
	import { Second } from '$lib/utils/units';
	import { m } from '$lib/paraglide/messages';

	let { data } = $props();

	let showAll = $state(false);
	let markingAllAsRead = $state(false);
	let markingAsRead = $state(new Set<string>());

	let displayNotifications = $derived(showAll ? data.allNotifications : data.unreadNotifications);
	let hasUnread = $derived(data.unreadCount.count > 0);

	$effect(() => {
		let timeoutId = setTimeout(async () => {
			await invalidate(key('public/notifications'));
		}, 5 * Second);
		return () => {
			clearTimeout(timeoutId);
		};
	});

	function getNotificationBadgeVariant(type: string) {
		switch (type) {
			case 'info':
				return 'default';
			case 'warning':
				return 'draft';
			case 'error':
				return 'destructive';
			case 'success':
				return 'default';
			default:
				return 'default';
		}
	}

	async function markAsRead(deliveryId: string) {
		if (markingAsRead.has(deliveryId)) return;

		markingAsRead.add(deliveryId);
		try {
			await apiClient.MarkNotificationAsRead(undefined, {
				params: { delivery_id: deliveryId }
			});
			await invalidate(key('public/notifications'));
			notificationService.send({
				message: m.notifications_marked_read(),
				priority: 'SUCCESS'
			});
		} catch (error) {
			console.error(error);
			notificationService.send({
				message: m.notifications_mark_read_failed(),
				priority: 'ERROR'
			});
		} finally {
			markingAsRead.delete(deliveryId);
		}
	}

	async function markAllAsRead() {
		if (markingAllAsRead) return;

		markingAllAsRead = true;
		try {
			await apiClient.MarkAllNotificationsAsRead(undefined);
			await invalidate(key('public/notifications'));
			notificationService.send({
				message: m.notifications_all_marked_read(),
				priority: 'SUCCESS'
			});
		} catch (error) {
			console.error(error);
			notificationService.send({
				message: m.notifications_mark_all_read_failed(),
				priority: 'ERROR'
			});
		} finally {
			markingAllAsRead = false;
		}
	}

	function isUnread(notification: NotificationWithDelivery) {
		return !notification.readAt;
	}
</script>

<svelte:head>
	<title>{m.notifications()} - Comhairle</title>
</svelte:head>

<div class="container mx-auto max-w-4xl px-4 py-6">
	<div class="mb-6 flex flex-col items-start justify-between gap-4 sm:flex-row sm:items-center">
		<div class="flex flex-col">
			<div class="flex items-center gap-3">
				<BellRing class="h-8 w-8" />
				<div>
					<h1 class="text-3xl font-bold">{m.notifications()}</h1>
				</div>
			</div>

			{#if hasUnread}
				<p class="text-black">
					{data.unreadCount.count === 1
						? m.notifications_unread_count_one()
						: m.notifications_unread_count_other({ count: data.unreadCount.count })}
				</p>
			{:else}
				<p class="text-muted-foreground">{m.notifications_all_caught_up()}</p>
			{/if}
		</div>
		<div class="flex flex-col gap-2 sm:flex-row">
			<Button
				variant="outline"
				onclick={() => (showAll = !showAll)}
				class="flex items-center gap-2"
			>
				{#if showAll}
					<EyeOff class="h-4 w-4" />
					{m.notifications_show_unread_only()}
				{:else}
					<Eye class="h-4 w-4" />
					{m.notifications_show_all()}
				{/if}
			</Button>

			{#if hasUnread}
				<Button
					onclick={markAllAsRead}
					disabled={markingAllAsRead}
					class="flex items-center gap-2"
				>
					<CheckCheck class="h-4 w-4" />
					{markingAllAsRead ? m.notifications_marking() : m.notifications_mark_all_read()}
				</Button>
			{/if}
		</div>
	</div>

	{#if displayNotifications.records.length === 0}
		<Card>
			<CardContent class="flex flex-col items-center justify-center py-12">
				<Bell class="text-muted-foreground/50 mb-4 h-16 w-16" />
				<h3 class="text-muted-foreground mb-2 text-xl font-semibold">
					{showAll
						? m.notifications_empty_all_title()
						: m.notifications_empty_unread_title()}
				</h3>
				<p class="text-muted-foreground max-w-md text-center">
					{showAll
						? m.notifications_empty_all_body()
						: m.notifications_empty_unread_body()}
				</p>
			</CardContent>
		</Card>
	{:else}
		<div class="space-y-4">
			{#each displayNotifications.records as notification (notification.id)}
				<Card
					class=" rounded-xl transition-all hover:shadow-md {isUnread(notification)
						? 'border-l-4 '
						: ''}"
				>
					<CardHeader class="pb-3">
						<div class="flex items-start justify-between gap-4">
							<div class="flex flex-1 items-start gap-3">
								<div class="mt-0.5">
									<Info class="text-muted-foreground h-5 w-5" />
								</div>
								<div class="min-w-0 flex-1">
									<div class="mb-2 flex items-center gap-2">
										<CardTitle class="text-lg leading-tight">
											{notification.notification.title}
										</CardTitle>
										<Badge
											variant={getNotificationBadgeVariant(
												notification.notification.notificationType
											)}
										>
											{notification.notification.notificationType}
										</Badge>
										{#if isUnread(notification)}
											<Badge variant="live"
												>{m.notifications_unread_badge()}</Badge
											>
										{/if}
									</div>
									<CardDescription class="flex items-center gap-2 text-sm">
										<Calendar class="h-4 w-4" />
										{formatDistanceToNow(notification.deliveredAt, {
											addSuffix: true
										})}
										{#if notification.readAt}
											• {m.notifications_read_ago({
												time: formatDistanceToNow(notification.readAt, {
													addSuffix: true
												})
											})}
										{/if}
									</CardDescription>
								</div>
							</div>

							{#if isUnread(notification)}
								<Button
									variant="outline"
									size="sm"
									onclick={() => markAsRead(notification.id)}
									disabled={markingAsRead.has(notification.id)}
									class="flex shrink-0 items-center gap-1.5"
								>
									<Check class="h-3.5 w-3.5" />
									{markingAsRead.has(notification.id)
										? m.notifications_marking()
										: m.notifications_mark_read()}
								</Button>
							{/if}
						</div>
					</CardHeader>
					<CardContent>
						<div class="flex flex-row items-center gap-2">
							{#if notification.notification.contextType == 'conversation'}
								<ConversationContextImage
									conversation_id={notification.notification.contextId}
								/>
							{/if}
							<div class="prose prose-sm max-w-none">
								<p class="text-muted-foreground text-sm whitespace-pre-wrap">
									{notification.notification.content}
								</p>
							</div>
						</div>

						<Separator class="my-4" />

						<div
							class="text-muted-foreground flex items-center justify-between text-xs"
						>
							<div class="flex items-center gap-4">
								<span
									>{m.notifications_delivered_via({
										method: notification.deliveryMethod.replace('_', ' ')
									})}</span
								>
							</div>
						</div>
					</CardContent>
				</Card>
			{/each}
		</div>

		{#if displayNotifications.total > displayNotifications.records.length}
			<div class="mt-6 text-center">
				<Button variant="outline">
					{m.notifications_load_more({
						count: displayNotifications.total - displayNotifications.records.length
					})}
				</Button>
			</div>
		{/if}
	{/if}
</div>
