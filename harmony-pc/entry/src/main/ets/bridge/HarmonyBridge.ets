import { common, Want } from '@kit.AbilityKit';
import { pasteboard } from '@kit.BasicServicesKit';
import { fileIo as fs, fileUri, picker } from '@kit.CoreFileKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { util } from '@kit.ArkTS';
import { window } from '@kit.ArkUI';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffBridge';
const MAX_BRIDGE_READ_BYTES = 64 * 1024 * 1024;

interface DirScanEntry {
  relPath: string;
  fullPath: string;
  size: number;
  modifiedMs: number;
  isDir: boolean;
}

export class HarmonyRuntimeHolder {
  private static abilityContext: common.UIAbilityContext | null = null;
  private static mainWindow: window.Window | null = null;

  static setContext(ctx: common.UIAbilityContext): void {
    HarmonyRuntimeHolder.abilityContext = ctx;
  }

  static getContext(): common.UIAbilityContext | null {
    return HarmonyRuntimeHolder.abilityContext;
  }

  static setMainWindow(win: window.Window): void {
    HarmonyRuntimeHolder.mainWindow = win;
  }

  static getMainWindow(): window.Window | null {
    return HarmonyRuntimeHolder.mainWindow;
  }
}

/**
 * 注入到 ArkWeb 的 `window.__CLEARDIFF_HARMONY__` 鸿蒙 PC 原生文件/目录桥接对象
 */
export class HarmonyBridge {
  readonly platform: string = 'harmonyos-pc';
  readonly appVersion: string = '1.0.5';

  getPlatform(): string {
    return 'harmonyos-pc';
  }

  getAppVersion(): string {
    return this.appVersion;
  }

