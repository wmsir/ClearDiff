import { common } from '@kit.AbilityKit';
import { unifiedDataChannel, uniformDataStruct, uniformTypeDescriptor } from '@kit.ArkData';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { webview } from '@kit.ArkWeb';
import { HarmonyBridge, HarmonyRuntimeHolder } from '../bridge/HarmonyBridge';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffWeb';
const APP_ORIGIN = 'https://app.cleardiff.local';
const APP_ENTRY_URL = `${APP_ORIGIN}/index.html`;
const JS_PROXY_PERMISSION =
  '{"javascriptProxyPermission":{"urlPermissionList":[{"scheme":"https","host":"app.cleardiff.local","port":"","path":""}]}}';
const MAX_RENDER_RETRIES = 3;
const RENDER_RETRY_WINDOW_MS = 30000;
const MAX_DROPPED_URIS = 8;
const ALLOWED_DROP_TYPES: Array<uniformTypeDescriptor.UniformDataType> = [
  uniformTypeDescriptor.UniformDataType.FILE,
  uniformTypeDescriptor.UniformDataType.FILE_URI,
  uniformTypeDescriptor.UniformDataType.FOLDER,
  uniformTypeDescriptor.UniformDataType.DIRECTORY,
  uniformTypeDescriptor.UniformDataType.COMPOSITE_OBJECT,
  uniformTypeDescriptor.UniformDataType.PDF,
  uniformTypeDescriptor.UniformDataType.WORD_DOC,
  uniformTypeDescriptor.UniformDataType.EXCEL,
  uniformTypeDescriptor.UniformDataType.PPT,
  uniformTypeDescriptor.UniformDataType.OPENXML,
  uniformTypeDescriptor.UniformDataType.WORDPROCESSINGML_DOCUMENT,
  uniformTypeDescriptor.UniformDataType.SPREADSHEETML_SHEET,
  uniformTypeDescriptor.UniformDataType.PRESENTATIONML_PRESENTATION,
  uniformTypeDescriptor.UniformDataType.OPENDOCUMENT,
  uniformTypeDescriptor.UniformDataType.OPENDOCUMENT_TEXT,
  uniformTypeDescriptor.UniformDataType.OPENDOCUMENT_SPREADSHEET,
  uniformTypeDescriptor.UniformDataType.OPENDOCUMENT_PRESENTATION,
  uniformTypeDescriptor.UniformDataType.TEXT,
  uniformTypeDescriptor.UniformDataType.PLAIN_TEXT,
  uniformTypeDescriptor.UniformDataType.RICH_TEXT,
  uniformTypeDescriptor.UniformDataType.SOURCE_CODE,
  uniformTypeDescriptor.UniformDataType.MARKDOWN,
  uniformTypeDescriptor.UniformDataType.XML,
  uniformTypeDescriptor.UniformDataType.HTML,
  uniformTypeDescriptor.UniformDataType.DELIMITED_VALUES_TEXT,
  uniformTypeDescriptor.UniformDataType.COMMA_SEPARATED_VALUES_TEXT,
  uniformTypeDescriptor.UniformDataType.TAB_SEPARATED_VALUES_TEXT,
  uniformTypeDescriptor.UniformDataType.ARCHIVE,
  uniformTypeDescriptor.UniformDataType.ZIP_ARCHIVE,
  uniformTypeDescriptor.UniformDataType.TAR_ARCHIVE,
  uniformTypeDescriptor.UniformDataType.GNU_ZIP_ARCHIVE,
  uniformTypeDescriptor.UniformDataType.OCTET_STREAM,
  uniformTypeDescriptor.UniformDataType.MEDIA,
  uniformTypeDescriptor.UniformDataType.IMAGE,
  uniformTypeDescriptor.UniformDataType.VIDEO,
  uniformTypeDescriptor.UniformDataType.AUDIO
];

const APP_CSP =
  "default-src 'self' https://app.cleardiff.local; " +
  "script-src 'self' https://app.cleardiff.local; " +
  "style-src 'self' 'unsafe-inline' https://app.cleardiff.local; " +
  "img-src 'self' data: blob: https://app.cleardiff.local; " +
  "font-src 'self' data: https://app.cleardiff.local; " +
  "connect-src 'self' https://app.cleardiff.local; " +
  "object-src 'none'; " +
  "base-uri 'self'; " +
  "frame-ancestors 'none'";

