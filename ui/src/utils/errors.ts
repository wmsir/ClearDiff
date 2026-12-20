import { localizeDisplayText, tr } from '../i18n';

const MAX_ERROR_LEN = 260;

/**
 * Normalizes raw IPC / fetch / runtime exceptions into concise, localized user-facing copy
 * without exposing raw stack traces, internal error prefixes, or HTML error bodies.
 */
export function formatUserError(err: unknown, fallback?: string): string {
  let raw = '';
  if (err instanceof Error) {
    raw = err.message || err.name || '';
  } else if (typeof err === 'string') {
    raw = err;
  } else if (err && typeof err === 'object') {
    const obj = err as { message?: unknown; error?: unknown };
    if (typeof obj.message === 'string' && obj.message.trim()) raw = obj.message;
    else if (typeof obj.error === 'string' && obj.error.trim()) raw = obj.error;
    else raw = String(err);
  } else if (err != null) {
    raw = String(err);
  }

  const trimmed = raw
    .replace(/^Error:\s*/i, '')
    .replace(/^TypeError:\s*/i, '')
    .replace(/^DOMException:\s*/i, '')
    .trim();

  if (!trimmed || trimmed === '[object Object]') {
    return fallback || tr('操作未能完成，请稍后重试', 'Operation failed, please try again later');
  }

  if (
    (err instanceof Error && err.name === 'AbortError') ||
    /\b(AbortError|TimeoutError|timed?\s*out|user aborted a request)\b/i.test(trimmed)
  ) {
    return tr('网络请求超时，请检查网络连接后重试', 'Request timed out. Please check your network and try again.');
  }

  if (
    /^(Failed to fetch|Load failed|NetworkError when attempting to fetch resource|fetch failed)/i.test(trimmed)
  ) {
    return tr('无法连接服务器，请检查网络或代理设置后重试', 'Unable to reach the server. Please check your network connection and try again.');
  }

  if (/^HTTP\s+429\b/i.test(trimmed)) {
    return tr('请求过于频繁，请稍后再试', 'Too many requests. Please wait a moment and try again.');
  }

  if (/^HTTP\s+5\d\d\b/i.test(trimmed)) {
    return tr('服务暂时不可用，请稍后重试', 'Service is temporarily unavailable. Please try again shortly.');
  }

  const localized = localizeDisplayText(trimmed).replace(/\s+/g, ' ').trim();
  if (localized.length > MAX_ERROR_LEN) {
    return `${localized.slice(0, MAX_ERROR_LEN - 1)}…`;
  }
  return localized || fallback || tr('操作未能完成，请稍后重试', 'Operation failed, please try again later');
}
