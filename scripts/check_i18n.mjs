#!/usr/bin/env node
/**
 * ClearDiff 17-Locale i18n, Source tr()/t() Coverage, CJK Leak Guard & NSIS Installer Parity Validator.
 * Zero external dependencies (Node.js >= 20), runs identically on Linux / macOS / Windows CI.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');
const UI_SRC_DIR = path.join(ROOT, 'ui', 'src');
const LOCALES_DIR = path.join(UI_SRC_DIR, 'i18n', 'locales');
const TAURI_CONF = path.join(ROOT, 'src-tauri', 'tauri.conf.json');

const CANONICAL_LOCALES = [
  'en', 'zh-CN', 'zh-TW', 'de', 'ja', 'hi', 'fr', 'ru',
  'it', 'pt', 'ko', 'es', 'tr', 'id', 'nl', 'ar', 'vi',
];

const CJK_ALLOWED_LOCALES = new Set(['zh-CN', 'zh-TW', 'ja']);
const CJK_RE = /[\u4e00-\u9fff]/;
const PLACEHOLDER_RE = /\{\{[a-zA-Z0-9_.]+\}\}|\{[a-zA-Z0-9_.]+\}/g;

const REQUIRED_NSIS_LANGS = [
  'English', 'SimpChinese', 'TradChinese', 'German', 'Japanese', 'Hindi',
  'French', 'Russian', 'Italian', 'PortugueseBR', 'Portuguese', 'Korean',
  'Spanish', 'Turkish', 'Indonesian', 'Dutch', 'Arabic', 'Vietnamese',
];

function flatten(obj, prefix = '') {
  const out = {};
  if (obj && typeof obj === 'object' && !Array.isArray(obj)) {
    for (const [k, v] of Object.entries(obj)) {
      const key = prefix ? `${prefix}.${k}` : k;
      Object.assign(out, flatten(v, key));
    }
  } else if (Array.isArray(obj)) {
    out[`${prefix}.__len__`] = obj.length;
    obj.forEach((v, i) => Object.assign(out, flatten(v, `${prefix}[${i}]`)));
  } else {
    out[prefix] = obj;
  }
  return out;
}

function extractPlaceholders(val) {
  if (typeof val !== 'string') return [];
  return (val.match(PLACEHOLDER_RE) || []).sort();
}

function walkSourceFiles(dir, out = []) {
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, ent.name);
    if (ent.isDirectory()) {
      walkSourceFiles(full, out);
    } else if (/\.(vue|ts)$/.test(ent.name)) {
      out.push(full);
    }
  }
  return out;
}

/**
 * Strip comments while preserving exact line count so reported line numbers stay accurate.
 */
