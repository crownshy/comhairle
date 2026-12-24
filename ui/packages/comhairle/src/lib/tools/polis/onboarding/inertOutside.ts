/**
 * Makes everything on the page inert except the given elements and their ancestors, so
 * keyboard and screen reader users can only reach what the spotlight leaves visible.
 * Returns a function that undoes it.
 */
export function inertOutside(keep: Element[]): () => void {
	const madeInert: HTMLElement[] = [];

	function walk(parent: Element) {
		for (const child of Array.from(parent.children)) {
			if (!(child instanceof HTMLElement)) continue;
			if (keep.includes(child)) continue;
			if (keep.some((kept) => child.contains(kept))) {
				walk(child);
			} else if (!child.hasAttribute('inert')) {
				child.setAttribute('inert', '');
				madeInert.push(child);
			}
		}
	}

	walk(document.body);

	return () => {
		for (const element of madeInert) element.removeAttribute('inert');
	};
}
