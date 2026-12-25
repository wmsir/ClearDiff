/**
 * Shared ReDoS-resistant regex validator and linear-time glob matcher.
 */

export const DEFAULT_MAX_REGEX_LEN = 256;

/**
 * Detects regex patterns prone to catastrophic backtracking (ReDoS):
 * - length exceeding `maxLen`
 * - nested quantifiers across arbitrary parenthesized group depths, e.g. `(a+)+`, `((a|b)*){2,}`
 * - alternation inside a quantified group with potentially overlapping empty/wildcard branches
 * - chained quantifiers like `a++` or `a**`
 * Returns an error reason string when unsafe, or `null` when safe.
 */
export function isPotentiallyUnsafeRegex(pattern: string, maxLen = DEFAULT_MAX_REGEX_LEN): string | null {
  if (pattern.length > maxLen) {
    return `Regex exceeds ${maxLen} characters`;
  }

  // Track paren group frames: whether the group contains a quantifier or alternation,
  // and whether we are inside a character class `[...]`.
  interface GroupFrame {
    hasQuantifier: boolean;
    hasAlternation: boolean;
    hasWildcardOrRepeat: boolean;
  }
  const stack: GroupFrame[] = [];
  let inCharClass = false;

  const isQuantifierStart = (ch: string): boolean => ch === '+' || ch === '*' || ch === '{';

  const skipQuantifier = (idx: number): { end: number; unbounded: boolean } => {
    const ch = pattern[idx];
    if (ch === '+' || ch === '*') {
      const next = pattern[idx + 1];
      return { end: next === '?' ? idx + 1 : idx, unbounded: true };
    }
    if (ch === '{') {
      const close = pattern.indexOf('}', idx + 1);
      if (close > idx + 1) {
        const inner = pattern.slice(idx + 1, close);
        if (/^\d+(?:,\d*)?$/.test(inner)) {
          const comma = inner.indexOf(',');
          const hi = comma >= 0 ? inner.slice(comma + 1) : inner;
          const num = hi === '' ? Infinity : Number(hi);
          const next = pattern[close + 1];
          return {
            end: next === '?' ? close + 1 : close,
            unbounded: num > 1,
          };
        }
      }
    }
    return { end: idx, unbounded: false };
  };

  for (let i = 0; i < pattern.length; i++) {
    const ch = pattern[i];
    if (ch === '\\') {
      i++;
      // Backreferences inside quantified patterns can also cause exponential backtracking
      if (i < pattern.length && /[1-9]/.test(pattern[i]) && stack.length > 0) {
        stack[stack.length - 1].hasWildcardOrRepeat = true;
      }
      continue;
    }
    if (inCharClass) {
      if (ch === ']') inCharClass = false;
      continue;
    }
    if (ch === '[') {
      inCharClass = true;
      continue;
    }
    if (ch === '(') {
      stack.push({ hasQuantifier: false, hasAlternation: false, hasWildcardOrRepeat: false });
      continue;
    }
    if (ch === ')') {
      const frame = stack.pop();
      if (!frame) continue;
      const nextCh = pattern[i + 1];
      if (nextCh && isQuantifierStart(nextCh)) {
        const q = skipQuantifier(i + 1);
        if (q.unbounded) {
          if (frame.hasQuantifier || frame.hasWildcardOrRepeat) {
            return 'Nested quantifiers are blocked to prevent regex backtracking stalls';
          }
          if (frame.hasAlternation) {
            return 'Quantified alternation groups are blocked to prevent regex backtracking stalls';
          }
        }
        i = q.end;
        if (stack.length > 0 && q.unbounded) {
          stack[stack.length - 1].hasQuantifier = true;
          stack[stack.length - 1].hasWildcardOrRepeat = true;
        }
      } else if (stack.length > 0) {
        if (frame.hasQuantifier) stack[stack.length - 1].hasQuantifier = true;
        if (frame.hasWildcardOrRepeat) stack[stack.length - 1].hasWildcardOrRepeat = true;
      }
      continue;
    }
    if (ch === '|' && stack.length > 0) {
      stack[stack.length - 1].hasAlternation = true;
      continue;
    }
    if (isQuantifierStart(ch)) {
      const q = skipQuantifier(i);
      if (q.unbounded && stack.length > 0) {
        stack[stack.length - 1].hasQuantifier = true;
        stack[stack.length - 1].hasWildcardOrRepeat = true;
      }
      const after = pattern[q.end + 1];
      if (after === '+' || after === '*' || after === '{') {
        return 'Consecutive quantifiers are blocked to prevent regex backtracking stalls';
      }
      i = q.end;
    }
  }

  return null;
}