function stripCommentsPreservingLines(src) {
  let out = '';
  let i = 0;
  const len = src.length;
  while (i < len) {
    const ch = src[i];
    if (ch === "'" || ch === '"') {
      const q = ch;
      out += ch;
      i++;
      while (i < len) {
        if (src[i] === '\\' && i + 1 < len) {
          out += src[i] + src[i + 1];
          i += 2;
          continue;
        }
        out += src[i];
        if (src[i] === q) {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === '`') {
      out += ch;
      i++;
      while (i < len) {
        if (src[i] === '\\' && i + 1 < len) {
          out += src[i] + src[i + 1];
          i += 2;
          continue;
        }
        if (src[i] === '$' && src[i + 1] === '{') {
          out += '${';
          i += 2;
          let depth = 1;
          while (i < len && depth > 0) {
            const c2 = src[i];
            if (c2 === "'" || c2 === '"') {
              const q2 = c2;
              out += c2;
              i++;
              while (i < len) {
                if (src[i] === '\\' && i + 1 < len) {
                  out += src[i] + src[i + 1];
                  i += 2;
                  continue;
                }
                out += src[i];
                if (src[i] === q2) {
                  i++;
                  break;
                }
                i++;
              }
              continue;
            }
            if (c2 === '`') {
              out += c2;
              i++;
              while (i < len) {
                if (src[i] === '\\' && i + 1 < len) {
                  out += src[i] + src[i + 1];
                  i += 2;
                  continue;
                }
                out += src[i];
                if (src[i] === '`') {
                  i++;
                  break;
                }
                i++;
              }
              continue;
            }
            if (c2 === '{') depth++;
            else if (c2 === '}') depth--;
            out += c2;
            i++;
          }
          continue;
        }
        out += src[i];
        if (src[i] === '`') {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === '/' && src[i + 1] === '/') {
      while (i < len && src[i] !== '\n') {
        out += ' ';
        i++;
      }
      continue;
    }
    if (ch === '/' && src[i + 1] === '*') {
      out += '  ';
      i += 2;
      while (i < len && !(src[i] === '*' && src[i + 1] === '/')) {
        out += src[i] === '\n' ? '\n' : ' ';
        i++;
      }
      if (i < len) {
        out += '  ';
        i += 2;
      }
      continue;
    }
    if (src.startsWith('<!--', i)) {
      out += '    ';
      i += 4;
      while (i < len && !src.startsWith('-->', i)) {
        out += src[i] === '\n' ? '\n' : ' ';
        i++;
      }
      if (i < len) {
        out += '   ';
        i += 3;
      }
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

function parseCallArgs(src, openParenIdx) {
  let i = openParenIdx + 1;
  const len = src.length;
  const args = [];
  let argStart = i;
  let depth = 0;

  while (i < len) {
    const ch = src[i];
    if (ch === "'" || ch === '"') {
      const q = ch;
      i++;
      while (i < len) {
        if (src[i] === '\\') {
          i += 2;
          continue;
        }
        if (src[i] === q) {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === '`') {
      i++;
      while (i < len) {
        if (src[i] === '\\') {
          i += 2;
          continue;
        }
        if (src[i] === '$' && src[i + 1] === '{') {
          i += 2;
          let bDepth = 1;
          while (i < len && bDepth > 0) {
            const c2 = src[i];
            if (c2 === "'" || c2 === '"') {
              const q2 = c2;
              i++;
              while (i < len) {
                if (src[i] === '\\') {
                  i += 2;
                  continue;
                }
                if (src[i] === q2) {
                  i++;
                  break;
                }
                i++;
              }
              continue;
            }
            if (c2 === '`') {
              i++;
              while (i < len) {
                if (src[i] === '\\') {
                  i += 2;
                  continue;
                }
                if (src[i] === '`') {
                  i++;
                  break;
                }
                i++;
              }
              continue;
            }
            if (c2 === '{') bDepth++;
            else if (c2 === '}') bDepth--;
            i++;
          }
          continue;
        }
        if (src[i] === '`') {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === '(' || ch === '[' || ch === '{') {
      depth++;
      i++;
      continue;
    }
    if (ch === ')' || ch === ']' || ch === '}') {
      if (depth === 0 && ch === ')') {
        const last = src.slice(argStart, i).trim();
        if (last.length > 0 || args.length > 0) {
          if (last.length > 0) args.push(last);
        }
        return { args, endIdx: i };
      }
      depth--;
      i++;
      continue;
    }
    if (ch === ',' && depth === 0) {
      args.push(src.slice(argStart, i).trim());
      argStart = i + 1;
      i++;
      continue;
    }
    i++;
  }
  return null;
}

function decodeStaticQuotedString(expr) {
  const trimmed = expr.trim();
  if (/^'([^'\\]|\\.)*'$/.test(trimmed) || /^"([^"\\]|\\.)*"$/.test(trimmed)) {
    try {
      return Function(`"use strict"; return (${trimmed});`)();
    } catch {
      return null;
    }
  }
  return null;
}

function scanUiSources(enFlat, zhFlat, errors) {
  const enKeySet = new Set(Object.keys(enFlat));
  const zhKeySet = new Set(Object.keys(zhFlat));
  const enValuesExact = new Set(Object.values(enFlat).filter((v) => typeof v === 'string'));
  const enValuesTrimmed = new Set([...enValuesExact].map((v) => v.trim()));

  const files = walkSourceFiles(UI_SRC_DIR);
  let staticTrCount = 0;
  let tCallCount = 0;
  let templateTrErrors = 0;
  let unmappedTrErrors = 0;
  let missingTKeyErrors = 0;

  for (const file of files) {
    const rel = path.relative(ROOT, file).replace(/\\/g, '/');
    if (rel === 'ui/src/i18n/index.ts' || rel === 'ui/src/i18n/zhHant.ts') continue;

    const raw = fs.readFileSync(file, 'utf8');
    const src = stripCommentsPreservingLines(raw);

    const importsTrFromI18n = /import\s*\{[^}]*\btr\b[^}]*\}\s*from\s*['"][^'"]*i18n['"]/.test(src);
    const hasLocalOneArgTr = /\bfunction\s+tr\s*\(\s*key\s*:\s*string\s*\)/.test(src);

    // 1. Scan tr(...) calls
    const trRe = /(?<![A-Za-z0-9_$.])tr\s*\(/g;
    let m;
    while ((m = trRe.exec(src)) !== null) {
      const before = src.slice(Math.max(0, m.index - 24), m.index);
      if (/\bfunction\s+$/.test(before)) continue;
      const openIdx = src.indexOf('(', m.index);
      const parsed = parseCallArgs(src, openIdx);
      if (!parsed) continue;
      const line = src.slice(0, m.index).split('\n').length;

      if (hasLocalOneArgTr && !importsTrFromI18n) {
        // Local 1-arg wrapper tr(key) -> verify static key exists in en.json & zh-CN.json
        const key = decodeStaticQuotedString(parsed.args[0] || '');
        if (key !== null) {
          tCallCount++;
          if (!enKeySet.has(key) || !zhKeySet.has(key)) {
            missingTKeyErrors++;
            errors.push(`[source] Missing key in local tr('${key}') at ${rel}:${line}`);
          }
        }
        continue;
      }

      const [arg0 = '', arg1 = ''] = parsed.args;
      if (arg0.includes('`') || arg1.includes('`')) {
        templateTrErrors++;
        errors.push(`[source] Forbidden template-literal tr() at ${rel}:${line} — migrate to parameterized t('key', { ... })`);
        continue;
      }

      const zhVal = decodeStaticQuotedString(arg0);
      const enVal = decodeStaticQuotedString(arg1);
      if (zhVal === null || enVal === null) {
        unmappedTrErrors++;
        errors.push(`[source] Dynamic non-literal tr() at ${rel}:${line} — migrate to t('key', ...)`);
        continue;
      }

      staticTrCount++;
      if (!enValuesExact.has(enVal) && !enValuesTrimmed.has(enVal.trim())) {
        unmappedTrErrors++;
        errors.push(`[source] Unmapped tr() at ${rel}:${line}: EN=${JSON.stringify(enVal)} not found in en.json`);
      }
    }

    // 2. Scan t('key', ...) calls (skipping arrow params like .map((t) => ...))
    const tRe = /(?<![A-Za-z0-9_$.])t\s*\(/g;
    while ((m = tRe.exec(src)) !== null) {
      const before = src.slice(Math.max(0, m.index - 24), m.index);
      if (/\bfunction\s+$/.test(before) || /\bimport\s+/.test(before)) continue;
      const openIdx = src.indexOf('(', m.index);
      const parsed = parseCallArgs(src, openIdx);
      if (!parsed || parsed.args.length === 0) continue;
      const key = decodeStaticQuotedString(parsed.args[0]);
      if (key === null) continue;
      const line = src.slice(0, m.index).split('\n').length;
      tCallCount++;
      if (!enKeySet.has(key)) {
        missingTKeyErrors++;
        errors.push(`[source] Missing key in t('${key}') at ${rel}:${line} (not in en.json)`);
      } else if (!zhKeySet.has(key)) {
        missingTKeyErrors++;
        errors.push(`[source] Missing key in t('${key}') at ${rel}:${line} (not in zh-CN.json)`);
      }
    }
  }

  return { staticTrCount, tCallCount, templateTrErrors, unmappedTrErrors, missingTKeyErrors };
}

function main() {
  const errors = [];

  const data = {};
  for (const loc of CANONICAL_LOCALES) {
    const filePath = path.join(LOCALES_DIR, `${loc}.json`);
    if (!fs.existsSync(filePath)) {
      errors.push(`Missing locale file: ${path.relative(ROOT, filePath)}`);
      continue;
    }
    try {
      data[loc] = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    } catch (err) {
      errors.push(`Invalid JSON in ${loc}.json: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  let enFlat = {};
  let zhFlat = {};
  if (data.en) {
    enFlat = flatten(data.en);
    zhFlat = data['zh-CN'] ? flatten(data['zh-CN']) : {};
    const enKeys = Object.keys(enFlat);
    const enKeySet = new Set(enKeys);

    for (const loc of CANONICAL_LOCALES) {
      if (!data[loc]) continue;
      const flat = flatten(data[loc]);
      const keys = Object.keys(flat);
      const keySet = new Set(keys);

      const missing = enKeys.filter((k) => !keySet.has(k));
      const extra = keys.filter((k) => !enKeySet.has(k));
      if (missing.length) {
        errors.push(`[${loc}] Missing ${missing.length} keys (first 10): ${missing.slice(0, 10).join(', ')}`);
      }
      if (extra.length) {
        errors.push(`[${loc}] Extra ${extra.length} keys (first 10): ${extra.slice(0, 10).join(', ')}`);
      }

      for (const k of enKeys) {
        if (!keySet.has(k)) continue;
        const enV = enFlat[k];
        const v = flat[k];
        if (k.endsWith('.__len__')) {
          if (enV !== v) errors.push(`[${loc}] Array length mismatch at ${k}: expected ${enV}, got ${v}`);
          continue;
        }
        if (typeof enV === 'string') {
          if (typeof v !== 'string' || !v.trim()) {
            errors.push(`[${loc}] Empty or non-string value at ${k}`);
            continue;
          }
          const enPh = extractPlaceholders(enV);
          const locPh = extractPlaceholders(v);
          if (JSON.stringify(enPh) !== JSON.stringify(locPh)) {
            errors.push(`[${loc}] Placeholder mismatch at ${k}: expected ${JSON.stringify(enPh)}, got ${JSON.stringify(locPh)}`);
          }
          if (!CJK_ALLOWED_LOCALES.has(loc) && CJK_RE.test(v)) {
            errors.push(`[${loc}] Raw CJK characters leaked at ${k}: ${v.slice(0, 80)}`);
          }
        }
      }
    }
  }

  // Scan ui/src/**/*.{vue,ts} for template-literal tr(), unmapped static tr(), and missing t() keys
  const scanStats = data.en && data['zh-CN']
    ? scanUiSources(enFlat, zhFlat, errors)
    : { staticTrCount: 0, tCallCount: 0, templateTrErrors: 0, unmappedTrErrors: 0, missingTKeyErrors: 0 };

  // Validate NSIS 17-locale installer config in src-tauri/tauri.conf.json
  if (!fs.existsSync(TAURI_CONF)) {
    errors.push(`tauri.conf.json not found: ${path.relative(ROOT, TAURI_CONF)}`);
  } else {
    const conf = JSON.parse(fs.readFileSync(TAURI_CONF, 'utf8'));
    const nsis = conf?.bundle?.windows?.nsis || {};
    if (!nsis.displayLanguageSelector) {
      errors.push('tauri.conf.json: nsis.displayLanguageSelector must be true');
    }
    const langs = Array.isArray(nsis.languages) ? nsis.languages : [];
    if (!langs.length || langs[0] !== 'English') {
      errors.push('tauri.conf.json: nsis.languages must start with English as fallback');
    }
    const missingLangs = REQUIRED_NSIS_LANGS.filter((l) => !langs.includes(l));
    if (missingLangs.length) {
      errors.push(`tauri.conf.json: missing NSIS languages: ${missingLangs.join(', ')}`);
    }
    const custom = nsis.customLanguageFiles || {};
    for (const req of ['Hindi', 'Indonesian']) {
      const rel = custom[req];
      if (!rel) {
        errors.push(`tauri.conf.json: missing customLanguageFiles.${req}`);
      } else {
        const target = path.resolve(path.dirname(TAURI_CONF), rel);
        if (!fs.existsSync(target)) {
          errors.push(`tauri.conf.json: customLanguageFiles.${req} target not found: ${rel}`);
        }
      }
    }
    if (!nsis.installerHooks) {
      errors.push('tauri.conf.json: missing nsis.installerHooks for InstallLocale handoff');
    } else {
      const hookPath = path.resolve(path.dirname(TAURI_CONF), nsis.installerHooks);
      if (!fs.existsSync(hookPath)) {
        errors.push(`tauri.conf.json: installerHooks target not found: ${nsis.installerHooks}`);
      } else if (!fs.readFileSync(hookPath, 'utf8').includes('InstallLocale')) {
        errors.push('tauri.conf.json: installerHooks does not write InstallLocale registry value');
      }
    }
  }

  if (errors.length) {
    console.error(`FAIL (${errors.length} i18n issues):`);
    for (const e of errors.slice(0, 60)) console.error(`  - ${e}`);
    if (errors.length > 60) {
      console.error(`  ... and ${errors.length - 60} more issue(s)`);
    }
    process.exit(1);
  }

  const keyCount = Object.keys(enFlat).filter((k) => !k.endsWith('.__len__')).length;
  console.log(
    `OK: 17/17 locales validated (${keyCount} keys each, 100% key & placeholder parity, 0 CJK leaks) + source scan (${scanStats.staticTrCount} static tr() 100% mapped, 0 template-literal tr(), ${scanStats.tCallCount} t() calls verified) + NSIS 17-lang verified`,
  );
}

main();
