export const DRAFT_STORAGE_KEY = 'cleardiff.unsavedDrafts.v1';
const MAX_DRAFT_CHARS = 1_000_000; // ~2 MB UTF-16 per draft
const MAX_STORE_CHARS = 3_000_000; // ~6 MB UTF-16 total store
const MAX_DRAFT_ENTRIES = 12;
const DRAFT_TTL_MS = 7 * 24 * 60 * 60 * 1000; // Auto-expire unsaved drafts after 7 days

const SENSITIVE_DRAFT_PATH_RE =
  /(?:^|\/)(?:\.env(?:\.[^/]+)?|id_rsa(?:\.[^/]+)?|id_ed25519(?:\.[^/]+)?|id_ecdsa(?:\.[^/]+)?|[^/]*\.(?:pem|key|p12|pfx|jks|keystore|cdlic|kdbx)|[^/]*(?:secret|credential|password|private[_-]?key)[^/]*)$/i;

function isSensitiveDraftPath(path: string): boolean {
  return Boolean(path) && SENSITIVE_DRAFT_PATH_RE.test(path);
}

let cachedStore: DraftStoreMap | null = null;

export interface TextCompareDraftSnapshot {
  leftText: string;
  rightText: string;
  leftDirty: boolean;
  rightDirty: boolean;
  savedAt: number;
}

export interface TextMergeDraftSnapshot {
  customOutputText: string;
  savedAt: number;
}

export interface TableEditDraftSnapshot {
  leftEdits: Array<[string, string]>;
  rightEdits: Array<[string, string]>;
  hasHeader?: boolean;
  delimiter?: string;
  savedAt: number;
}

interface StoredDraftEnvelope {
  savedAt: number;
  size: number;
  data: unknown;
}

type DraftStoreMap = Record<string, StoredDraftEnvelope>;

/**
 * Keys whose drafts the user explicitly discarded (e.g. "Discard & Close").
 * Views must not re-save them while unmounting.
 */
const suppressedKeys = new Set<string>();

export function discardDraftForSession(
  kind: string,
  leftPath: string,
  rightPath: string,
  basePath = '',
  outputPath = '',
): void {
  if (kind !== 'textCompare' && kind !== 'textMerge' && kind !== 'tableCompare') return;
  const key = makeDraftKey(kind, leftPath, rightPath, basePath, outputPath);
  if (!key) return;
  suppressedKeys.add(key);
  clearDraftSnapshot(key);
  // Lift the suppression once the closing view has unmounted, so reopening & editing saves again
  window.setTimeout(() => suppressedKeys.delete(key), 1500);
}

function normalizeKeyPart(raw: string): string {
  return raw.trim().replace(/\\/g, '/');
}

export function makeDraftKey(
  kind: 'textCompare' | 'textMerge' | 'tableCompare',
  leftPath: string,
  rightPath: string,
  basePath = '',
  outputPath = '',
): string | null {
  const l = normalizeKeyPart(leftPath);
  const r = normalizeKeyPart(rightPath);
  const b = normalizeKeyPart(basePath);
  const o = normalizeKeyPart(outputPath);
  if (!l && !r && !b && !o) return null;
  // Never persist sensitive key/secret/env files into browser localStorage
  if (
    isSensitiveDraftPath(l) ||
    isSensitiveDraftPath(r) ||
    isSensitiveDraftPath(b) ||
    isSensitiveDraftPath(o)
  ) {
    return null;
  }
  if (kind === 'textCompare') return `tc|${l}|${r}`;
  if (kind === 'tableCompare') return `tb|${l}|${r}`;
  return `tm|${l}|${b}|${r}|${o}`;
}

function pruneExpiredDrafts(store: DraftStoreMap, now = Date.now()): boolean {
  let changed = false;
  for (const [k, env] of Object.entries(store)) {
    if (!env || typeof env !== 'object' || typeof env.savedAt !== 'number' || now - env.savedAt > DRAFT_TTL_MS) {
      delete store[k];
      changed = true;
    }
  }
  return changed;
}

