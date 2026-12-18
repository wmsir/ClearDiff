import { ref } from 'vue';
import { zhHansToZhHant } from './zhHant';

import en from './locales/en.json';
import zhCN from './locales/zh-CN.json';
import zhTW from './locales/zh-TW.json';
import de from './locales/de.json';
import ja from './locales/ja.json';
import hi from './locales/hi.json';
import fr from './locales/fr.json';
import ru from './locales/ru.json';
import it from './locales/it.json';
import pt from './locales/pt.json';
import ko from './locales/ko.json';
import es from './locales/es.json';
import trLocale from './locales/tr.json';
import id from './locales/id.json';
import nl from './locales/nl.json';
import ar from './locales/ar.json';
import vi from './locales/vi.json';

export type Locale =
  | 'en'
  | 'zh-CN'
  | 'zh-TW'
  | 'de'
  | 'ja'
  | 'hi'
  | 'fr'
  | 'ru'
  | 'it'
  | 'pt'
  | 'ko'
  | 'es'
  | 'tr'
  | 'id'
  | 'nl'
  | 'ar'
  | 'vi';

export type LocalePreference = 'auto' | Locale;

export const SUPPORTED_LOCALES: readonly Locale[] = [
  'en',
  'zh-CN',
  'zh-TW',
  'de',
  'ja',
  'hi',
  'fr',
  'ru',
  'it',
  'pt',
  'ko',
  'es',
  'tr',
  'id',
  'nl',
  'ar',
  'vi',
] as const;

const EN_DICT: Record<string, string> = en;
const ZH_CN_DICT: Record<string, string> = zhCN;

export const LOCALE_MESSAGES: Record<Locale, Record<string, string>> = {
  en: EN_DICT,
  'zh-CN': ZH_CN_DICT,
  'zh-TW': zhTW,
  de,
  ja,
  hi,
  fr,
  ru,
  it,
  pt,
  ko,
  es,
  tr: trLocale,
  id,
  nl,
  ar,
  vi,
};

let hostInitialLocale: Locale | null = null;

export function matchLocaleTag(raw: string | null | undefined): Locale | null {
  const tag = String(raw || '').trim().toLowerCase().replace(/_/g, '-');
  if (!tag) return null;
  if (
    tag === 'zh-tw' ||
    tag.startsWith('zh-tw-') ||
    tag.startsWith('zh-hk') ||
    tag.startsWith('zh-mo') ||
    tag.includes('hant')
  ) {
    return 'zh-TW';
  }
  if (
    tag === 'zh' ||
    tag === 'zh-cn' ||
    tag.startsWith('zh-cn-') ||
    tag.startsWith('zh-sg') ||
    tag.includes('hans') ||
    tag.startsWith('zh-')
  ) {
    return 'zh-CN';
  }
  const primary = tag.split('-')[0];
  switch (primary) {
    case 'en':
      return 'en';
    case 'de':
      return 'de';
    case 'ja':
      return 'ja';
    case 'hi':
      return 'hi';
    case 'fr':
      return 'fr';
    case 'ru':
      return 'ru';
    case 'it':
      return 'it';
    case 'pt':
      return 'pt';
    case 'ko':
      return 'ko';
    case 'es':
      return 'es';
    case 'tr':
      return 'tr';
    case 'id':
    case 'in':
      return 'id';
    case 'nl':
      return 'nl';
    case 'ar':
      return 'ar';
    case 'vi':
      return 'vi';
    default:
      return null;
  }
}

export function setHostInitialLocale(raw: string | null | undefined): void {
  hostInitialLocale = matchLocaleTag(raw);
}

export function detectSystemLocale(): Locale {
  if (hostInitialLocale) return hostInitialLocale;
  if (typeof navigator === 'undefined') return 'en';
  const candidates: string[] = [];
  if (Array.isArray(navigator.languages)) {
    candidates.push(...navigator.languages);
  }
  if (navigator.language) {
    candidates.push(navigator.language);
  }
  for (const raw of candidates) {
    const matched = matchLocaleTag(raw);
    if (matched) return matched;
  }
  return 'en';
}

