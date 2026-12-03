import { AbilityConstant, Configuration, ConfigurationConstant, UIAbility, Want } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { systemShare } from '@kit.ShareKit';
import { display, window } from '@kit.ArkUI';
import { HarmonyRuntimeHolder } from '../bridge/HarmonyBridge';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffAbility';
const MAX_INCOMING_URIS = 8;

export default class EntryAbility extends UIAbility {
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

  private syncLocale(language: string | undefined): void {
    const lang = typeof language === 'string' && language.trim() ? language.trim() : 'zh-CN';
    const isEn = lang.toLowerCase().startsWith('en');
    AppStorage.setOrCreate<boolean>('isEnglishLocale', isEn);
    HarmonyRuntimeHolder.setSystemLanguage(isEn ? 'en-US' : 'zh-CN');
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
    this.syncColorMode(newConfig.colorMode);
    this.syncLocale(newConfig.language);
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    windowStage.getMainWindow().then((win: window.Window) => {
      HarmonyRuntimeHolder.setMainWindow(win);
      try {
        win.setWindowBackgroundColor(HarmonyRuntimeHolder.getSystemDarkMode() ? '#1E1F22' : '#F4F6F9');
        if (deviceInfo.deviceType === '2in1' || deviceInfo.deviceType === 'tablet') {
          win.setWindowTitle('明镜比对 ClearDiff').catch(() => {});
        }
        if (deviceInfo.deviceType === '2in1') {
          let targetW = 1360;
          let targetH = 860;
          try {
            const disp = display.getDefaultDisplaySync();
            const density = disp.densityPixels > 0 ? disp.densityPixels : 1;
            const maxW = Math.floor(disp.width * 0.92);
            const maxH = Math.floor(disp.height * 0.90);
            const scaledW = Math.round(1360 * density);
            const scaledH = Math.round(860 * density);
            targetW = maxW > 0 ? Math.min(scaledW, maxW) : scaledW;
            targetH = maxH > 0 ? Math.min(scaledH, maxH) : scaledH;
          } catch {
            // Fallback to default dimensions if display metrics are unavailable
          }
          win.resize(targetW, targetH).catch(() => {});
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
    HarmonyRuntimeHolder.setMainWindow(null);
  }

  onDestroy(): void {
    HarmonyRuntimeHolder.clearRuntimeRefs();
    hilog.info(DOMAIN, TAG, 'ClearDiff EntryAbility onDestroy');
  }
}