function readStore(): DraftStoreMap {
  if (cachedStore !== null) {
    if (pruneExpiredDrafts(cachedStore)) {
      writeStore(cachedStore);
    }
    return cachedStore;
  }
  try {
    const raw = localStorage.getItem(DRAFT_STORAGE_KEY);
    if (!raw) {
      cachedStore = {};
      return cachedStore;
    }
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      cachedStore = {};
      return cachedStore;
    }
    cachedStore = parsed as DraftStoreMap;
    if (pruneExpiredDrafts(cachedStore)) {
      writeStore(cachedStore);
    }
    return cachedStore;
  } catch {
    cachedStore = {};
    return cachedStore;
  }
}

function writeStore(store: DraftStoreMap): boolean {
  const now = Date.now();
  const entries = Object.entries(store)
    .filter(([, v]) => v && typeof v === 'object' && typeof v.savedAt === 'number' && now - v.savedAt <= DRAFT_TTL_MS)
    .sort((a, b) => b[1].savedAt - a[1].savedAt);

  const trimmed: DraftStoreMap = {};
  let totalChars = 0;
  for (const [k, env] of entries) {
    if (Object.keys(trimmed).length >= MAX_DRAFT_ENTRIES) break;
    const sz = typeof env.size === 'number' ? env.size : JSON.stringify(env.data).length;
    if (sz > MAX_DRAFT_CHARS) continue;
    if (totalChars + sz > MAX_STORE_CHARS && Object.keys(trimmed).length > 0) break;
    trimmed[k] = { savedAt: env.savedAt, size: sz, data: env.data };
    totalChars += sz;
  }

  cachedStore = trimmed;

  try {
    if (Object.keys(trimmed).length === 0) {
      localStorage.removeItem(DRAFT_STORAGE_KEY);
    } else {
      localStorage.setItem(DRAFT_STORAGE_KEY, JSON.stringify(trimmed));
    }
    return true;
  } catch {
    // Quota fallback: evict oldest entries one-by-one so other tabs' newer drafts survive
    const kept = Object.entries(trimmed);
    while (kept.length > 1) {
      kept.pop();
      try {
        const subset: DraftStoreMap = {};
        for (const [k, v] of kept) subset[k] = v;
        localStorage.setItem(DRAFT_STORAGE_KEY, JSON.stringify(subset));
        cachedStore = subset;
        return true;
      } catch {
        // Keep evicting oldest until storage accepts it
      }
    }
    return false;
  }
}

export function saveDraftSnapshot<T extends { savedAt: number }>(key: string, payload: T): boolean {
  if (!key) return false;
  if (suppressedKeys.has(key)) return false;
  let serializedSize = 0;
  try {
    serializedSize = JSON.stringify(payload).length;
  } catch {
    return false;
  }
  if (serializedSize > MAX_DRAFT_CHARS) {
    // Never leave an outdated snapshot behind when the current edit is too large to keep
    clearDraftSnapshot(key);
    return false;
  }
  const store = readStore();
  store[key] = {
    savedAt: payload.savedAt,
    size: serializedSize,
    data: payload,
  };
  return writeStore(store);
}

export function loadDraftSnapshot<T extends { savedAt: number }>(key: string): T | null {
  if (!key) return null;
  const store = readStore();
  const env = store[key];
  if (!env || !env.data || typeof env.data !== 'object') return null;
  return env.data as T;
}

export function clearDraftSnapshot(key: string): void {
  if (!key) return;
  const store = readStore();
  if (!(key in store)) return;
  delete store[key];
  writeStore(store);
}

export const MAX_DRAFT_TEXT_CHARS = MAX_DRAFT_CHARS - 4096;

export function formatDraftTime(ts: number): string {
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n: number) => (n < 10 ? `0${n}` : String(n));
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  return sameDay ? hm : `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${hm}`;
}
