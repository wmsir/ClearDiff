import { common } from '@kit.AbilityKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { webview } from '@kit.ArkWeb';
import { HarmonyBridge, HarmonyRuntimeHolder } from '../bridge/HarmonyBridge';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffWeb';
const APP_ORIGIN = 'https://app.cleardiff.local';
const APP_ENTRY_URL = `${APP_ORIGIN}/index.html`;
const GITHUB_RELEASES_API = 'https://api.github.com/repos/wmsir/ClearDiff/releases/latest';
const APP_CSP =
  "default-src 'self' https://app.cleardiff.local; script-src 'self' https://app.cleardiff.local; style-src 'self' 'unsafe-inline' https://app.cleardiff.local; img-src 'self' data: blob: https://app.cleardiff.local; font-src 'self' data: https://app.cleardiff.local; connect-src 'self' https://app.cleardiff.local https://api.github.com; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

@Entry
@Component
struct Index {
  private controller: webview.WebviewController = new webview.WebviewController();
  private bridge: HarmonyBridge = new HarmonyBridge();
  private readyTimer: number = -1;
  @State private pageReady: boolean = false;

  aboutToAppear(): void {
    if (!HarmonyRuntimeHolder.getContext()) {
      const hostCtx = this.getUIContext().getHostContext() as common.UIAbilityContext | undefined;
      if (hostCtx) HarmonyRuntimeHolder.setContext(hostCtx);
    }
    webview.WebviewController.setWebDebuggingAccess(false);
    this.readyTimer = setTimeout(() => {
      this.pageReady = true;
    }, 3000);
  }

  aboutToDisappear(): void {
    if (this.readyTimer !== -1) {
      clearTimeout(this.readyTimer);
      this.readyTimer = -1;
    }
  }

  private markPageReady(): void {
    if (this.readyTimer !== -1) {
      clearTimeout(this.readyTimer);
      this.readyTimer = -1;
    }
    this.pageReady = true;
  }

  private isAppOriginUrl(url: string): boolean {
    return (
      url === APP_ORIGIN ||
      url.startsWith(`${APP_ORIGIN}/`) ||
      url.startsWith(`${APP_ORIGIN}?`) ||
      url.startsWith(`${APP_ORIGIN}#`)
    );
  }

  private resolveRawFilePath(requestUrl: string): string | null {
    if (!this.isAppOriginUrl(requestUrl)) return null;
    let rel = requestUrl.slice(APP_ORIGIN.length);
    const hashIdx = rel.indexOf('#');
    if (hashIdx >= 0) rel = rel.slice(0, hashIdx);
    const queryIdx = rel.indexOf('?');
    if (queryIdx >= 0) rel = rel.slice(0, queryIdx);
    // Decode BEFORE stripping leading slashes so encoded `%2F` or `%2E%2E` cannot bypass checks
    try {
      rel = decodeURIComponent(rel);
    } catch {
      return '';
    }
    rel = rel.replace(/^\/+/, '');
    if (!rel || rel.endsWith('/')) rel = `${rel}index.html`;
    if (
      rel.includes('..') ||
      rel.includes('\\') ||
      rel.includes('\0') ||
      rel.includes('//') ||
      rel.split('/').some((seg) => seg === '.' || seg === '..')
    ) {
      return '';
    }
    return `web/${rel}`;
  }

  private getMimeType(rawPath: string): string {
    const lower = rawPath.toLowerCase();
    if (lower.endsWith('.html')) return 'text/html';
    if (lower.endsWith('.js') || lower.endsWith('.mjs')) return 'application/javascript';
    if (lower.endsWith('.css')) return 'text/css';
    if (lower.endsWith('.json')) return 'application/json';
    if (lower.endsWith('.svg')) return 'image/svg+xml';
    if (lower.endsWith('.png')) return 'image/png';
    if (lower.endsWith('.jpg') || lower.endsWith('.jpeg')) return 'image/jpeg';
    if (lower.endsWith('.webp')) return 'image/webp';
    if (lower.endsWith('.ico')) return 'image/x-icon';
    if (lower.endsWith('.woff2')) return 'font/woff2';
    return 'application/octet-stream';
  }

  private buildStatusResponse(code: number, reason: string, body: string): WebResourceResponse {
    const res = new WebResourceResponse();
    res.setResponseData(body);
    res.setResponseMimeType('text/plain');
    res.setResponseEncoding('utf-8');
    res.setResponseCode(code);
    res.setReasonMessage(reason);
    res.setResponseIsReady(true);
    return res;
  }

