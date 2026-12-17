<script lang="ts">
	import type { PublicTheme } from '@crownshy/api-client/api';
	import { Badge } from '$lib/components/ui/badge';
	import { m } from '$lib/paraglide/messages';

	/**
	 * The step's themes with how many shared summaries each groups. The summaries stay with the
	 * organisers, so readers only get the count (ADR-0061).
	 */
	type Props = {
		themes: PublicTheme[];
	};

	let { themes }: Props = $props();

	const summaryCount = (count: number) =>
		count === 1
			? m.report_theme_summary_count_one({ count })
			: m.report_theme_summary_count({ count });
</script>

{#if themes.length === 0}
	<p class="text-muted-foreground text-base">{m.report_no_themes_yet()}</p>
{:else}
	<ul class="flex flex-col gap-2">
		<!-- Themes carry no id in the public data, and titles can repeat. -->
		{#each themes as theme, index (index)}
			<li class="bg-card flex flex-col gap-1 rounded-xl border p-4">
				<span class="text-base font-semibold">
					{theme.title}
					<Badge variant="secondary">{summaryCount(theme.contributions)}</Badge>
				</span>
				<span class="text-muted-foreground text-base">{theme.description}</span>
			</li>
		{/each}
	</ul>
{/if}