const PRIVACY_FULL_TEXT = `明镜比对 ClearDiff 隐私政策（生效日期：2026 年 12 月 7 日）

一、运营主体
本应用（包名：cn.fwpt.cleardiff）由 FWPT.CN（主体备案号：陕ICP备2026025219号-1）开发与运营。

二、纯本地离线声明（零个人信息收集、零网络通信）
1. 本应用为纯本地离线文件与目录对比合并工具，所有文件夹对比、三方合并、文本差异分析、补丁应用、CSV/JSON 表格比对、十六进制字节比对、图片像素对比及重复文件 SHA-256 扫描均完全在您的本机完成。
2. 本应用不要求注册或登录账号，不收集、不上传、不存储、不共享任何个人身份信息、文件内容、目录路径、设备标识符或使用行为日志。
3. 会话收藏与偏好设置（主题、语言、字号等）仅保存在本机专属应用目录，绝不发送至任何外部服务器。

三、系统权限与文件访问声明
1. 最小必要权限原则：本应用未申请网络访问、通讯录、位置、相机、麦克风、短信、后台剪贴板读取或全盘存储扫描等任何敏感权限；仅声明 1 项系统授予的「持久化文件访问」权限（FILE_ACCESS_PERSIST），专门用于记住您主动选择过的文件或文件夹授权，使应用重启后仍可直接重新打开「最近对比」与「已保存会话」。
2. 用户主动授权访问：本应用绝不主动扫描或读取未经您选择的任何目录；仅在您主动点击「浏览」「打开」「保存/导出」，或在桌面与文件管理器中选择「使用明镜比对对比」「打开方式」「分享」以及拖入文件/文件夹时，访问您明确指定的目标。
3. 剪贴板写入：仅在您主动点击「复制」类按钮时写入系统剪贴板，绝不在后台读取您的剪贴板。

四、第三方组件与广告声明
本应用未集成任何第三方广告、统计分析、推送或社交登录组件，零广告、无站外下载导流。应用更新仅通过华为应用市场官方渠道分发。

五、您的权利与联系方式
您可随时在应用内「关于与隐私合规」窗口中查阅完整《隐私政策》与《用户协议》，或点击「撤回隐私同意」（撤回后将立即清空全部本地会话配置、授权缓存与本地运行缓存并退回首次启动确认页）。如您有任何疑问或建议，请联系：admin@fwpt.cn（15 个工作日内回复）。在线隐私政策地址：https://fwpt.cn/cleardiff-privacy.html`;

const TERMS_FULL_TEXT = `明镜比对 ClearDiff 用户服务协议（更新日期：2026 年 12 月 7 日）

1. 服务说明
明镜比对 ClearDiff（cn.fwpt.cleardiff，由 FWPT.CN 开发与运营）为开发者、运维与办公用户提供纯本地离线的文件、目录、文本、三路合并、补丁、表格、十六进制及图片对比工具。

2. 本地文件操作提示
文件夹同步、三方文件夹合并、原地编辑保存、重命名及删除操作会直接修改您主动授权选定的本地目录或文件。在执行批量同步、合并覆盖或删除前，请仔细核对预览清单并做好重要文件备份。

3. 知识产权与责任边界
本软件的代码、界面设计与文档归运营主体及对应开源许可权利人所有。在法律允许范围内，对于因用户误操作、硬件故障或不可抗力导致的本地数据损失，运营方提供合理技术说明但不承担间接损失赔偿责任。

4. 法律适用与联系
本协议适用中华人民共和国法律。在线条款地址：https://fwpt.cn/cleardiff-terms.html，技术支持邮箱：admin@fwpt.cn。`;

const PRIVACY_FULL_TEXT_EN = `ClearDiff Privacy Policy (Effective: Dec 7, 2026)

1. Operator
ClearDiff (cn.fwpt.cleardiff) is developed and operated by FWPT.CN (ICP: 陕ICP备2026025219号-1).

2. 100% Local Offline & Zero Data Collection
- All folder compare, sync, 3-way merge, text diff, patch apply, table, hex, image pixel compare, and duplicate scan computations run completely locally offline.
- No account registration or sign-in is required. We do not collect, transmit, store, or share any personal data, device identifiers, file contents, or usage telemetry.
- Saved sessions and preferences stay strictly inside the local app sandbox and are never uploaded.

3. Minimal System Permissions
- This app requests zero network or sensitive permissions (no internet, contacts, location, camera, microphone, or background clipboard access).
- Only one system-granted permission (FILE_ACCESS_PERSIST) is declared solely to remember files and folders you explicitly chose via the system picker, context menu, drag-and-drop, or Share / Open With so your Recent Comparisons and Saved Sessions reopen cleanly after restart. Revoking privacy consent immediately revokes all persisted grants and erases local data.

4. Your Rights & Contact
You may review these policies anytime under "Privacy & About" or click "Revoke Privacy Consent" to erase all local settings/cache and return to this consent screen. Contact: admin@fwpt.cn. Online Policy: https://fwpt.cn/cleardiff-privacy.html`;

const TERMS_FULL_TEXT_EN = `ClearDiff Terms of Service (Updated: Dec 7, 2026)

1. Scope
ClearDiff (cn.fwpt.cleardiff) provides a free, ad-free, 100% offline file and folder comparison and merge workbench.

2. Local File Safety Notice
Folder sync, 3-way folder merge, in-place save, rename, and delete modify the local files/folders you explicitly selected. Always review the dry-run preview and maintain backups of important files.

3. Governing Law & Contact
Governed by the laws of the People's Republic of China. Online Terms: https://fwpt.cn/cleardiff-terms.html. Support: admin@fwpt.cn.`;

@Entry
@Component
struct Index {
  private controller: webview.WebviewController = new webview.WebviewController();
  private bridge: HarmonyBridge = new HarmonyBridge();
  private readyTimer: number = -1;
  private renderRetryTimestamps: number[] = [];
  private acceptingPrivacy: boolean = false;
  @StorageProp('isDarkMode') isDarkMode: boolean = false;
  @StorageProp('isEnglishLocale') isEnglishLocale: boolean = false;
  @State private privacyAccepted: boolean = false;
  @State private consentErrorText: string = '';
  @State private legalTab: 'summary' | 'privacy' | 'terms' = 'summary';
  @State private pageReady: boolean = false;
  @State private renderCrashed: boolean = false;

