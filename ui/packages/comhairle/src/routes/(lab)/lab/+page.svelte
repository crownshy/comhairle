<script lang="ts">
	import { resolve } from '$app/paths';
	import { ArrowRight } from 'lucide-svelte';
	import * as Card from '$lib/components/ui/card';

	type Experiment = {
		title: string;
		description: string;
		href: string;
		people: string;
	};

	// Add a row here for each new experiment folder. See ../NOTES.md.
	const EXPERIMENTS: Experiment[] = [
		{
			title: 'Home and Conversations redesign',
			description:
				'One page from the welcome hero to the full list of conversations, the conversation landing page and its share menu.',
			href: resolve('/(lab)/home-lab'),
			people: 'Design team'
		}
	];
</script>

<!-- Each href is built with resolve() in EXPERIMENTS, which this rule can't see. -->
<!-- eslint-disable svelte/no-navigation-without-resolve -->

<svelte:head>
	<title>Design lab</title>
	<meta name="robots" content="noindex" />
</svelte:head>

<main class="mx-auto flex w-full max-w-3xl flex-col gap-8 px-4 py-12 md:px-8 md:py-16">
	<header class="flex flex-col gap-2">
		<h1 class="text-3xl font-bold tracking-tight">Design lab</h1>
		<p class="text-muted-foreground text-lg">
			Design experiments on mock data. Each one lives in its own folder and doesn't affect the
			others.
		</p>
	</header>

	<ul class="flex flex-col gap-4">
		{#each EXPERIMENTS as experiment (experiment.href)}
			<li>
				<a href={experiment.href} class="group block rounded-xl">
					<Card.Root class="group-hover:border-primary transition-colors">
						<Card.Header>
							<Card.Title class="flex items-center justify-between gap-4 text-xl">
								{experiment.title}
								<ArrowRight
									class="text-muted-foreground group-hover:text-primary size-5 shrink-0"
								/>
							</Card.Title>
							<Card.Description class="text-base"
								>{experiment.description}</Card.Description
							>
						</Card.Header>
						<Card.Content>
							<p class="text-muted-foreground text-base">
								{experiment.people} ·
								<span class="font-mono">{experiment.href}</span>
							</p>
						</Card.Content>
					</Card.Root>
				</a>
			</li>
		{/each}
	</ul>
</main>