  private getDataDir(): string | null {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) return null;
    const dataDir = `${ctx.filesDir}/ClearDiff-data`;
    try {
      if (!fs.accessSync(dataDir)) {
        fs.mkdirSync(dataDir);
      }
    } catch {
      try {
        fs.mkdirSync(dataDir);
      } catch {
        return null;
      }
    }
    return dataDir;
  }

  readStorage(): string {
    const dataDir = this.getDataDir();
    if (!dataDir) return '';
    const filePath = `${dataDir}/sessions.json`;
    try {
      if (!fs.accessSync(filePath)) return '';
      return fs.readTextSync(filePath);
    } catch {
      return '';
    }
  }

  writeStorage(json: string): boolean {
    const dataDir = this.getDataDir();
    if (!dataDir) return false;
    const filePath = `${dataDir}/sessions.json`;
    const tmpPath = `${filePath}.tmp`;
    try {
      const file = fs.openSync(tmpPath, fs.OpenMode.CREATE | fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
      try {
        fs.writeSync(file.fd, json);
      } finally {
        fs.closeSync(file);
      }
      fs.renameSync(tmpPath, filePath);
      return true;
    } catch {
      return false;
    }
  }

  async pickFile(_title: string): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) return '';
    try {
      const opts = new picker.DocumentSelectOptions();
      opts.maxSelectNumber = 1;
      const docPicker = new picker.DocumentViewPicker(ctx);
      const uris = await docPicker.select(opts);
      return uris && uris.length > 0 ? uris[0] : '';
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'pickFile failed: %{public}s', String(err));
      return '';
    }
  }

  async pickFolder(_title: string): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) return '';
    try {
      const opts = new picker.DocumentSelectOptions();
      opts.selectMode = picker.DocumentSelectMode.FOLDER;
      opts.maxSelectNumber = 1;
      const docPicker = new picker.DocumentViewPicker(ctx);
      const uris = await docPicker.select(opts);
      return uris && uris.length > 0 ? uris[0] : '';
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'pickFolder failed: %{public}s', String(err));
      return '';
    }
  }

  private toFsPath(uriOrPath: string): string {
    const raw = typeof uriOrPath === 'string' ? uriOrPath.trim() : '';
    if (!raw) return '';
    if (raw.startsWith('file://')) {
      try {
        return new fileUri.FileUri(raw).path;
      } catch {
        const stripped = raw.replace(/^file:\/\/[^/]*/, '');
        try {
          return decodeURIComponent(stripped);
        } catch {
          return stripped;
        }
      }
    }
    return raw;
  }

  private ensureDirRecursive(dirPath: string): void {
    if (!dirPath) return;
    try {
      if (fs.accessSync(dirPath)) return;
    } catch {
      // continue to create
    }
    try {
      fs.mkdirSync(dirPath, true);
      return;
    } catch {
      // fallback segment-by-segment creation
    }
    const parts = dirPath.split('/').filter((s) => s.length > 0);
    let cur = dirPath.startsWith('/') ? '' : '.';
    for (const part of parts) {
      cur = `${cur}/${part}`;
      try {
        if (!fs.accessSync(cur)) {
          fs.mkdirSync(cur);
        }
      } catch {
        try {
          fs.mkdirSync(cur);
        } catch {
          // ignore already-existing or intermediate permission errors
        }
      }
    }
  }

  private ensureParentDir(filePath: string): void {
    const idx = filePath.lastIndexOf('/');
    if (idx > 0) {
      this.ensureDirRecursive(filePath.slice(0, idx));
    }
  }

  private openWithFallback(uriOrPath: string, mode: number): fs.File {
    try {
      return fs.openSync(uriOrPath, mode);
    } catch (firstErr) {
      const posix = this.toFsPath(uriOrPath);
      if (posix && posix !== uriOrPath) {
        return fs.openSync(posix, mode);
      }
      throw firstErr;
    }
  }

  async readFileBase64(uriOrPath: string): Promise<string> {
    if (!uriOrPath) {
      throw new Error('Path is empty');
    }
    const file = this.openWithFallback(uriOrPath, fs.OpenMode.READ_ONLY);
    try {
      const stat = fs.statSync(file.fd);
      if (stat.size > MAX_BRIDGE_READ_BYTES) {
        throw new Error(`File exceeds HarmonyOS bridge limit (${MAX_BRIDGE_READ_BYTES} bytes)`);
      }
      if (stat.size === 0) {
        return '';
      }
      const out = new Uint8Array(stat.size);
      let offset = 0;
      const chunkSize = Math.min(stat.size, 1024 * 1024);
      const chunkBuf = new ArrayBuffer(chunkSize);
      while (offset < stat.size) {
        const readLen = fs.readSync(file.fd, chunkBuf, { offset, length: Math.min(chunkSize, stat.size - offset) });
        if (readLen <= 0) break;
        out.set(new Uint8Array(chunkBuf, 0, readLen), offset);
        offset += readLen;
      }
      const helper = new util.Base64Helper();
      return helper.encodeToStringSync(out.subarray(0, offset));
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'readFileBase64 failed: %{public}s', String(err));
      throw new Error(`readFileBase64 failed: ${String(err)}`);
    } finally {
      fs.closeSync(file);
    }
  }

  async writeFileBase64(uriOrPath: string, contentBase64: string): Promise<boolean> {
    if (!uriOrPath) return false;
    try {
      const helper = new util.Base64Helper();
      const bytes = helper.decodeSync(contentBase64);
      const payload: ArrayBuffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
      const posix = this.toFsPath(uriOrPath);
      if (!uriOrPath.startsWith('file://') && posix) {
        this.ensureParentDir(posix);
      }
      const file = this.openWithFallback(uriOrPath, fs.OpenMode.CREATE | fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC);
      try {
        fs.writeSync(file.fd, payload);
      } finally {
        fs.closeSync(file);
      }
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'writeFileBase64 failed: %{public}s', String(err));
      return false;
    }
  }

  private walkDir(
    rootDir: string,
    curRel: string,
    out: DirScanEntry[],
    depth: number,
    visited: Set<string>,
  ): void {
    if (depth > 32 || out.length > 50000) return;
    const target = curRel ? `${rootDir}/${curRel}` : rootDir;
    if (visited.has(target)) return;
    visited.add(target);
    let names: string[];
    try {
      names = fs.listFileSync(target);
    } catch {
      return;
    }
    for (const name of names) {
      if (out.length > 50000) break;
      const relPath = curRel ? `${curRel}/${name}` : name;
      const fullPath = `${rootDir}/${relPath}`;
      try {
        const st = fs.lstatSync(fullPath);
        if (st.isSymbolicLink()) {
          continue;
        }
        const isDir = st.isDirectory();
        out.push({
          relPath,
          fullPath,
          size: isDir ? 0 : st.size,
          modifiedMs: st.mtime * 1000,
          isDir
        });
        if (isDir) {
          this.walkDir(rootDir, relPath, out, depth + 1, visited);
        }
      } catch {
        // skip inaccessible entry
      }
    }
  }

  async listDirectoryJson(dirPath: string): Promise<string> {
    const out: DirScanEntry[] = [];
    const posix = this.toFsPath(dirPath);
    if (posix) {
      const clean = posix.length > 1 && posix.endsWith('/') ? posix.slice(0, -1) : posix;
      const visited = new Set<string>();
      this.walkDir(clean, '', out, 0, visited);
    }
    return JSON.stringify(out);
  }

  private copyRecursiveSync(src: string, dst: string, depth: number): void {
    if (depth > 32) return;
    const st = fs.lstatSync(src);
    if (st.isSymbolicLink()) return;
    if (st.isDirectory()) {
      this.ensureDirRecursive(dst);
      const names = fs.listFileSync(src);
      for (const name of names) {
        this.copyRecursiveSync(`${src}/${name}`, `${dst}/${name}`, depth + 1);
      }
    } else {
      this.ensureParentDir(dst);
      fs.copyFileSync(src, dst);
    }
  }

  async copyFile(srcPath: string, dstPath: string): Promise<boolean> {
    try {
      const src = this.toFsPath(srcPath);
      const dst = this.toFsPath(dstPath);
      if (!src || !dst) return false;
      this.copyRecursiveSync(src, dst, 0);
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'copyFile failed: %{public}s', String(err));
      return false;
    }
  }

  private deleteRecursiveSync(target: string, depth: number): void {
    if (depth > 32) return;
    const st = fs.lstatSync(target);
    if (st.isDirectory() && !st.isSymbolicLink()) {
      const names = fs.listFileSync(target);
      for (const name of names) {
        this.deleteRecursiveSync(`${target}/${name}`, depth + 1);
      }
      fs.rmdirSync(target);
    } else {
      fs.unlinkSync(target);
    }
  }

  async deletePath(targetPath: string): Promise<boolean> {
    try {
      const target = this.toFsPath(targetPath);
      if (!target) return false;
      this.deleteRecursiveSync(target, 0);
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'deletePath failed: %{public}s', String(err));
      return false;
    }
  }

  async saveFile(filename: string, contentBase64: string, _mimeType: string): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) return '';
    try {
      const cleanName = (filename || 'cleardiff-report.html')
        .replace(/[\\/:*?"<>|\u0000-\u001f\u007f]/g, '_')
        .slice(0, 120);
      const saveOpts = new picker.DocumentSaveOptions();
      saveOpts.newFileNames = [cleanName];
      const docPicker = new picker.DocumentViewPicker(ctx);
      const uris = await docPicker.save(saveOpts);
      if (!uris || uris.length === 0) return '';
      const targetUri = uris[0];
      const helper = new util.Base64Helper();
      const bytes = helper.decodeSync(contentBase64);
      const payload: ArrayBuffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
      const file = fs.openSync(targetUri, fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC);
      try {
        fs.writeSync(file.fd, payload);
      } finally {
        fs.closeSync(file);
      }
      return targetUri;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'saveFile failed: %{public}s', String(err));
      return '';
    }
  }

  async openExternalUrl(url: string): Promise<boolean> {
    const ctx = HarmonyRuntimeHolder.getContext();
    const trimmed = typeof url === 'string' ? url.trim() : '';
    if (!ctx || !/^(?:https?:\/\/|mailto:)\S/i.test(trimmed)) return false;
    try {
      const want: Want = {
        action: 'ohos.want.action.viewData',
        entities: ['entity.system.browsable'],
        uri: trimmed
      };
      await ctx.startAbility(want);
      return true;
    } catch {
      return false;
    }
  }

  async writeClipboardText(text: string): Promise<boolean> {
    try {
      const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, text ?? '');
      const sysPasteboard = pasteboard.getSystemPasteboard();
      await sysPasteboard.setData(data);
      return true;
    } catch (err) {
      hilog.warn(DOMAIN, TAG, 'writeClipboardText failed: %{public}s', String(err));
      return false;
    }
  }

  async windowAction(action: string): Promise<void> {
    const win = HarmonyRuntimeHolder.getMainWindow();
    if (!win) return;
    try {
      if (action === 'minimize') await win.minimize();
      else if (action === 'toggleMaximize') {
        if (win.getWindowStatus() === window.WindowStatusType.MAXIMIZE) await win.recover();
        else await win.maximize();
      } else if (action === 'close') await win.destroyWindow();
    } catch {
      // ignore unsupported window action
    }
  }
}