  aboutToAppear(): void {
    if (!HarmonyRuntimeHolder.getContext()) {
      const hostCtx = this.getUIContext().getHostContext() as common.UIAbilityContext | undefined;
      if (hostCtx) {
        HarmonyRuntimeHolder.setContext(hostCtx);
      }
    }
    webview.WebviewController.setWebDebuggingAccess(false);
    this.privacyAccepted = this.bridge.readPrivacyAccepted();
    this.syncWebCloseHandlerLive();
    if (this.privacyAccepted) {
      this.bridge.restorePersistedGrants();
    }
    HarmonyRuntimeHolder.setPrivacyChangedCallback((accepted: boolean) => {
      if (!accepted) {
        this.clearWebResidueAndResetController();
        this.privacyAccepted = false;
        this.pageReady = false;
        this.renderCrashed = false;
        this.legalTab = 'summary';
        this.syncWebCloseHandlerLive();
      } else {
        this.privacyAccepted = true;
        this.renderCrashed = false;
        this.syncWebCloseHandlerLive();
        this.armReadyTimer();
      }
    });
    HarmonyRuntimeHolder.setOpenFileCallback(() => {
      if (this.privacyAccepted && this.pageReady && !this.renderCrashed) {
        this.controller
          .runJavaScript("window.dispatchEvent(new CustomEvent('cleardiff-harmony-open-file'))")
          .catch(() => {});
      }
    });
    HarmonyRuntimeHolder.setColorModeChangedCallback((dark: boolean) => {
      if (this.privacyAccepted && this.pageReady && !this.renderCrashed) {
        const js = `window.dispatchEvent(new CustomEvent('cleardiff-harmony-theme-change',{detail:{dark:${dark ? 'true' : 'false'}}}))`;
        this.controller.runJavaScript(js).catch(() => {});
      }
    });
    HarmonyRuntimeHolder.setLocaleChangedCallback((locale: string) => {
      if (this.privacyAccepted && this.pageReady && !this.renderCrashed) {
        const safeLocale = locale.toLowerCase().startsWith('en') ? 'en-US' : 'zh-CN';
        const js = `window.dispatchEvent(new CustomEvent('cleardiff-harmony-locale-change',{detail:{locale:'${safeLocale}'}}))`;
        this.controller.runJavaScript(js).catch(() => {});
      }
    });
    HarmonyRuntimeHolder.setWindowCloseRequestCallback(() => {
      if (this.privacyAccepted && this.pageReady && !this.renderCrashed) {
        this.controller
          .runJavaScript("window.dispatchEvent(new CustomEvent('cleardiff-harmony-window-close-request'))")
          .catch(() => {});
      }
    });
    if (this.privacyAccepted) {
      this.armReadyTimer();
    }
  }

  aboutToDisappear(): void {
    HarmonyRuntimeHolder.setPrivacyChangedCallback(null);
    HarmonyRuntimeHolder.setOpenFileCallback(null);
    HarmonyRuntimeHolder.setColorModeChangedCallback(null);
    HarmonyRuntimeHolder.setLocaleChangedCallback(null);
    HarmonyRuntimeHolder.setWindowCloseRequestCallback(null);
    HarmonyRuntimeHolder.setHasUnsavedChanges(false);
    HarmonyRuntimeHolder.setWebCloseHandlerLive(false);
    this.clearReadyTimer();
  }

  onBackPress(): boolean {
    if (this.privacyAccepted && !this.renderCrashed) {
      if (HarmonyRuntimeHolder.getHasUnsavedChanges() && HarmonyRuntimeHolder.isWebCloseHandlerLive()) {
        HarmonyRuntimeHolder.notifyWindowCloseRequested();
        return true;
      }
      try {
        if (this.controller.accessBackward()) {
          this.controller.backward();
          return true;
        }
      } catch {
        // ignore history check error
      }
    }
    return false;
  }

  private clearWebResidueAndResetController(): void {
    try {
      this.controller.removeCache(true);
    } catch {
      // ignore
    }
    try {
      webview.WebCookieManager.clearAllCookiesSync();
    } catch {
      // ignore
    }
    try {
      webview.WebStorage.deleteAllData();
    } catch {
      // ignore
    }
    this.controller = new webview.WebviewController();
  }

  private syncWebCloseHandlerLive(): void {
    const live = this.privacyAccepted && this.pageReady && !this.renderCrashed;
    HarmonyRuntimeHolder.setWebCloseHandlerLive(live);
  }

  private armReadyTimer(): void {
    this.clearReadyTimer();
    this.readyTimer = setTimeout(() => {
      this.pageReady = true;
      this.syncWebCloseHandlerLive();
    }, 3500);
  }

  private clearReadyTimer(): void {
    if (this.readyTimer !== -1) {
      clearTimeout(this.readyTimer);
      this.readyTimer = -1;
    }
  }

  private markPageReady(): void {
    this.clearReadyTimer();
    if (!this.pageReady) {
      this.pageReady = true;
    }
    this.syncWebCloseHandlerLive();
  }

  private async acceptPrivacy(): Promise<void> {
    if (this.acceptingPrivacy) return;
    this.acceptingPrivacy = true;
    this.consentErrorText = '';
    try {
      await this.bridge.awaitPendingRevoke();
      const saved = this.bridge.writePrivacyAcceptedInternal(true);
      if (!saved) {
        this.consentErrorText = this.isEnglishLocale
          ? 'Failed to save privacy consent status. Please check available storage space and try again.'
          : '保存隐私协议确认状态失败，请检查设备存储空间后重试。';
        return;
      }
      this.pageReady = false;
      this.renderCrashed = false;
      this.privacyAccepted = true;
      this.syncWebCloseHandlerLive();
      this.bridge.restorePersistedGrants();
      this.armReadyTimer();
    } finally {
      this.acceptingPrivacy = false;
    }
  }

  private declinePrivacy(): void {
    void this.bridge.exitApp();
  }

