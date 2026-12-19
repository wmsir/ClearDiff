import { AbilityConstant, Configuration, ConfigurationConstant, UIAbility, Want } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { systemShare } from '@kit.ShareKit';
import { display, window } from '@kit.ArkUI';
import { HarmonyRuntimeHolder, WindowStateDto } from '../bridge/HarmonyBridge';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffAbility';
const MAX_INCOMING_URIS = 8;

export default class EntryAbility extends UIAbility {
  private windowStateSaveTimer: number = -1;
  private isWindowMaximized: boolean = false;
  private lastNormalWidth: number = 0;
  private lastNormalHeight: number = 0;
  private restoringWindowState: boolean = false;

  private flushWindowState(): void {
    if (this.lastNormalWidth >= 600 && this.lastNormalHeight >= 400) {
      const snapshot: WindowStateDto = {
        width: this.lastNormalWidth,
        height: this.lastNormalHeight,
        maximized: this.isWindowMaximized
      };
      HarmonyRuntimeHolder.writeWindowState(snapshot);
    }
  }

  private scheduleSaveWindowState(): void {
    if (this.windowStateSaveTimer !== -1) {
      clearTimeout(this.windowStateSaveTimer);
    }
    this.windowStateSaveTimer = setTimeout(() => {
      this.windowStateSaveTimer = -1;
      this.flushWindowState();
    }, 400);
  }

  private clearWindowStateTimer(): void {
    if (this.windowStateSaveTimer !== -1) {
      clearTimeout(this.windowStateSaveTimer);
      this.windowStateSaveTimer = -1;
    }
  }
  private syncColorMode(colorMode: ConfigurationConstant.ColorMode | undefined): void {
    const isDark = colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    AppStorage.setOrCreate<boolean>('isDarkMode', isDark);
    HarmonyRuntimeHolder.setSystemDarkMode(isDark);
    const win = HarmonyRuntimeHolder.getMainWindow();
    if (win) {
      try {
        win.setWindowBackgroundColor(isDark ? '#1E1F22' : '#F4F6F9');
      } catch {
        // ignore unsupported background tint
      }
    }
  }

  private syncLocale(language: string | undefined, notifyWeb: boolean = false): void {
    const lang = typeof language === 'string' && language.trim() ? language.trim() : 'zh-CN';
    const norm = lang.toLowerCase().replace(/_/g, '-');
    const isZhTw =
      norm === 'zh-tw' ||
      norm.startsWith('zh-tw-') ||
      norm.startsWith('zh-hk') ||
      norm.startsWith('zh-mo') ||
      norm.includes('hant');
    const isZh = norm === 'zh' || norm.startsWith('zh-');
    const isEn = !isZh;
    const nextLocale = isZhTw ? 'zh-TW' : isZh ? 'zh-CN' : lang;
    const prevLocale = HarmonyRuntimeHolder.getSystemLanguage();
    AppStorage.setOrCreate<boolean>('isEnglishLocale', isEn);
    AppStorage.setOrCreate<boolean>('isTradChineseLocale', isZhTw);
    HarmonyRuntimeHolder.setSystemLanguage(nextLocale, notifyWeb && nextLocale !== prevLocale);
    const win = HarmonyRuntimeHolder.getMainWindow();
    if (win && (deviceInfo.deviceType === '2in1' || deviceInfo.deviceType === 'tablet')) {
      try {
        const title = isEn ? 'ClearDiff' : isZhTw ? '明鏡比對 ClearDiff' : '明镜比对 ClearDiff';
        win.setWindowTitle(title).catch(() => {});
      } catch {
        // ignore unsupported window title update
      }
    }
  }

  private appendSafeUris(candidate: Object | undefined, out: string[], seen: Set<string>): void {
    if (!candidate) return;
    if (typeof candidate === 'string') {
      const trimmed = candidate.trim();
      if (HarmonyRuntimeHolder.isSafeExternalFileUri(trimmed) && !seen.has(trimmed) && out.length < MAX_INCOMING_URIS) {
        seen.add(trimmed);
        out.push(trimmed);
      }
      return;
    }
    if (Array.isArray(candidate)) {
      for (let i = 0; i < candidate.length; i++) {
        const item: Object = candidate[i];
        if (typeof item === 'string') {
          const trimmed = item.trim();
          if (HarmonyRuntimeHolder.isSafeExternalFileUri(trimmed) && !seen.has(trimmed) && out.length < MAX_INCOMING_URIS) {
            seen.add(trimmed);
            out.push(trimmed);
          }
        }
      }
    }
  }