  private serveLocalAsset(rawPath: string): WebResourceResponse {
    if (!rawPath) return this.buildStatusResponse(403, 'Forbidden', 'Forbidden');
    try {
      const ctx = HarmonyRuntimeHolder.getContext() ?? (this.getUIContext().getHostContext() as common.UIAbilityContext);
      const bytes: Uint8Array = ctx.resourceManager.getRawFileContentSync(rawPath);
      const buffer: ArrayBuffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
      const mime = this.getMimeType(rawPath);
      const isText = mime.startsWith('text/') || mime === 'application/javascript' || mime === 'application/json' || mime === 'image/svg+xml';
      const res = new WebResourceResponse();
      res.setResponseData(buffer);
      res.setResponseMimeType(mime);
      res.setResponseEncoding(isText ? 'utf-8' : '');
      res.setResponseCode(200);
      res.setReasonMessage('OK');
      res.setResponseHeader([
        { headerKey: 'Access-Control-Allow-Origin', headerValue: APP_ORIGIN },
        { headerKey: 'Content-Security-Policy', headerValue: APP_CSP },
        { headerKey: 'X-Content-Type-Options', headerValue: 'nosniff' }
      ]);
      res.setResponseIsReady(true);
      return res;
    } catch (err) {
      hilog.warn(DOMAIN, TAG, 'Asset not found: %{public}s (%{public}s)', rawPath, String(err));
      return this.buildStatusResponse(404, 'Not Found', 'Not Found');
    }
  }

  private isAllowedExternalApi(url: string): boolean {
    return url === GITHUB_RELEASES_API || url.startsWith(`${GITHUB_RELEASES_API}?`);
  }

  build() {
    Stack() {
      Web({ src: APP_ENTRY_URL, controller: this.controller })
        .width('100%')
        .height('100%')
        .backgroundColor('#F4F6F9')
        .javaScriptAccess(true)
        .domStorageAccess(true)
        .databaseAccess(false)
        .geolocationAccess(false)
        .fileAccess(false)
        .imageAccess(true)
        .mixedMode(MixedMode.None)
        .onLoadIntercept((event) => {
          const reqUrl = event?.data?.getRequestUrl() ?? '';
          if (this.isAppOriginUrl(reqUrl)) {
            return false;
          }
          if (
            reqUrl.startsWith('https://') &&
            event?.data?.isMainFrame() &&
            event?.data?.isRequestGesture()
          ) {
            this.bridge.openExternalUrl(reqUrl);
          }
          return true;
        })
        .onInterceptRequest((event) => {
          const reqUrl = event?.request?.getRequestUrl() ?? '';
          const method = (event?.request?.getRequestMethod() ?? 'GET').toUpperCase();
          const rawPath = this.resolveRawFilePath(reqUrl);
          if (rawPath !== null) {
            return this.serveLocalAsset(rawPath);
          }
          if (method === 'GET' && this.isAllowedExternalApi(reqUrl)) {
            return null;
          }
          return this.buildStatusResponse(403, 'Forbidden', 'Blocked non-app origin');
        })
        .onPermissionRequest((event) => {
          event?.request?.deny();
        })
        .onFirstContentfulPaint(() => this.markPageReady())
        .onPageEnd(() => this.markPageReady())
        .onErrorReceive(() => this.markPageReady())
        .javaScriptProxy({
          object: this.bridge,
          name: '__CLEARDIFF_HARMONY__',
          methodList: ['getPlatform', 'getAppVersion', 'readStorage', 'writeStorage'],
          asyncMethodList: [
            'pickFile',
            'pickFolder',
            'readFileBase64',
            'statFileJson',
            'readFileSliceBase64',
            'writeFileBase64',
            'listDirectoryJson',
            'copyFile',
            'deletePath',
            'saveFile',
            'openExternalUrl',
            'writeClipboardText',
            'windowAction'
          ],
          permission: JSON.stringify({
            javascriptProxyPermission: {
              urlPermissionList: [
                {
                  scheme: 'https',
                  host: 'app.cleardiff.local',
                  port: '',
                  path: ''
                }
              ]
            }
          }),
          controller: this.controller
        })

      if (!this.pageReady) {
        Column({ space: 12 }) {
          LoadingProgress().width(36).height(36).color('#2563EB')
          Text('明镜比对 ClearDiff').fontSize(15).fontColor('#4B5565')
        }
        .width('100%')
        .height('100%')
        .justifyContent(FlexAlign.Center)
        .alignItems(HorizontalAlign.Center)
        .backgroundColor('#F4F6F9')
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#F4F6F9')
  }
}
