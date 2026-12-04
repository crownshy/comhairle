# Design lab

Design experiments on mock data, kept on the `design/lab` branch. Open `/lab` for the list.

The `(lab)` folder is a SvelteKit route group: the brackets keep it out of the URL, so each
experiment folder gets its own address (`home-lab/` is `/home-lab`). Every experiment runs
at the same time, so there's nothing to switch on or off.

## Adding an experiment

1. Make a folder here named `<name>-lab`, with its own `+layout.svelte`, `+page.svelte`,
   mock data, `components/` and `NOTES.md`. Add `<meta name="robots" content="noindex">` in
   its layout.
2. Add a row for it to `EXPERIMENTS` in `lab/+page.svelte`.

## Keeping experiments apart

- **Experiments never import from each other.** To reuse a component from another
  experiment, copy it into yours. Then changing one experiment can't break another.
- Shared app code from `$lib` is fine to use, but don't change it for an experiment.
- When an experiment graduates, rebuild it in the real routes on its own branch off
  `staging`, rather than merging this branch.