export function resolveLocale(pref?: string | null): Locale {
  const v = String(pref || '').trim();
  if (!v || v.toLowerCase() === 'auto') return detectSystemLocale();
  return matchLocaleTag(v) ?? 'en';
}

export const activeLocale = ref<Locale>(detectSystemLocale());

export function isRtlLocale(loc: Locale = activeLocale.value): boolean {
  return loc === 'ar';
}

export function htmlLangTag(loc: Locale = activeLocale.value): string {
  return loc;
}

export function localeTag(): Locale {
  return activeLocale.value;
}

export function localeBadgeShort(loc: Locale = activeLocale.value): string {
  switch (loc) {
    case 'zh-CN':
      return '简';
    case 'zh-TW':
      return '繁';
    case 'de':
      return 'DE';
    case 'ja':
      return '日';
    case 'hi':
      return 'हि';
    case 'fr':
      return 'FR';
    case 'ru':
      return 'RU';
    case 'it':
      return 'IT';
    case 'pt':
      return 'PT';
    case 'ko':
      return '한';
    case 'es':
      return 'ES';
    case 'tr':
      return 'TR';
    case 'id':
      return 'ID';
    case 'nl':
      return 'NL';
    case 'ar':
      return 'ع';
    case 'vi':
      return 'VI';
    default:
      return 'EN';
  }
}

export function localeNativeName(loc: Locale = activeLocale.value): string {
  switch (loc) {
    case 'en':
      return 'English';
    case 'zh-CN':
      return '简体中文';
    case 'zh-TW':
      return '繁體中文';
    case 'de':
      return 'Deutsch';
    case 'ja':
      return '日本語';
    case 'hi':
      return 'हिन्दी';
    case 'fr':
      return 'Français';
    case 'ru':
      return 'Русский';
    case 'it':
      return 'Italiano';
    case 'pt':
      return 'Português';
    case 'ko':
      return '한국어';
    case 'es':
      return 'Español';
    case 'tr':
      return 'Türkçe';
    case 'id':
      return 'Bahasa Indonesia';
    case 'nl':
      return 'Nederlands';
    case 'ar':
      return 'العربية';
    case 'vi':
      return 'Tiếng Việt';
    default:
      return 'English';
  }
}

const EN_PHRASE_TO_KEY = new Map<string, string>();
const ZH_PHRASE_TO_KEY = new Map<string, string>();
for (const [k, v] of Object.entries(EN_DICT)) {
  if (v && !EN_PHRASE_TO_KEY.has(v)) EN_PHRASE_TO_KEY.set(v, k);
}
for (const [k, v] of Object.entries(ZH_CN_DICT)) {
  if (v && !ZH_PHRASE_TO_KEY.has(v)) ZH_PHRASE_TO_KEY.set(v, k);
}

export function tr(zh: string, enFallback: string): string {
  const loc = activeLocale.value;
  if (loc === 'zh-CN') return zh;
  if (loc === 'zh-TW') {
    const twDict = LOCALE_MESSAGES['zh-TW'];
    if (Object.prototype.hasOwnProperty.call(twDict, zh)) return twDict[zh];
    const twKey = ZH_PHRASE_TO_KEY.get(zh);
    if (twKey && Object.prototype.hasOwnProperty.call(twDict, twKey)) return twDict[twKey];
    return zhHansToZhHant(zh);
  }
  if (loc === 'en') return enFallback;
  const dict = LOCALE_MESSAGES[loc];
  if (dict) {
    if (Object.prototype.hasOwnProperty.call(dict, zh)) return dict[zh];
    if (Object.prototype.hasOwnProperty.call(dict, enFallback)) return dict[enFallback];
    const exactEnKey = EN_PHRASE_TO_KEY.get(enFallback);
    if (exactEnKey && Object.prototype.hasOwnProperty.call(dict, exactEnKey)) return dict[exactEnKey];
    const trimmedEn = enFallback.trim();
    if (trimmedEn && trimmedEn !== enFallback) {
      const trimmedKey = EN_PHRASE_TO_KEY.get(trimmedEn);
      if (trimmedKey && Object.prototype.hasOwnProperty.call(dict, trimmedKey)) {
        const idx = enFallback.indexOf(trimmedEn);
        return `${enFallback.slice(0, idx)}${dict[trimmedKey]}${enFallback.slice(idx + trimmedEn.length)}`;
      }
    }
    const zhKey = ZH_PHRASE_TO_KEY.get(zh);
    if (zhKey && Object.prototype.hasOwnProperty.call(dict, zhKey)) return dict[zhKey];
  }
  return enFallback;
}