export function compileSafeRegex(
  pattern: string,
  flags = 'g',
  maxLen = DEFAULT_MAX_REGEX_LEN,
): RegExp | null {
  const trimmed = pattern.trim();
  if (!trimmed) return null;
  if (isPotentiallyUnsafeRegex(trimmed, maxLen) !== null) return null;
  try {
    return new RegExp(trimmed, flags);
  } catch {
    return null;
  }
}

/**
 * Guaranteed O(N * M) worst-case (typically O(N + M)) case-insensitive glob matcher.
 * Supports:
 * - `**` matching any sequence of characters (including `/`)
 * - `*` matching any sequence of non-`/` characters
 * - `?` matching any single non-`/` character
 * Zero RegExp compilation and completely immune to ReDoS.
 */
export function matchGlobLinear(patternRaw: string, textRaw: string): boolean {
  const pat = patternRaw.trim().replace(/\\/g, '/').toLowerCase();
  const txt = textRaw.replace(/\\/g, '/').toLowerCase();
  const m = pat.length;
  const n = txt.length;
  if (m === 0) return n === 0;

  // Tokenize pattern into literal chars, `?`, `*`, and `**` (collapsing adjacent `**` / `*`).
  const tokens: number[] = [];
  // Special token codes: -1 = '?', -2 = '*', -3 = '**'
  for (let i = 0; i < m; i++) {
    const ch = pat.charCodeAt(i);
    if (ch === 42 /* '*' */) {
      if (i + 1 < m && pat.charCodeAt(i + 1) === 42) {
        while (i + 1 < m && pat.charCodeAt(i + 1) === 42) i++;
        if (tokens[tokens.length - 1] !== -3) tokens.push(-3);
      } else if (tokens[tokens.length - 1] !== -2 && tokens[tokens.length - 1] !== -3) {
        tokens.push(-2);
      }
    } else if (ch === 63 /* '?' */) {
      tokens.push(-1);
    } else {
      tokens.push(ch);
    }
  }

  const tLen = tokens.length;
  // Rolling DP row over text positions [0..n]
  let prev = new Uint8Array(n + 1);
  let curr = new Uint8Array(n + 1);
  prev[0] = 1;

  for (let ti = 0; ti < tLen; ti++) {
    const tok = tokens[ti];
    curr.fill(0);
    if (tok === -3) {
      // '**': matches 0 or more of any char (including '/')
      let seen = 0;
      for (let j = 0; j <= n; j++) {
        if (prev[j]) seen = 1;
        curr[j] = seen;
      }
    } else if (tok === -2) {
      // '*': matches 0 or more non-'/' chars
      let active = 0;
      for (let j = 0; j <= n; j++) {
        if (prev[j]) active = 1;
        curr[j] = active;
        if (j < n && txt.charCodeAt(j) === 47 /* '/' */) {
          active = 0;
        }
      }
    } else if (tok === -1) {
      // '?': matches single non-'/' char
      for (let j = 0; j < n; j++) {
        if (prev[j] && txt.charCodeAt(j) !== 47) {
          curr[j + 1] = 1;
        }
      }
    } else {
      for (let j = 0; j < n; j++) {
        if (prev[j] && txt.charCodeAt(j) === tok) {
          curr[j + 1] = 1;
        }
      }
    }
    const tmp = prev;
    prev = curr;
    curr = tmp;
  }

  return prev[n] === 1;
}
