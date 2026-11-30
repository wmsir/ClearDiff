import { common, Want } from '@kit.AbilityKit';
import { fileIo as fs, picker } from '@kit.CoreFileKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { util } from '@kit.ArkTS';
import { window } from '@kit.ArkUI';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffBridge';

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
  readonly appVersion: string = '1.0.0';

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

  async readFileBase64(uriOrPath: string): Promise<string> {
    if (!uriOrPath) return '';
    try {
      const file = fs.openSync(uriOrPath, fs.OpenMode.READ_ONLY);
      try {
        const stat = fs.statSync(file.fd);
        const len = Math.min(stat.size, 32 * 1024 * 1024);
        const buf = new ArrayBuffer(len);
        const readLen = fs.readSync(file.fd, buf);
        const helper = new util.Base64Helper();
        return helper.encodeToStringSync(new Uint8Array(buf, 0, readLen));
      } finally {
        fs.closeSync(file);
      }
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'readFileBase64 failed: %{public}s', String(err));
      return '';
    }
  }

  async writeFileBase64(uriOrPath: string, contentBase64: string): Promise<boolean> {
    if (!uriOrPath) return false;
    try {
      const helper = new util.Base64Helper();
      const bytes = helper.decodeSync(contentBase64);
      const payload: ArrayBuffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
      const file = fs.openSync(uriOrPath, fs.OpenMode.CREATE | fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC);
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

  private walkDir(rootDir: string, curRel: string, out: DirScanEntry[], depth: number): void {
    if (depth > 16 || out.length > 20000) return;
    const target = curRel ? `${rootDir}/${curRel}` : rootDir;
    let names: string[];
    try {
      names = fs.listFileSync(target);
    } catch {
      return;
    }
    for (const name of names) {
      if (name === '.git' || name === '.DS_Store') continue;
      const relPath = curRel ? `${curRel}/${name}` : name;
      const fullPath = `${rootDir}/${relPath}`;
      try {
        const st = fs.statSync(fullPath);
        const isDir = st.isDirectory();
        out.push({
          relPath,
          fullPath,
          size: isDir ? 0 : st.size,
          modifiedMs: st.mtime * 1000,
          isDir
        });
        if (isDir) {
          this.walkDir(rootDir, relPath, out, depth + 1);
        }
      } catch {
        // skip inaccessible entry
      }
    }
  }

  async listDirectoryJson(dirPath: string): Promise<string> {
    const out: DirScanEntry[] = [];
    if (dirPath) {
      const clean = dirPath.endsWith('/') ? dirPath.slice(0, -1) : dirPath;
      this.walkDir(clean, '', out, 0);
    }
    return JSON.stringify(out);
  }

  async copyFile(srcPath: string, dstPath: string): Promise<boolean> {
    try {
      fs.copyFileSync(srcPath, dstPath);
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'copyFile failed: %{public}s', String(err));
      return false;
    }
  }

  async deletePath(targetPath: string): Promise<boolean> {
    try {
      const st = fs.statSync(targetPath);
      if (st.isDirectory()) {
        fs.rmdirSync(targetPath);
      } else {
        fs.unlinkSync(targetPath);
      }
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