  private captureIncomingWant(want: Want, notifyWhenReady: boolean): boolean {
    const uris: string[] = [];
    const seen = new Set<string>();
    let menuHandler = '';

    if (want && want.parameters) {
      const params = want.parameters;
      const rawHandler = params['menuHandler'];
      if (typeof rawHandler === 'string') {
        menuHandler = rawHandler.trim();
      }
      this.appendSafeUris(params['uriList'], uris, seen);
      this.appendSafeUris(params['fileUris'], uris, seen);
      this.appendSafeUris(params['uris'], uris, seen);
      this.appendSafeUris(params['ability.params.stream'], uris, seen);
      this.appendSafeUris(params['fileUri'], uris, seen);
      if (uris.length === 0 && menuHandler) {
        const paramKeys = Object.keys(params);
        for (let i = 0; i < paramKeys.length; i++) {
          this.appendSafeUris(params[paramKeys[i]], uris, seen);
        }
      }
    }
    if (want && typeof want.uri === 'string') {
      this.appendSafeUris(want.uri, uris, seen);
    }

    if (uris.length > 0) {
      HarmonyRuntimeHolder.setPendingOpenPayload(uris, menuHandler);
      hilog.info(DOMAIN, TAG, 'Captured %{public}d incoming URI(s), handler=%{public}s', uris.length, menuHandler || 'open');
      if (notifyWhenReady) {
        HarmonyRuntimeHolder.notifyOpenFile();
      }
      return true;
    }

    // 兼容系统「分享」(Share Kit / ohos.want.action.sendData) 多文件夹/多文件传入
    if (want && want.action === 'ohos.want.action.sendData') {
      systemShare.getSharedData(want).then((sharedData: systemShare.SharedData) => {
        const records = sharedData.getRecords();
        const sharedUris: string[] = [];
        const sharedSeen = new Set<string>();
        for (let i = 0; i < records.length; i++) {
          const recUri = records[i].uri;
          if (typeof recUri === 'string') {
            this.appendSafeUris(recUri, sharedUris, sharedSeen);
          }
        }
        if (sharedUris.length > 0) {
          HarmonyRuntimeHolder.setPendingOpenPayload(sharedUris, 'shareCompare');
          hilog.info(DOMAIN, TAG, 'Captured %{public}d ShareKit URI(s)', sharedUris.length);
          HarmonyRuntimeHolder.notifyOpenFile();
        }
      }).catch((err: Error) => {
        hilog.warn(DOMAIN, TAG, 'getSharedData skipped: %{private}s', String(err));
      });
    }
    return false;
  }

  onCreate(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    HarmonyRuntimeHolder.setContext(this.context);
    this.syncColorMode(this.context.config?.colorMode);
    this.syncLocale(this.context.config?.language);
    this.captureIncomingWant(want, false);
    hilog.info(DOMAIN, TAG, 'ClearDiff EntryAbility onCreate (deviceType=%{public}s)', deviceInfo.deviceType);
  }

  onNewWant(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    this.captureIncomingWant(want, true);
    hilog.info(DOMAIN, TAG, 'ClearDiff EntryAbility onNewWant');
  }

