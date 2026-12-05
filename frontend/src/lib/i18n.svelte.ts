import en from './translations/en.json';
import es from './translations/es.json';
import eu from './translations/eu.json';

export type MessageKey = keyof typeof en;
const dictionaries = { en, es, eu } satisfies Record<string, Record<MessageKey, string>>;
export type Locale = keyof typeof dictionaries;

export const LOCALE_NAMES: Record<Locale, string> = {
	en: 'English',
	es: 'Español',
	eu: 'Euskara'
};

const STORAGE_KEY = 'samba-manager.locale';

function isLocale(v: unknown): v is Locale {
	return typeof v === 'string' && v in dictionaries;
}

function initialLocale(): Locale {
	const saved = globalThis.localStorage?.getItem(STORAGE_KEY);
	if (isLocale(saved)) return saved;
	const nav = globalThis.navigator?.language?.slice(0, 2);
	return isLocale(nav) ? nav : 'en';
}

class I18n {
	#locale = $state<Locale>(initialLocale());

	get locale() {
		return this.#locale;
	}

	set locale(v: Locale) {
		if (!isLocale(v)) return;
		this.#locale = v;
		globalThis.localStorage?.setItem(STORAGE_KEY, v);
		if (typeof document !== 'undefined') document.documentElement.lang = v;
	}

	t = (key: MessageKey, vars: Record<string, string | number> = {}): string => {
		const text: string = dictionaries[this.#locale][key] ?? en[key];
		return text.replace(/\{(\w+)\}/g, (_, k: string) => String(vars[k] ?? `{${k}}`));
	};
}

export const i18n = new I18n();
export const t = i18n.t;
