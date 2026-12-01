import { AbilityConstant, UIAbility, Want } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { window } from '@kit.ArkUI';
import { HarmonyRuntimeHolder } from '../bridge/HarmonyBridge';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffAbility';

export default class EntryAbility extends UIAbility {
  onCreate(_want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    HarmonyRuntimeHolder.setContext(this.context);
    hilog.info(DOMAIN, TAG, 'ClearDiff HarmonyOS EntryAbility onCreate (deviceType=%{public}s)', deviceInfo.deviceType);
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    windowStage.getMainWindow().then((win: window.Window) => {
      HarmonyRuntimeHolder.setMainWindow(win);
      try {
        if (deviceInfo.deviceType === '2in1' || deviceInfo.deviceType === 'tablet') {
          win.setWindowTitle('明镜比对 ClearDiff').catch(() => {});
        }
        if (deviceInfo.deviceType === '2in1') {
          win.resize(1400, 900).catch(() => {});
        }
      } catch {
        // Ignore restricted window sizing
      }
    }).catch(() => {});

    windowStage.loadContent('pages/Index', (err) => {
      if (err.code) {
        hilog.error(DOMAIN, TAG, 'Failed to load Index: %{public}s', JSON.stringify(err));
      }
    });
  }

  onWindowStageDestroy(): void {
    HarmonyRuntimeHolder.setMainWindow(null);
  }

  onDestroy(): void {
    HarmonyRuntimeHolder.setMainWindow(null);
    HarmonyRuntimeHolder.setContext(null);
  }
}
