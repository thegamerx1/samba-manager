export function formatTime(us: number, locale: string): string {
	return new Intl.DateTimeFormat(locale, {
		year: 'numeric',
		month: '2-digit',
		day: '2-digit',
		hour: '2-digit',
		minute: '2-digit',
		second: '2-digit',
		fractionalSecondDigits: 3
	}).format(new Date(us / 1000));
}

export function timeZone(): string {
	return Intl.DateTimeFormat().resolvedOptions().timeZone;
}

export function hexMask(mask: number | null): string {
	return mask === null ? '' : `0x${mask.toString(16).padStart(8, '0')}`;
}