  onConfigurationUpdate(newConfig: Configuration): void {
    if (newConfig.colorMode !== undefined) {
      this.syncColorMode(newConfig.colorMode);
    }
    if (typeof newConfig.language === 'string' && newConfig.language.trim()) {
      this.syncLocale(newConfig.language, true);
    }
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    windowStage.getMainWindow().then((win: window.Window) => {
      HarmonyRuntimeHolder.setMainWindow(win);
      try {
        win.setWindowBackgroundColor(HarmonyRuntimeHolder.getSystemDarkMode() ? '#1E1F22' : '#F4F6F9');
        if (deviceInfo.deviceType === '2in1' || deviceInfo.deviceType === 'tablet') {
          const sysLang = HarmonyRuntimeHolder.getSystemLanguage().toLowerCase().replace(/_/g, '-');
          const isZhTw =
            sysLang === 'zh-tw' ||
            sysLang.startsWith('zh-tw-') ||
            sysLang.startsWith('zh-hk') ||
            sysLang.startsWith('zh-mo') ||
            sysLang.includes('hant');
          const isZh = sysLang === 'zh' || sysLang.startsWith('zh-');
          const initialTitle = !isZh
            ? 'ClearDiff'
            : isZhTw
              ? '明鏡比對 ClearDiff'
              : '明镜比对 ClearDiff';
          win.setWindowTitle(initialTitle).catch(() => {});
        }
        if (deviceInfo.deviceType === '2in1') {
          let targetW = 1360;
          let targetH = 860;
          let minW = 800;
          let minH = 560;
          let maxW = 0;
          let maxH = 0;
          let shouldMaximize = false;
          try {
            const disp = display.getDefaultDisplaySync();
            const density = disp.densityPixels > 0 ? disp.densityPixels : 1;
            maxW = Math.floor(disp.width * 0.96);
            maxH = Math.floor(disp.height * 0.94);
            minW = Math.round(800 * density);
            minH = Math.round(560 * density);
            const scaledW = Math.round(1360 * density);
            const scaledH = Math.round(860 * density);
            targetW = maxW > 0 ? Math.min(scaledW, Math.floor(disp.width * 0.92)) : scaledW;
            targetH = maxH > 0 ? Math.min(scaledH, Math.floor(disp.height * 0.90)) : scaledH;
          } catch {
            // Fallback to default dimensions if display metrics are unavailable
          }
          const savedState = HarmonyRuntimeHolder.readWindowState();
          if (savedState) {
            targetW = maxW > 0 ? Math.max(minW, Math.min(savedState.width, maxW)) : Math.max(minW, savedState.width);
            targetH = maxH > 0 ? Math.max(minH, Math.min(savedState.height, maxH)) : Math.max(minH, savedState.height);
            shouldMaximize = savedState.maximized;
          }
          this.lastNormalWidth = targetW;
          this.lastNormalHeight = targetH;
          this.isWindowMaximized = shouldMaximize;
          this.restoringWindowState = true;
          win.resize(targetW, targetH).then((): Promise<void> => {
            if (shouldMaximize) {
              return win.maximize();
            }
            return Promise.resolve();
          }).catch(() => {
            // Ignore resize/maximize failure on restricted window states
          }).finally(() => {
            this.restoringWindowState = false;
            try {
              this.isWindowMaximized = win.getWindowStatus() === window.WindowStatusType.MAXIMIZE;
            } catch {
              // ignore unsupported status query
            }
          });

          try {
            win.on('windowSizeChange', (size: window.Size) => {
              if (this.restoringWindowState || this.isWindowMaximized) {
                return;
              }
              let status: window.WindowStatusType = window.WindowStatusType.UNDEFINED;
              try {
                status = win.getWindowStatus();
              } catch {
                return;
              }
              if (
                status === window.WindowStatusType.FLOATING &&
                size.width >= 600 &&
                size.height >= 400
              ) {
                this.lastNormalWidth = size.width;
                this.lastNormalHeight = size.height;
                this.scheduleSaveWindowState();
              }
            });
          } catch {
            // ignore unsupported windowSizeChange
          }
          try {
            win.on('windowStatusChange', (status: window.WindowStatusType) => {
              if (this.restoringWindowState) {
                return;
              }
              const nextMax = status === window.WindowStatusType.MAXIMIZE;
              if (this.isWindowMaximized !== nextMax) {
                this.isWindowMaximized = nextMax;
                this.scheduleSaveWindowState();
              }
            });
          } catch {
            // ignore unsupported windowStatusChange
          }
          try {
            win.on('windowWillClose', async (): Promise<boolean> => {
              if (!HarmonyRuntimeHolder.getHasUnsavedChanges() || !HarmonyRuntimeHolder.isWebCloseHandlerLive()) {
                return false;
              }
              HarmonyRuntimeHolder.notifyWindowCloseRequested();
              return true;
            });
          } catch {
            // ignore unsupported windowWillClose
          }
        }
      } catch {
        // Ignore restricted window sizing
      }
    }).catch(() => {});

    windowStage.loadContent('pages/Index', (err) => {
      if (err.code) {
        hilog.error(DOMAIN, TAG, 'Failed to load Index: %{public}d', err.code);
      }
    });
  }

  onWindowStageDestroy(): void {
    if (this.windowStateSaveTimer !== -1) {
      this.clearWindowStateTimer();
      this.flushWindowState();
    }
    const win = HarmonyRuntimeHolder.getMainWindow();
    if (win) {
      try {
        win.off('windowSizeChange');
      } catch {
        // ignore
      }
      try {
        win.off('windowStatusChange');
      } catch {
        // ignore
      }
      try {
        win.off('windowWillClose');
      } catch {
        // ignore
      }
    }
    HarmonyRuntimeHolder.setMainWindow(null);
  }

  onDestroy(): void {
    HarmonyRuntimeHolder.clearRuntimeRefs();
    hilog.info(DOMAIN, TAG, 'ClearDiff EntryAbility onDestroy');
  }
}
