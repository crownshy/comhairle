function open(id: string): void {
	const dialog = document.getElementById(id) as HTMLDialogElement | null;
	dialog?.showModal();
}

function close(id: string): void {
	const dialog = document.getElementById(id) as HTMLDialogElement | null;
	dialog?.close();
}

const IDialog = {
	open,
	close
} as const;

export default IDialog;
