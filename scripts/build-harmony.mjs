import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const rootDir = path.resolve(__dirname, '..');
const srcDist = path.join(rootDir, 'ui', 'dist');
const dstRawWeb = path.join(rootDir, 'harmony-pc', 'entry', 'src', 'main', 'resources', 'rawfile', 'web');

if (!fs.existsSync(srcDist)) {
  console.error(`[build-harmony] UI dist not found at ${srcDist}. Run 'npm run build' in ui/ first.`);
  process.exit(1);
}

fs.rmSync(dstRawWeb, { recursive: true, force: true });
fs.mkdirSync(dstRawWeb, { recursive: true });

function copyRecursive(src, dst) {
  for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
    const srcPath = path.join(src, entry.name);
    const dstPath = path.join(dst, entry.name);
    if (entry.isDirectory()) {
      fs.mkdirSync(dstPath, { recursive: true });
      copyRecursive(srcPath, dstPath);
    } else {
      fs.copyFileSync(srcPath, dstPath);
    }
  }
}

copyRecursive(srcDist, dstRawWeb);
console.log(`[build-harmony] Synced ${srcDist} -> ${dstRawWeb}`);