  private recoverFromCrash(): void {
    this.renderRetryTimestamps = [];
    this.clearWebResidueAndResetController();
    this.renderCrashed = false;
    this.pageReady = false;
    this.syncWebCloseHandlerLive();
    this.armReadyTimer();
  }

  private isUtdMatch(utd: string, baseType: string): boolean {
    if (!utd) return false;
    if (utd === baseType) return true;
    try {
      const desc = uniformTypeDescriptor.getTypeDescriptor(utd);
      return desc ? desc.belongsTo(baseType) : false;
    } catch {
      return false;
    }
  }

  private extractDroppedUri(rec: unifiedDataChannel.UnifiedRecord): string {
    const types: string[] = [];
    const primaryType = rec.getType();
    if (primaryType) {
      types.push(primaryType);
    }
    try {
      const allTypes = rec.getTypes();
      if (allTypes) {
        for (let i = 0; i < allTypes.length; i++) {
          const t = allTypes[i];
          if (t && !types.includes(t)) {
            types.push(t);
          }
        }
      }
    } catch {
      // Fallback to primaryType when getTypes() is unavailable
    }

    let isFolder = false;
    let isFileLike = false;
    let hasFileUriEntry = false;
    let isPlainText = false;

    for (let i = 0; i < types.length; i++) {
      const t = types[i];
      if (
        t === uniformTypeDescriptor.UniformDataType.FOLDER ||
        t === uniformTypeDescriptor.UniformDataType.DIRECTORY ||
        this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.FOLDER) ||
        this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.DIRECTORY)
      ) {
        isFolder = true;
        isFileLike = true;
      }
      if (t === uniformTypeDescriptor.UniformDataType.FILE_URI || t === 'general.file-uri') {
        hasFileUriEntry = true;
        isFileLike = true;
      }
      if (
        !isFileLike &&
        (
          this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.FILE) ||
          this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.FILE_URI) ||
          this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.COMPOSITE_OBJECT) ||
          this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.ARCHIVE) ||
          this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.MEDIA) ||
          this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.OCTET_STREAM) ||
          this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.ENTITY) ||
          this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.TEXT)
        )
      ) {
        isFileLike = true;
      }
      if (
        t === uniformTypeDescriptor.UniformDataType.PLAIN_TEXT ||
        this.isUtdMatch(t, uniformTypeDescriptor.UniformDataType.TEXT)
      ) {
        isPlainText = true;
      }
    }

    if (isFolder) {
      try {
        const folderRec = rec as unifiedDataChannel.Folder;
        if (typeof folderRec.folderUri === 'string' && folderRec.folderUri.trim()) {
          return folderRec.folderUri.trim();
        }
        if (typeof folderRec.uri === 'string' && folderRec.uri.trim()) {
          return folderRec.uri.trim();
        }
      } catch {
        // Continue to remaining extraction paths
      }
    }

    if (hasFileUriEntry) {
      try {
        const entry = rec.getEntry(uniformTypeDescriptor.UniformDataType.FILE_URI);
        if (typeof entry === 'string' && entry.trim()) {
          return entry.trim();
        }
        if (entry && typeof entry === 'object') {
          const fileUriObj = entry as uniformDataStruct.FileUri;
          if (typeof fileUriObj.oriUri === 'string' && fileUriObj.oriUri.trim()) {
            return fileUriObj.oriUri.trim();
          }
        }
      } catch {
        // Continue to getValue / File.uri fallbacks
      }
      try {
        const val = rec.getValue();
        if (typeof val === 'string' && val.trim()) {
          return val.trim();
        }
        if (val && typeof val === 'object') {
          const fileUriVal = val as uniformDataStruct.FileUri;
          if (typeof fileUriVal.oriUri === 'string' && fileUriVal.oriUri.trim()) {
            return fileUriVal.oriUri.trim();
          }
        }
      } catch {
        // Continue to File.uri fallback
      }
    }

    if (isFileLike || types.length > 0) {
      try {
        const fileRec = rec as unifiedDataChannel.File;
        if (typeof fileRec.uri === 'string' && fileRec.uri.trim()) {
          return fileRec.uri.trim();
        }
      } catch {
        // Continue to folder / plain text fallbacks
      }
      try {
        const folderFallback = rec as unifiedDataChannel.Folder;
        if (typeof folderFallback.folderUri === 'string' && folderFallback.folderUri.trim()) {
          return folderFallback.folderUri.trim();
        }
      } catch {
        // Continue
      }
    }

    if (isPlainText) {
      try {
        const textRec = rec as unifiedDataChannel.PlainText;
        if (typeof textRec.textContent === 'string' && textRec.textContent.trim()) {
          const textCandidate = textRec.textContent.trim();
          if (HarmonyRuntimeHolder.isSafeExternalFileUri(textCandidate)) {
            return textCandidate;
          }
        }
      } catch {
        // Continue
      }
      try {
        const textEntry = rec.getEntry(uniformTypeDescriptor.UniformDataType.PLAIN_TEXT);
        if (typeof textEntry === 'string' && textEntry.trim()) {
          const textCandidate = textEntry.trim();
          if (HarmonyRuntimeHolder.isSafeExternalFileUri(textCandidate)) {
            return textCandidate;
          }
        } else if (textEntry && typeof textEntry === 'object') {
          const plainObj = textEntry as uniformDataStruct.PlainText;
          if (typeof plainObj.textContent === 'string' && plainObj.textContent.trim()) {
            const textCandidate = plainObj.textContent.trim();
            if (HarmonyRuntimeHolder.isSafeExternalFileUri(textCandidate)) {
              return textCandidate;
            }
          }
        }
      } catch {
        // Ignore plain-text fallback failure
      }
    }

    return '';
  }

  private handleNativeDrop(event: DragEvent): void {
    try {
      const dragData = event.getData();
      if (!dragData) return;
      const records = dragData.getRecords();
      if (!records || records.length === 0) return;
      const uris: string[] = [];
      const seen = new Set<string>();
      for (let i = 0; i < records.length; i++) {
        if (uris.length >= MAX_DROPPED_URIS) break;
        const candidate = this.extractDroppedUri(records[i]);
        const trimmed = candidate.trim();
        if (trimmed && HarmonyRuntimeHolder.isSafeExternalFileUri(trimmed) && !seen.has(trimmed)) {
          seen.add(trimmed);
          uris.push(trimmed);
        }
      }
      if (uris.length > 0) {
        event.setResult(DragResult.DRAG_SUCCESSFUL);
        HarmonyRuntimeHolder.setPendingOpenPayload(uris, 'dropCompare');
        hilog.info(DOMAIN, TAG, 'Captured %{public}d dragged URI(s)', uris.length);
        HarmonyRuntimeHolder.notifyOpenFile();
      }
    } catch (err) {
      hilog.warn(DOMAIN, TAG, 'Native drop skipped: %{private}s', String(err));
    }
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
    if (lower.endsWith('.html') || lower.endsWith('.htm')) return 'text/html';
    if (lower.endsWith('.js') || lower.endsWith('.mjs')) return 'application/javascript';
    if (lower.endsWith('.css')) return 'text/css';
    if (lower.endsWith('.json')) return 'application/json';
    if (lower.endsWith('.svg')) return 'image/svg+xml';
    if (lower.endsWith('.png')) return 'image/png';
    if (lower.endsWith('.jpg') || lower.endsWith('.jpeg')) return 'image/jpeg';
    if (lower.endsWith('.webp')) return 'image/webp';
    if (lower.endsWith('.gif')) return 'image/gif';
    if (lower.endsWith('.ico')) return 'image/x-icon';
    if (lower.endsWith('.woff2')) return 'font/woff2';
    if (lower.endsWith('.woff')) return 'font/woff';
    if (lower.endsWith('.ttf')) return 'font/ttf';
    return 'application/octet-stream';
  }

  private isTextMime(mime: string): boolean {
    return (
      mime.startsWith('text/') ||
      mime === 'application/javascript' ||
      mime === 'application/json' ||
      mime === 'image/svg+xml'
    );
  }

  private buildStatusResponse(code: number, reason: string, body: string): WebResourceResponse {
    const res = new WebResourceResponse();
    res.setResponseData(body);
    res.setResponseMimeType('text/plain');
    res.setResponseEncoding('utf-8');
    res.setResponseCode(code);
    res.setReasonMessage(reason);
    res.setResponseHeader([
      { headerKey: 'X-Content-Type-Options', headerValue: 'nosniff' }
    ]);
    res.setResponseIsReady(true);
    return res;
  }

  private serveLocalAsset(rawPath: string): WebResourceResponse {
    if (!rawPath) return this.buildStatusResponse(403, 'Forbidden', 'Forbidden');
    try {
      const ctx = HarmonyRuntimeHolder.getContext() ?? (this.getUIContext().getHostContext() as common.UIAbilityContext);
      const bytes: Uint8Array = ctx.resourceManager.getRawFileContentSync(rawPath);
      const buffer = new ArrayBuffer(bytes.byteLength);
      new Uint8Array(buffer).set(bytes);
      const mime = this.getMimeType(rawPath);
      const headers: Array<Header> = [
        { headerKey: 'Access-Control-Allow-Origin', headerValue: APP_ORIGIN },
        { headerKey: 'X-Content-Type-Options', headerValue: 'nosniff' },
        {
          headerKey: 'Cache-Control',
          headerValue: rawPath.startsWith('web/assets/') ? 'public, max-age=31536000, immutable' : 'no-cache'
        }
      ];
      if (mime === 'text/html') {
        headers.push({ headerKey: 'Content-Security-Policy', headerValue: APP_CSP });
        headers.push({ headerKey: 'X-Frame-Options', headerValue: 'DENY' });
      }
      const res = new WebResourceResponse();
      res.setResponseData(buffer);
      res.setResponseMimeType(mime);
      res.setResponseEncoding(this.isTextMime(mime) ? 'utf-8' : '');
      res.setResponseCode(200);
      res.setReasonMessage('OK');
      res.setResponseHeader(headers);
      res.setResponseIsReady(true);
      return res;
    } catch (err) {
      hilog.warn(DOMAIN, TAG, 'Asset not found: %{private}s (%{private}s)', rawPath, String(err));
      return this.buildStatusResponse(404, 'Not Found', 'Not Found');
    }
  }

  @Builder
  private PrivacyConsentGate() {
    Scroll() {
      Column() {
        Column({ space: 16 }) {
          Row({ space: 12 }) {
            Stack() {
              Text(this.isEnglishLocale ? 'CD' : '明')
                .fontSize(this.isEnglishLocale ? 18 : 22)
                .fontWeight(FontWeight.Bold)
                .fontColor('#FFFFFF')
            }
            .width(44)
            .height(44)
            .borderRadius(12)
            .linearGradient({
              angle: 135,
              colors: [['#2563EB', 0.0], ['#0EA5E9', 1.0]]
            })

            Column({ space: 2 }) {
              Text(this.isEnglishLocale ? 'Welcome to ClearDiff' : '欢迎使用 明镜比对 ClearDiff')
                .fontSize(20)
                .fontWeight(FontWeight.Bold)
                .fontColor(this.isDarkMode ? '#F1F5F9' : '#0F172A')
              Text(this.isEnglishLocale ? 'Professional Local Offline File & Folder Compare Suite' : '专业纯本地离线文件与目录对比合并工作台')
                .fontSize(13)
                .fontColor(this.isDarkMode ? '#94A3B8' : '#64748B')
            }
            .alignItems(HorizontalAlign.Start)
            .layoutWeight(1)
          }
          .width('100%')

          Row({ space: 8 }) {
            Button(this.isEnglishLocale ? 'Privacy Summary' : '隐私保护摘要')
              .type(ButtonType.Normal)
              .fontSize(13)
              .height(34)
              .borderRadius(8)
              .backgroundColor(
                this.legalTab === 'summary'
                  ? (this.isDarkMode ? '#1E3A5F' : '#EFF6FF')
                  : (this.isDarkMode ? '#2B2F38' : '#F1F5F9')
              )
              .fontColor(
                this.legalTab === 'summary'
                  ? (this.isDarkMode ? '#93C5FD' : '#1D4ED8')
                  : (this.isDarkMode ? '#CBD5E1' : '#475569')
              )
              .onClick(() => {
                this.legalTab = 'summary';
              })

            Button(this.isEnglishLocale ? 'Privacy Policy' : '《隐私政策》全文')
              .type(ButtonType.Normal)
              .fontSize(13)
              .height(34)
              .borderRadius(8)
              .backgroundColor(
                this.legalTab === 'privacy'
                  ? (this.isDarkMode ? '#1E3A5F' : '#EFF6FF')
                  : (this.isDarkMode ? '#2B2F38' : '#F1F5F9')
              )
              .fontColor(
                this.legalTab === 'privacy'
                  ? (this.isDarkMode ? '#93C5FD' : '#1D4ED8')
                  : (this.isDarkMode ? '#CBD5E1' : '#475569')
              )
              .onClick(() => {
                this.legalTab = 'privacy';
              })

            Button(this.isEnglishLocale ? 'Terms of Service' : '《用户协议》全文')
              .type(ButtonType.Normal)
              .fontSize(13)
              .height(34)
              .borderRadius(8)
              .backgroundColor(
                this.legalTab === 'terms'
                  ? (this.isDarkMode ? '#1E3A5F' : '#EFF6FF')
                  : (this.isDarkMode ? '#2B2F38' : '#F1F5F9')
              )
              .fontColor(
                this.legalTab === 'terms'
                  ? (this.isDarkMode ? '#93C5FD' : '#1D4ED8')
                  : (this.isDarkMode ? '#CBD5E1' : '#475569')
              )
              .onClick(() => {
                this.legalTab = 'terms';
              })
          }
          .width('100%')

          Scroll() {
            Column({ space: 10 }) {
              if (this.legalTab === 'summary') {
                Text(
                  this.isEnglishLocale
                    ? 'Please review our Privacy Policy and Terms of Service before continuing. No workspace is loaded and zero data is collected before you click Agree & Continue.'
                    : '在您开始使用前，请仔细阅读并充分理解《隐私政策》与《用户协议》。您点击「同意并继续」前，本应用不会加载工作区，也不会采集任何信息。'
                )
                  .fontSize(13.5)
                  .lineHeight(22)
                  .fontColor(this.isDarkMode ? '#E2E8F0' : '#334155')

                Text(
                  this.isEnglishLocale
                    ? '1. 100% Local Offline & Zero Network Permissions: No network or sensitive permissions are requested. All file, folder, merge, table, hex, and image comparisons run purely on your device.'
                    : '1. 纯本地离线运行、零网络与敏感权限：本应用未申请网络、定位、通讯录等任何敏感系统权限，全部文本、目录、三路合并、表格、二进制与图片比对均在本地完成，绝不上传任何文件或隐私数据。'
                )
                  .fontSize(13)
                  .lineHeight(21)
                  .fontColor(this.isDarkMode ? '#CBD5E1' : '#475569')

                Text(
                  this.isEnglishLocale
                    ? '2. User-Authorized File Access: Files and folders are accessed only when explicitly chosen via system picker, context menu, drag-and-drop, or Open With, and persisted locally solely so Recent Comparisons reopen smoothly.'
                    : '2. 用户主动授权文件访问：仅在您主动通过系统选择器、右键对比、拖入文件或打开方式指定目标时访问所选文件/文件夹，并仅持久化您选过的目标以便重启后打开最近记录；绝不扫描其他目录。'
                )
                  .fontSize(13)
                  .lineHeight(21)
                  .fontColor(this.isDarkMode ? '#CBD5E1' : '#475569')

                Text(
                  this.isEnglishLocale
                    ? '3. Zero Ads & Revoke Anytime: No ads or tracking. Revisit policies or click "Revoke Privacy Consent" anytime under Privacy & About to clear all local data.'
                    : '3. 零广告与随时撤回：无任何广告与数据追踪。您可随时在应用右上角「隐私与关于」中再次查阅条款或一键「撤回隐私同意」（立即清空全部本地配置与缓存）。'
                )
                  .fontSize(13)
                  .lineHeight(21)
                  .fontColor(this.isDarkMode ? '#CBD5E1' : '#475569')
              } else if (this.legalTab === 'privacy') {
                Text(this.isEnglishLocale ? PRIVACY_FULL_TEXT_EN : PRIVACY_FULL_TEXT)
                  .fontSize(13)
                  .lineHeight(22)
                  .fontColor(this.isDarkMode ? '#E2E8F0' : '#334155')
              } else {
                Text(this.isEnglishLocale ? TERMS_FULL_TEXT_EN : TERMS_FULL_TEXT)
                  .fontSize(13)
                  .lineHeight(22)
                  .fontColor(this.isDarkMode ? '#E2E8F0' : '#334155')
              }
            }
            .alignItems(HorizontalAlign.Start)
            .width('100%')
            .padding(14)
          }
          .width('100%')
          .height(250)
          .backgroundColor(this.isDarkMode ? '#181A1F' : '#F8FAFC')
          .borderRadius(10)
          .border({ width: 1, color: this.isDarkMode ? '#334155' : '#E2E8F0' })

          if (this.consentErrorText.length > 0) {
            Text(this.consentErrorText)
              .fontSize(12.5)
              .fontColor(this.isDarkMode ? '#F87171' : '#DC2626')
              .width('100%')
          }

          Row({ space: 12 }) {
            Button(this.isEnglishLocale ? 'Decline & Exit' : '暂不同意并退出')
              .type(ButtonType.Normal)
              .layoutWeight(1)
              .height(42)
              .borderRadius(10)
              .backgroundColor(this.isDarkMode ? '#2B2F38' : '#F1F5F9')
              .fontColor(this.isDarkMode ? '#CBD5E1' : '#475569')
              .fontSize(14)
              .onClick(() => {
                this.declinePrivacy();
              })

            Button(this.isEnglishLocale ? 'Agree & Continue' : '同意并继续')
              .type(ButtonType.Normal)
              .layoutWeight(1)
              .height(42)
              .borderRadius(10)
              .backgroundColor('#2563EB')
              .fontColor('#FFFFFF')
              .fontSize(14)
              .fontWeight(FontWeight.Medium)
              .onClick(() => {
                void this.acceptPrivacy();
              })
          }
          .width('100%')

          Text(
            this.isEnglishLocale
              ? 'Operator: FWPT.CN · 陕ICP备2026025219号-1 · admin@fwpt.cn'
              : '运营主体：FWPT.CN · 陕ICP备2026025219号-1 · admin@fwpt.cn'
          )
            .fontSize(11.5)
            .fontColor(this.isDarkMode ? '#64748B' : '#94A3B8')
        }
        .width('92%')
        .constraintSize({ maxWidth: 660 })
        .padding(24)
        .backgroundColor(this.isDarkMode ? '#22252B' : '#FFFFFF')
        .borderRadius(16)
        .border({ width: 1, color: this.isDarkMode ? '#334155' : '#E2E8F0' })
        .shadow({ radius: 28, color: this.isDarkMode ? '#40000000' : '#1A0F172A', offsetX: 0, offsetY: 12 })
      }
      .width('100%')
      .constraintSize({ minHeight: '100%' })
      .padding({ top: 16, bottom: 16 })
      .justifyContent(FlexAlign.Center)
      .alignItems(HorizontalAlign.Center)
    }
    .width('100%')
    .height('100%')
    .backgroundColor(this.isDarkMode ? '#14161A' : '#F4F6F9')
  }

  @Builder
  private RenderCrashFallback() {
    Column({ space: 14 }) {
      Text(this.isEnglishLocale ? 'Workbench Interrupted Unexpectedly' : '工作台界面发生异常中断')
        .fontSize(18)
        .fontWeight(FontWeight.Bold)
        .fontColor(this.isDarkMode ? '#F1F5F9' : '#0F172A')
      Text(
        this.isEnglishLocale
          ? 'Automatic reload has been paused after repeated interruptions to protect system resources.'
          : '检测到界面连续异常退出，已暂停自动重载以保护系统资源。'
      )
        .fontSize(13.5)
        .fontColor(this.isDarkMode ? '#94A3B8' : '#64748B')
      Row({ space: 12 }) {
        Button(this.isEnglishLocale ? 'Clear Cache & Reload' : '清理缓存并重新加载')
          .type(ButtonType.Normal)
          .height(38)
          .borderRadius(8)
          .backgroundColor('#2563EB')
          .fontColor('#FFFFFF')
          .fontSize(13.5)
          .onClick(() => {
            this.recoverFromCrash();
          })
        Button(this.isEnglishLocale ? 'Exit App' : '退出应用')
          .type(ButtonType.Normal)
          .height(38)
          .borderRadius(8)
          .backgroundColor(this.isDarkMode ? '#2B2F38' : '#F1F5F9')
          .fontColor(this.isDarkMode ? '#CBD5E1' : '#475569')
          .fontSize(13.5)
          .onClick(() => {
            void this.bridge.exitApp();
          })
      }
    }
    .width('100%')
    .height('100%')
    .justifyContent(FlexAlign.Center)
    .alignItems(HorizontalAlign.Center)
    .backgroundColor(this.isDarkMode ? '#14161A' : '#F4F6F9')
  }

  build() {
    if (!this.privacyAccepted) {
      this.PrivacyConsentGate();
    } else if (this.renderCrashed) {
      this.RenderCrashFallback();
    } else {
      Stack() {
        Web({ src: APP_ENTRY_URL, controller: this.controller })
          .width('100%')
          .height('100%')
          .backgroundColor(this.isDarkMode ? '#1E1F22' : '#F4F6F9')
          .javaScriptAccess(true)
          .domStorageAccess(true)
          .databaseAccess(false)
          .geolocationAccess(false)
          .fileAccess(false)
          .imageAccess(true)
          .onlineImageAccess(false)
          .zoomAccess(false)
          .multiWindowAccess(false)
          .mixedMode(MixedMode.None)
          .onLoadIntercept((event) => {
            const req = event?.data;
            const reqUrl = req?.getRequestUrl() ?? '';
            if (!reqUrl) return true;
            if (this.isAppOriginUrl(reqUrl) || reqUrl === 'about:blank' || reqUrl.startsWith('blob:')) {
              return false;
            }
            if (
              reqUrl.startsWith('https://') &&
              req?.isMainFrame() &&
              req?.isRequestGesture()
            ) {
              void this.bridge.openExternalUrl(reqUrl);
            }
            return true;
          })
          .onInterceptRequest((event) => {
            const reqUrl = event?.request?.getRequestUrl() ?? '';
            const rawPath = this.resolveRawFilePath(reqUrl);
            if (rawPath !== null) {
              return this.serveLocalAsset(rawPath);
            }
            // 纯本地离线工具：阻断一切外部 HTTP/HTTPS 流量
            if (/^https?:\/\//i.test(reqUrl)) {
              hilog.warn(DOMAIN, TAG, 'Blocked direct external WebView request');
              return this.buildStatusResponse(403, 'Forbidden', 'Offline mode: external requests are blocked');
            }
            return this.buildStatusResponse(403, 'Forbidden', 'Blocked non-app origin');
          })
          .onPermissionRequest((event) => {
            event?.request?.deny();
          })
          .onFirstContentfulPaint(() => this.markPageReady())
          .onPageEnd(() => this.markPageReady())
          .onErrorReceive((event) => {
            const errInfo = event?.error?.getErrorInfo() ?? '';
            hilog.error(DOMAIN, TAG, 'Web error: %{private}s', errInfo);
            this.markPageReady();
          })
          .onHttpErrorReceive((event) => {
            const code = event?.response?.getResponseCode() ?? 0;
            hilog.warn(DOMAIN, TAG, 'Web HTTP %{public}d', code);
          })
          .onConsole((event) => {
            const msg = event?.message;
            if (msg && msg.getMessageLevel() === MessageLevel.Error) {
              hilog.error(DOMAIN, TAG, 'WebConsole error: %{private}s', msg.getMessage());
            }
            return false;
          })
          .onRenderExited((event) => {
            const now = Date.now();
            this.renderRetryTimestamps = this.renderRetryTimestamps.filter(
              (ts: number) => now - ts < RENDER_RETRY_WINDOW_MS
            );
            this.renderRetryTimestamps.push(now);
            hilog.error(
              DOMAIN,
              TAG,
              'Web render exited (reason=%{public}d, retries=%{public}d)',
              event?.renderExitReason ?? -1,
              this.renderRetryTimestamps.length
            );
            HarmonyRuntimeHolder.setHasUnsavedChanges(false);
            HarmonyRuntimeHolder.setWebCloseHandlerLive(false);
            this.pageReady = false;
            if (this.renderRetryTimestamps.length > MAX_RENDER_RETRIES) {
              this.clearReadyTimer();
              this.renderCrashed = true;
              this.syncWebCloseHandlerLive();
              return;
            }
            this.armReadyTimer();
            try {
              this.controller.loadUrl(APP_ENTRY_URL);
            } catch {
              this.clearReadyTimer();
              this.renderCrashed = true;
              HarmonyRuntimeHolder.setHasUnsavedChanges(false);
              HarmonyRuntimeHolder.setWebCloseHandlerLive(false);
            }
          })
          .javaScriptProxy({
            object: this.bridge,
            name: '__CLEARDIFF_HARMONY__',
            // ArkWeb 规范：asyncMethodList 为单向无返回值调用，凡需向 JS 返回值或 Promise 的方法必须注册在 methodList 中
            methodList: [
              'getPlatform',
              'getAppVersion',
              'isSystemDarkMode',
              'getSystemLanguage',
              'readPrivacyAccepted',
              'revokePrivacyConsent',
              'consumePendingOpenPayloadJson',
              'consumePendingOpenFile',
              'readStorage',
              'writeStorage',
              'pickFile',
              'pickFolder',
              'readFileBase64',
              'statFileJson',
              'readFileSliceBase64',
              'writeFileBase64',
              'patchFileBytes',
              'listDirectoryJson',
              'copyFile',
              'deletePath',
              'renamePath',
              'createDir',
              'touchPath',
              'saveFile',
              'openExternalUrl',
              'writeClipboardText'
            ],
            asyncMethodList: [
              'setHasUnsavedChanges',
              'setWindowTitle',
              'windowAction',
              'exitApp'
            ],
            permission: JS_PROXY_PERMISSION,
            controller: this.controller
          })

        if (!this.pageReady) {
          Column({ space: 12 }) {
            LoadingProgress().width(36).height(36).color('#2563EB')
            Text(this.isEnglishLocale ? 'ClearDiff' : '明镜比对 ClearDiff')
              .fontSize(15)
              .fontColor(this.isDarkMode ? '#CBD5E1' : '#4B5565')
          }
          .width('100%')
          .height('100%')
          .justifyContent(FlexAlign.Center)
          .alignItems(HorizontalAlign.Center)
          .backgroundColor(this.isDarkMode ? '#1E1F22' : '#F4F6F9')
        }
      }
      .width('100%')
      .height('100%')
      .backgroundColor(this.isDarkMode ? '#1E1F22' : '#F4F6F9')
      .allowDrop(ALLOWED_DROP_TYPES)
      .onDrop((event: DragEvent) => {
        this.handleNativeDrop(event);
      })
    }
  }
}
