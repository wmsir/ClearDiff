import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { launchE2eEnvironment } from './browser.mjs';
import { E2E_SCENARIOS, E2E_VIEWPORTS } from './suites.mjs';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const uiDir = path.resolve(__dirname, '..');

async function main() {
  const startedAt = Date.now();
  const env = await launchE2eEnvironment(uiDir);
  const results = [];

  console.log(`ClearDiff Playwright E2E Runner`);
  console.log(`  Browser : ${env.executablePath}`);
  console.log(`  Server  : ${env.baseUrl}`);
  console.log(`  Matrix  : ${E2E_SCENARIOS.length} scenarios x ${E2E_VIEWPORTS.length} viewports\n`);

  try {
    for (const vp of E2E_VIEWPORTS) {
      console.log(`[Viewport ${vp.id} (${vp.label})]`);
      for (const scenario of E2E_SCENARIOS) {
        const t0 = Date.now();
        try {
          await scenario.run({
            browser: env.browser,
            baseUrl: env.baseUrl,
            viewport: { width: vp.width, height: vp.height },
          });
          const elapsedMs = Date.now() - t0;
          results.push({ viewport: vp.label, id: scenario.id, name: scenario.name, ok: true, elapsedMs });
          console.log(`  PASS  ${scenario.id.padEnd(18)} (${elapsedMs}ms) — ${scenario.name}`);
        } catch (err) {
          const elapsedMs = Date.now() - t0;
          const message = err instanceof Error ? err.message : String(err);
          results.push({ viewport: vp.label, id: scenario.id, name: scenario.name, ok: false, elapsedMs, message });
          console.error(`  FAIL  ${scenario.id.padEnd(18)} (${elapsedMs}ms) — ${scenario.name}`);
          console.error(`        ${message.replace(/\n/g, '\n        ')}`);
        }
      }
      console.log('');
    }
  } finally {
    await env.close();
  }

  const total = results.length;
  const passed = results.filter((r) => r.ok).length;
  const failed = total - passed;
  const totalElapsedSec = ((Date.now() - startedAt) / 1000).toFixed(2);

  console.log(`Summary: ${passed}/${total} passed, ${failed} failed in ${totalElapsedSec}s`);
  if (failed > 0) {
    process.exitCode = 1;
  } else {
    process.exitCode = 0;
  }
}

main().catch((err) => {
  console.error(`Fatal E2E runner error: ${err instanceof Error ? err.stack || err.message : String(err)}`);
  process.exit(1);
});