/**
 * Formats bilingual backend error/status messages (`"中文提示 / English message"`) strictly into
 * the active UI language so non-Chinese users never see raw Chinese characters and zh-TW users see
 * Traditional Chinese cleanly.
 */
export function localizeDisplayText(raw: string): string {
  const text = String(raw ?? '');
  if (!text) return '';
  const cleaned = text.replace(/^\[CLEARDIFF_[A-Z0-9_]+\]\s*/, '');
  const sepIdx = cleaned.indexOf(' / ');
  if (sepIdx > 0) {
    const left = cleaned.slice(0, sepIdx).trim();
    const right = cleaned.slice(sepIdx + 3).trim();
    const leftHasCjk = /[\u4e00-\u9fff]/.test(left);
    const rightHasLatin = /[A-Za-z]/.test(right);
    if (leftHasCjk && rightHasLatin) {
      return tr(left, right);
    }
  }
  if (activeLocale.value === 'zh-TW' && /[\u4e00-\u9fff]/.test(cleaned)) {
    return zhHansToZhHant(cleaned);
  }
  return cleaned;
}

export { zhHansToZhHant };

export function t(key: string, params?: Record<string, string | number>): string {
  const dict = LOCALE_MESSAGES[activeLocale.value] ?? EN_DICT;
  let template = Object.prototype.hasOwnProperty.call(dict, key)
    ? dict[key]
    : Object.prototype.hasOwnProperty.call(EN_DICT, key)
      ? EN_DICT[key]
      : Object.prototype.hasOwnProperty.call(ZH_CN_DICT, key)
        ? ZH_CN_DICT[key]
        : key;
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      template = template.split(`{${k}}`).join(String(v));
    }
  }
  return template;
}

export function formatLocaleDate(
  input: Date | number | string,
  loc: Locale = activeLocale.value,
  options?: Intl.DateTimeFormatOptions,
): string {
  const d = input instanceof Date ? input : new Date(input);
  if (Number.isNaN(d.getTime())) return '—';
  try {
    return new Intl.DateTimeFormat(
      htmlLangTag(loc),
      options ?? { year: 'numeric', month: 'short', day: 'numeric' },
    ).format(d);
  } catch {
    return d.toISOString().slice(0, 10);
  }
}

export function formatLocaleDateTime(
  input: Date | number | string,
  loc: Locale = activeLocale.value,
): string {
  return formatLocaleDate(input, loc, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function formatLocaleNumber(
  value: number,
  loc: Locale = activeLocale.value,
  options?: Intl.NumberFormatOptions,
): string {
  if (!Number.isFinite(value)) return '0';
  try {
    return new Intl.NumberFormat(htmlLangTag(loc), options).format(value);
  } catch {
    return String(value);
  }
}

export function formatLocaleCurrency(
  amount: number,
  currency: string = 'CNY',
  loc: Locale = activeLocale.value,
): string {
  if (!Number.isFinite(amount)) return '—';
  try {
    return new Intl.NumberFormat(htmlLangTag(loc), {
      style: 'currency',
      currency,
      maximumFractionDigits: Number.isInteger(amount) ? 0 : 2,
    }).format(amount);
  } catch {
    return `${currency} ${amount}`;
  }
}

export function formatLocaleBytes(bytes: number, loc: Locale = activeLocale.value): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${formatLocaleNumber(Math.round(bytes), loc)} B`;
  if (bytes < 1024 * 1024) {
    return `${formatLocaleNumber(bytes / 1024, loc, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} KB`;
  }
  if (bytes < 1024 * 1024 * 1024) {
    return `${formatLocaleNumber(bytes / (1024 * 1024), loc, { minimumFractionDigits: 2, maximumFractionDigits: 2 })} MB`;
  }
  return `${formatLocaleNumber(bytes / (1024 * 1024 * 1024), loc, { minimumFractionDigits: 2, maximumFractionDigits: 2 })} GB`;
}
