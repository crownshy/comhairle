export type fontSize = 'xs' | 'sm' | 'md' | 'lg' | 'xl';

export function getFontSizeClass(fontSize: fontSize): string {
	switch (fontSize) {
		case 'xs':
		case 'sm':
		case 'lg':
		case 'xl':
			return `text-${fontSize}`;
		case 'md':
		default:
			return 'text-base';
	}
}
