import { ref } from 'vue';

let zhHantConverter: ((input: string) => string) | null = null;
let zhHantLoadPromise: Promise<void> | null = null;
function ensureZhHantLoaded(): Promise<void> {
  if (zhHantConverter) return Promise.resolve();
  if (!zhHantLoadPromise) {
    zhHantLoadPromise = import('./zhHant')
      .then((mod) => {
        zhHantConverter = mod.zhHansToZhHant;
      })
      .catch(() => {
        zhHantLoadPromise = null;
      });
  }
  return zhHantLoadPromise;
}

export function zhHansToZhHant(input: string): string {
  return zhHantConverter ? zhHantConverter(input) : input;
}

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

type LocaleDict = Record<string, string>;
type LocaleModule = { default?: LocaleDict } | LocaleDict;

const LOCALE_LOADERS: Record<Locale, () => Promise<LocaleModule>> = {
  en: () => import('./locales/en.json'),
  'zh-CN': () => import('./locales/zh-CN.json'),
  'zh-TW': () => import('./locales/zh-TW.json'),
  de: () => import('./locales/de.json'),
  ja: () => import('./locales/ja.json'),
  hi: () => import('./locales/hi.json'),
  fr: () => import('./locales/fr.json'),
  ru: () => import('./locales/ru.json'),
  it: () => import('./locales/it.json'),
  pt: () => import('./locales/pt.json'),
  ko: () => import('./locales/ko.json'),
  es: () => import('./locales/es.json'),
  tr: () => import('./locales/tr.json'),
  id: () => import('./locales/id.json'),
  nl: () => import('./locales/nl.json'),
  ar: () => import('./locales/ar.json'),
  vi: () => import('./locales/vi.json'),
};

export const LOCALE_MESSAGES: Partial<Record<Locale, LocaleDict>> = {};

const localeLoadVersion = ref(0);
const localeLoadPromises: Partial<Record<Locale, Promise<LocaleDict>>> = {};
const EN_PHRASE_TO_KEY = new Map<string, string>();
const ZH_PHRASE_TO_KEY = new Map<string, string>();

function indexPhraseMap(target: Map<string, string>, dict: LocaleDict): void {
  if (target.size > 0) return;
  for (const [k, v] of Object.entries(dict)) {
    if (v && !target.has(v)) target.set(v, k);
  }
}

function loadSingleLocale(loc: Locale, notify = true): Promise<LocaleDict> {
  const cached = LOCALE_MESSAGES[loc];
  if (cached) return Promise.resolve(cached);
  const inFlight = localeLoadPromises[loc];
  if (inFlight) return inFlight;

  const loader = LOCALE_LOADERS[loc] ?? LOCALE_LOADERS.en;
  const promise = loader()
    .then((mod) => {
      const dict = (
        mod && typeof mod === 'object' && 'default' in mod && mod.default
          ? mod.default
          : mod
      ) as LocaleDict;
      LOCALE_MESSAGES[loc] = dict;
      if (loc === 'en') indexPhraseMap(EN_PHRASE_TO_KEY, dict);
      else if (loc === 'zh-CN') indexPhraseMap(ZH_PHRASE_TO_KEY, dict);
      if (notify) localeLoadVersion.value += 1;
      return dict;
    })
    .catch(() => {
      delete localeLoadPromises[loc];
      return LOCALE_MESSAGES[loc] ?? {};
    });

  localeLoadPromises[loc] = promise;
  return promise;
}

export async function ensureLocaleLoaded(loc: Locale = activeLocale.value): Promise<void> {
  const tasks: Array<Promise<unknown>> = [loadSingleLocale(loc, false)];
  if (loc === 'zh-TW') {
    tasks.push(loadSingleLocale('zh-CN', false), ensureZhHantLoaded());
  } else if (loc !== 'en' && loc !== 'zh-CN') {
    tasks.push(loadSingleLocale('en', false), loadSingleLocale('zh-CN', false));
  }
  await Promise.all(tasks);
  localeLoadVersion.value += 1;
}

