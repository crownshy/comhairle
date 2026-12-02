<script lang="ts">
	import { m } from '$lib/paraglide/messages';
</script>

<article class="prose mx-auto w-full" aria-busy="true" aria-live="polite">
	<!-- Heading -->
	<div class="bg-muted/60 mb-6 h-8 w-3/4 animate-pulse rounded"></div>

	<!-- Paragraph 1 -->
	<div class="mb-6 space-y-3">
		<div class="bg-muted/50 h-3 w-full animate-pulse rounded"></div>
		<div class="bg-muted/50 h-3 w-[95%] animate-pulse rounded"></div>
		<div class="bg-muted/50 h-3 w-[90%] animate-pulse rounded"></div>
		<div class="bg-muted/50 h-3 w-[60%] animate-pulse rounded"></div>
	</div>

	<!-- Subheading -->
	<div class="bg-muted/60 mt-8 mb-4 h-5 w-1/2 animate-pulse rounded"></div>

	<!-- Paragraph 2 -->
	<div class="mb-6 space-y-3">
		<div class="bg-muted/50 h-3 w-full animate-pulse rounded"></div>
		<div class="bg-muted/50 h-3 w-[92%] animate-pulse rounded"></div>
		<div class="bg-muted/50 h-3 w-[85%] animate-pulse rounded"></div>
		<div class="bg-muted/50 h-3 w-[70%] animate-pulse rounded"></div>
	</div>

	<!-- Bullet list -->
	<div class="space-y-2 pl-4">
		<div class="flex items-center gap-2">
			<div class="bg-muted/60 h-2 w-2 shrink-0 animate-pulse rounded-full"></div>
			<div class="bg-muted/50 h-3 w-2/3 animate-pulse rounded"></div>
		</div>
		<div class="flex items-center gap-2">
			<div class="bg-muted/60 h-2 w-2 shrink-0 animate-pulse rounded-full"></div>
			<div class="bg-muted/50 h-3 w-3/4 animate-pulse rounded"></div>
		</div>
		<div class="flex items-center gap-2">
			<div class="bg-muted/60 h-2 w-2 shrink-0 animate-pulse rounded-full"></div>
			<div class="bg-muted/50 h-3 w-1/2 animate-pulse rounded"></div>
		</div>
	</div>

	<span class="sr-only">{m.learn_loading_content()}</span>
</article>
