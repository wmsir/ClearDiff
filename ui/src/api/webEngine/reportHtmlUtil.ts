/**
 * Shared XSS-safe HTML escaping, byte formatting, and 17-locale (+ bn) report
 * localization utilities for self-contained ClearDiff HTML reports.
 */

export type ReportLocaleCode =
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
  | 'vi'
  | 'bn';

export interface ResolvedReportLocale {
  code: ReportLocaleCode;
  htmlLang: string;
  htmlDir: 'ltr' | 'rtl';
}

export function escapeHtmlWeb(input: unknown): string {
  const s = input == null ? '' : String(input);
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function sanitizeImageDataUrlWeb(url: unknown): string {
  if (typeof url !== 'string') return '';
  const trimmed = url.trim();
  if (/^data:image\/(?:png|jpeg|jpg|webp|gif|bmp|svg\+xml|avif|x-icon);base64,[A-Za-z0-9+/=\s]+$/i.test(trimmed)) {
    return trimmed;
  }
  return '';
}

export function formatBytesCompactWeb(bytes: number): string {
  const n = Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
  if (n < 1024) return `${Math.round(n)} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let val = n / 1024;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx++;
  }
  return `${val.toFixed(val >= 100 ? 0 : val >= 10 ? 1 : 2)} ${units[idx]}`;
}

export function resolveReportLocaleWeb(raw?: string | null): ResolvedReportLocale {
  const tag = String(raw ?? '').trim().toLowerCase().replace(/_/g, '-');
  if (!tag || tag === 'auto') {
    return { code: 'en', htmlLang: 'en', htmlDir: 'ltr' };
  }
  if (
    tag.startsWith('zh-tw') ||
    tag.startsWith('zh-hk') ||
    tag.startsWith('zh-mo') ||
    tag.includes('hant')
  ) {
    return { code: 'zh-TW', htmlLang: 'zh-Hant', htmlDir: 'ltr' };
  }
  if (tag === 'zh' || tag.startsWith('zh-')) {
    return { code: 'zh-CN', htmlLang: 'zh-CN', htmlDir: 'ltr' };
  }
  const primary = tag.split(/[-.@]/)[0];
  switch (primary) {
    case 'de':
      return { code: 'de', htmlLang: 'de', htmlDir: 'ltr' };
    case 'ja':
      return { code: 'ja', htmlLang: 'ja', htmlDir: 'ltr' };
    case 'hi':
      return { code: 'hi', htmlLang: 'hi', htmlDir: 'ltr' };
    case 'fr':
      return { code: 'fr', htmlLang: 'fr', htmlDir: 'ltr' };
    case 'ru':
      return { code: 'ru', htmlLang: 'ru', htmlDir: 'ltr' };
    case 'it':
      return { code: 'it', htmlLang: 'it', htmlDir: 'ltr' };
    case 'pt':
      return { code: 'pt', htmlLang: 'pt', htmlDir: 'ltr' };
    case 'ko':
      return { code: 'ko', htmlLang: 'ko', htmlDir: 'ltr' };
    case 'es':
      return { code: 'es', htmlLang: 'es', htmlDir: 'ltr' };
    case 'tr':
      return { code: 'tr', htmlLang: 'tr', htmlDir: 'ltr' };
    case 'id':
    case 'in':
      return { code: 'id', htmlLang: 'id', htmlDir: 'ltr' };
    case 'nl':
      return { code: 'nl', htmlLang: 'nl', htmlDir: 'ltr' };
    case 'ar':
      return { code: 'ar', htmlLang: 'ar', htmlDir: 'rtl' };
    case 'vi':
      return { code: 'vi', htmlLang: 'vi', htmlDir: 'ltr' };
    case 'bn':
      return { code: 'bn', htmlLang: 'bn', htmlDir: 'ltr' };
    default:
      return { code: 'en', htmlLang: 'en', htmlDir: 'ltr' };
  }
}

export function pickLocaleStrings<T extends object>(
  table: Partial<Record<ReportLocaleCode, Partial<T>>> & { en: T },
  code: ReportLocaleCode,
): T {
  const override = table[code];
  if (!override || code === 'en') return table.en;
  return { ...table.en, ...override };
}