export async function loadAllLocales(): Promise<void> {
  await Promise.all([...SUPPORTED_LOCALES.map((loc) => loadSingleLocale(loc, false)), ensureZhHantLoaded()]);
  localeLoadVersion.value += 1;
}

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

export function tr(zh: string, enFallback: string): string {
  void localeLoadVersion.value;
  const loc = activeLocale.value;
  if (loc === 'zh-CN') return zh;
  if (loc === 'zh-TW') {
    const twDict = LOCALE_MESSAGES['zh-TW'];
    if (!twDict) {
      void ensureLocaleLoaded('zh-TW');
      return zhHansToZhHant(zh);
    }
    if (Object.prototype.hasOwnProperty.call(twDict, zh)) return twDict[zh];
    const twKey = ZH_PHRASE_TO_KEY.get(zh);
    if (twKey && Object.prototype.hasOwnProperty.call(twDict, twKey)) return twDict[twKey];
    return zhHansToZhHant(zh);
  }
  if (loc === 'en') return enFallback;
  const dict = LOCALE_MESSAGES[loc];
  if (!dict) {
    void ensureLocaleLoaded(loc);
    return enFallback;
  }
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
  return enFallback;
}

export function selectBilingualLegalText(zh: string, enFallback: string): string {
  void localeLoadVersion.value;
  const loc = activeLocale.value;
  if (loc === 'zh-CN') return zh;
  if (loc === 'zh-TW') {
    if (!LOCALE_MESSAGES['zh-TW']) {
      void ensureLocaleLoaded('zh-TW');
    }
    return zhHansToZhHant(zh);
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

const DATE_FMT_CACHE = new Map<string, Intl.DateTimeFormat>();
const NUM_FMT_CACHE = new Map<string, Intl.NumberFormat>();
const INTL_CACHE_MAX = 64;

function getDateFormatter(lang: string, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = `${lang}|${JSON.stringify(options)}`;
  let fmt = DATE_FMT_CACHE.get(key);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat(lang, options);
    if (DATE_FMT_CACHE.size >= INTL_CACHE_MAX) {
      const first = DATE_FMT_CACHE.keys().next().value;
      if (first !== undefined) DATE_FMT_CACHE.delete(first);
    }
    DATE_FMT_CACHE.set(key, fmt);
  }
  return fmt;
}

function getNumberFormatter(lang: string, options?: Intl.NumberFormatOptions): Intl.NumberFormat {
  const key = options ? `${lang}|${JSON.stringify(options)}` : lang;
  let fmt = NUM_FMT_CACHE.get(key);
  if (!fmt) {
    fmt = new Intl.NumberFormat(lang, options);
    if (NUM_FMT_CACHE.size >= INTL_CACHE_MAX) {
      const first = NUM_FMT_CACHE.keys().next().value;
      if (first !== undefined) NUM_FMT_CACHE.delete(first);
    }
    NUM_FMT_CACHE.set(key, fmt);
  }
  return fmt;
}

export function t(key: string, params?: Record<string, string | number>): string {
  void localeLoadVersion.value;
  const loc = activeLocale.value;
  const dict = LOCALE_MESSAGES[loc];
  if (!dict) {
    void ensureLocaleLoaded(loc);
  }
  const enDict = LOCALE_MESSAGES.en;
  const zhDict = LOCALE_MESSAGES['zh-CN'];
  let template =
    dict && Object.prototype.hasOwnProperty.call(dict, key)
      ? dict[key]
      : enDict && Object.prototype.hasOwnProperty.call(enDict, key)
        ? enDict[key]
        : zhDict && Object.prototype.hasOwnProperty.call(zhDict, key)
          ? zhDict[key]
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
    return getDateFormatter(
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
    return getNumberFormatter(htmlLangTag(loc), options).format(value);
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
    return getNumberFormatter(htmlLangTag(loc), {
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
