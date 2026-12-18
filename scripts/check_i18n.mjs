#!/usr/bin/env node
/**
 * ClearDiff 17-Locale i18n, CJK Leak Guard & NSIS Installer Parity Validator.
 * Zero external dependencies (Node.js >= 20), runs identically on Linux / macOS / Windows CI.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');
const LOCALES_DIR = path.join(ROOT, 'ui', 'src', 'i18n', 'locales');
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

  if (data.en) {
    const enFlat = flatten(data.en);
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
    for (const e of errors) console.error(`  - ${e}`);
    process.exit(1);
  }

  const keyCount = Object.keys(flatten(data.en)).filter((k) => !k.endsWith('.__len__')).length;
  console.log(
    `OK: 17/17 locales validated (${keyCount} keys each, 100% key & placeholder parity, 0 CJK leaks) + NSIS 17-lang verified`,
  );
}

main();
