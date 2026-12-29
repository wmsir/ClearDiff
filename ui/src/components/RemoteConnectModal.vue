<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue';
import { formatLocaleDateTime, localizeDisplayText, t, tr } from '../i18n';
import { appConfirm, appPrompt } from '../composables/useAppDialog';
import { formatUserError } from '../utils/errors';
import { formatBytes } from '../utils/format';
import {
  deleteRemoteProfile,
  getEnterprisePolicy,
  importSshKnownHosts,
  isHarmonyRuntime,
  listRemoteDir,
  listRemoteProfiles,
  loadAwsProfile,
  parseSshConfig,
  pickFile,
  pickFolder,
  refreshCloudOAuthToken,
  saveRemoteProfile,
  startCloudOAuthLogin,
  syncRemoteToRemote,
  testRemoteProfile,
  writeClipboardText,
} from '../api/ipc';
import type {
  EffectivePolicyDto,
  KnownHostEntry,
  RemoteEntry,
  RemoteProfile,
  RemoteProtocol,
  RemoteSecret,
  RemoteSyncDirection,
  RemoteToRemoteSyncResult,
} from '../api/types';

const props = defineProps<{
  open: boolean;
  enterprisePolicy?: EffectivePolicyDto | null;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'open-remote-compare', leftPath: string, rightPath: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const CLOUD_PROTOCOLS: readonly RemoteProtocol[] = [
  'oneDrive',
  'dropbox',
  'googleDrive',
  'aliyunDrive',
  'baiduNetdisk',
];

const HARMONY_SUPPORTED_PROTOCOLS: readonly RemoteProtocol[] = [
  'webdav',
  ...CLOUD_PROTOCOLS,
];

function isCloudProtocol(proto: RemoteProtocol): boolean {
  return CLOUD_PROTOCOLS.includes(proto);
}

function isHarmonySupportedProtocol(proto: RemoteProtocol): boolean {
  return HARMONY_SUPPORTED_PROTOCOLS.includes(proto);
}

const isHarmony = computed(() => isHarmonyRuntime());

function protocolDisplayLabel(proto: RemoteProtocol): string {
  switch (proto) {
    case 'oneDrive':
      return t('remote.cloud.oneDrive');
    case 'dropbox':
      return t('remote.cloud.dropbox');
    case 'googleDrive':
      return t('remote.cloud.googleDrive');
    case 'aliyunDrive':
      return t('remote.cloud.aliyunDrive');
    case 'baiduNetdisk':
      return t('remote.cloud.baiduNetdisk');
    case 'smb':
      return 'SMB';
    case 'svn':
      return 'SVN';
    default:
      return proto.toUpperCase();
  }
}

const fetchedPolicy = shallowRef<EffectivePolicyDto | null>(null);
const effectivePolicy = computed(() => props.enterprisePolicy ?? fetchedPolicy.value);
const cloudDrivesDisabled = computed(() => Boolean(effectivePolicy.value?.disableCloudDrives));

const activeTab = ref<'profiles' | 'r2r'>('profiles');
const profiles = ref<RemoteProfile[]>([]);
const loading = ref(false);
const saving = ref(false);
const testing = ref(false);

const r2rSourceId = ref('');
const r2rSourceSub = ref('');
const r2rTargetId = ref('');
const r2rTargetSub = ref('');
const r2rDirection = ref<RemoteSyncDirection>('leftToRight');
const r2rDryRun = ref(true);
const r2rBusy = ref(false);
const r2rResult = shallowRef<RemoteToRemoteSyncResult | null>(null);

function makeBlankProfile(): RemoteProfile {
  const defaultHarmony = isHarmonyRuntime();
  return {
    id: '',
    name: '',
    protocol: defaultHarmony ? 'webdav' : 'sftp',
    host: '',
    port: defaultHarmony ? 443 : 22,
    username: '',
    basePath: '',
    bucket: '',
    region: 'us-east-1',
    useTls: true,
    pathStyle: true,
    privateKeyPath: '',
    hostFingerprint: '',
    hasSecret: false,
    driveId: '',
    apiEndpoint: '',
    oauthClientId: '',
    sshProxyJump: '',
    sshUseAgent: false,
  };
}

function makeBlankSecret(): RemoteSecret {
  return {
    password: '',
    privateKeyPassphrase: '',
    sessionToken: '',
    accessToken: '',
    refreshToken: '',
    tokenExpiresAtMs: null,
    oauthClientId: '',
    oauthClientSecret: '',
    oauthTokenEndpoint: '',
  };
}

const form = ref<RemoteProfile>(makeBlankProfile());
const secretForm = ref<RemoteSecret>(makeBlankSecret());
const isCloud = computed(() => isCloudProtocol(form.value.protocol));
const isCurrentProtocolDesktopOnly = computed(
  () => isHarmony.value && !isHarmonySupportedProtocol(form.value.protocol),
);
const r2rEligibleProfiles = computed(() =>
  cloudDrivesDisabled.value
    ? profiles.value.filter((p) => !isCloudProtocol(p.protocol))
    : profiles.value,
);

// SSH Config / Known Hosts import state
const sshConfigAlias = ref('');
const sshProxyJumpHint = ref('');
const sshImportBusy = ref(false);
const knownHosts = shallowRef<KnownHostEntry[]>([]);

// AWS Profile import state
const awsProfileInput = ref('default');
const awsImportBusy = ref(false);

// Cloud OAuth 2.0 PKCE state
const oauthScopesInput = ref('');
const oauthBusy = ref(false);
const oauthRefreshBusy = ref(false);

// Remote Directory Browser Drawer state
const dirBrowserOpen = ref(false);
const dirBrowserProfileId = ref('');
const dirBrowserProfileName = ref('');
const dirBrowserPath = ref('');
const dirBrowserLoading = ref(false);
const dirBrowserError = ref('');
const dirBrowserEntries = shallowRef<RemoteEntry[]>([]);

const dirBrowserBreadcrumbs = computed(() => {
  const raw = dirBrowserPath.value.replace(/^\/+|\/+$/g, '');
  if (!raw) return [];
  const segs = raw.split('/').filter(Boolean);
  return segs.map((name, idx) => ({
    name,
    path: segs.slice(0, idx + 1).join('/'),
  }));
});

const sortedDirEntries = computed(() => {
  const list = [...dirBrowserEntries.value];
  return list.sort((a, b) => {
    if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
    return a.relPath.localeCompare(b.relPath);
  });
});

function entryDisplayName(relPath: string): string {
  const cleaned = relPath.replace(/\/+$/, '');
  const parts = cleaned.split('/');
  return parts[parts.length - 1] || cleaned;
}

function joinBrowserPath(base: string, rel: string): string {
  const cleanRel = rel.replace(/^\/+/, '');
  const cleanBase = base.replace(/^\/+|\/+$/g, '');
  if (!cleanBase) return cleanRel;
  if (cleanRel === cleanBase || cleanRel.startsWith(`${cleanBase}/`)) return cleanRel;
  return `${cleanBase}/${cleanRel}`;
}

async function openRemoteDirBrowser(profileId?: string, profileName?: string) {
  const pid = (profileId || form.value.id || '').trim();
  if (!pid) {
    emit('notify', tr('请先保存当前连接配置后再浏览远程目录', 'Save the profile first before browsing remote directories'), 'info');
    return;
  }
  const matched = profiles.value.find((p) => p.id === pid);
  if (matched && form.value.id !== pid) {
    selectProfile(matched);
  }
  dirBrowserProfileId.value = pid;
  dirBrowserProfileName.value = profileName || matched?.name || pid;
  dirBrowserPath.value = '';
  dirBrowserOpen.value = true;
  await loadRemoteDirLevel('');
}

async function loadRemoteDirLevel(subPath: string) {
  if (!dirBrowserProfileId.value) return;
  dirBrowserLoading.value = true;
  dirBrowserError.value = '';
  const cleanSub = subPath.replace(/^\/+|\/+$/g, '');
  dirBrowserPath.value = cleanSub;
  try {
    const items = await listRemoteDir(dirBrowserProfileId.value, cleanSub, 1);
    dirBrowserEntries.value = Array.isArray(items) ? items : [];
  } catch (err) {
    dirBrowserEntries.value = [];
    dirBrowserError.value = localizeDisplayText(formatUserError(err));
  } finally {
    dirBrowserLoading.value = false;
  }
}

function navigateDirBrowserUp() {
  const crumbs = dirBrowserBreadcrumbs.value;
  if (crumbs.length <= 1) {
    void loadRemoteDirLevel('');
  } else {
    void loadRemoteDirLevel(crumbs[crumbs.length - 2].path);
  }
}

function applyPickedRemoteDir(subPath: string) {
  const normalized = subPath.replace(/^\/+|\/+$/g, '');
  form.value.basePath = normalized ? `/${normalized}` : '/';
  emit(
    'notify',
    `${tr('已选用远程路径', 'Selected remote path')}: ${form.value.basePath}`,
    'success',
  );
  dirBrowserOpen.value = false;
}

async function handleImportSshConfig() {
  if (sshImportBusy.value) return;
  let hostQuery = sshConfigAlias.value.trim() || form.value.host.trim();
  if (!hostQuery) {
    const entered = await appPrompt(
      tr('请输入 ~/.ssh/config 中的 Host 别名', 'Enter the Host alias from ~/.ssh/config'),
      {
        title: tr('导入 ~/.ssh/config', 'Import ~/.ssh/config'),
        placeholder: 'prod-server',
      },
    );
    if (!entered || !entered.trim()) return;
    hostQuery = entered.trim();
    sshConfigAlias.value = hostQuery;
  }
  sshImportBusy.value = true;
  try {
    const hint = await parseSshConfig(hostQuery);
    if (!hint) {
      emit('notify', tr('未在 ~/.ssh/config 中找到匹配的主机配置', 'No matching host found in ~/.ssh/config'), 'info');
      return;
    }
    if (hint.hostname) form.value.host = hint.hostname;
    if (hint.port && hint.port > 0) form.value.port = hint.port;
    if (hint.user) form.value.username = hint.user;
    if (hint.identityFile) form.value.privateKeyPath = hint.identityFile;
    if (hint.proxyJump) form.value.sshProxyJump = hint.proxyJump;
    if (!form.value.name.trim()) form.value.name = hint.hostAlias || hostQuery;
    sshProxyJumpHint.value = hint.proxyJump || '';
    const extra = hint.proxyJump ? ` (ProxyJump: ${hint.proxyJump})` : '';
    emit(
      'notify',
      `${tr('已从 ~/.ssh/config 自动填入连接信息', 'Auto-filled connection details from ~/.ssh/config')}${extra}`,
      'success',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(formatUserError(err)), 'error');
  } finally {
    sshImportBusy.value = false;
  }
}

async function handleImportKnownHosts() {
  if (sshImportBusy.value) return;
  sshImportBusy.value = true;
  try {
    const entries = await importSshKnownHosts();
    knownHosts.value = Array.isArray(entries) ? entries : [];
    const curHost = form.value.host.trim().toLowerCase();
    if (curHost && knownHosts.value.length > 0 && !form.value.hostFingerprint) {
      const matched = knownHosts.value.find(
        (k) =>
          k.hostPattern.toLowerCase() === curHost ||
          k.hostPattern.toLowerCase().split(',').some((p) => p.trim() === curHost),
      );
      if (matched?.fingerprintSha256) {
        form.value.hostFingerprint = matched.fingerprintSha256;
      }
    }
    emit(
      'notify',
      `${tr('已导入 known_hosts 条目', 'Imported known_hosts entries')}: ${knownHosts.value.length}`,
      knownHosts.value.length > 0 ? 'success' : 'info',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(formatUserError(err)), 'error');
  } finally {
    sshImportBusy.value = false;
  }
}

function applyKnownHostEntry(ev: Event) {
  const idxStr = (ev.target as HTMLSelectElement).value;
  const idx = Number(idxStr);
  if (!Number.isFinite(idx) || idx < 0 || idx >= knownHosts.value.length) return;
  const entry = knownHosts.value[idx];
  if (!entry) return;
  if (!entry.isHashed && entry.hostPattern) {
    form.value.host = entry.hostPattern.split(',')[0].replace(/^\[|\](:\d+)?$/g, '');
  }
  if (entry.port && entry.port > 0) form.value.port = entry.port;
  form.value.hostFingerprint = entry.fingerprintSha256;
}

async function handleLoadAwsProfile() {
  if (awsImportBusy.value) return;
  const profileName = awsProfileInput.value.trim() || 'default';
  awsImportBusy.value = true;
  try {
    const creds = await loadAwsProfile(profileName);
    if (!creds) {
      emit('notify', tr('未找到对应的 AWS 配置档案', 'AWS profile not found'), 'info');
      return;
    }
    if (creds.region) form.value.region = creds.region;
    if (creds.accessKeyId) form.value.username = creds.accessKeyId;
    if (creds.secretAccessKey) secretForm.value.password = creds.secretAccessKey;
    secretForm.value.sessionToken = creds.sessionToken || '';
    if (creds.endpointUrl) form.value.host = creds.endpointUrl;
    if (!form.value.name.trim()) form.value.name = `AWS ${creds.profile}`;
    emit(
      'notify',
      `${tr('已载入 AWS 配置档案', 'Loaded AWS profile')}: ${creds.profile}`,
      'success',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(formatUserError(err)), 'error');
  } finally {
    awsImportBusy.value = false;
  }
}

async function handleCloudOAuthLogin() {
  if (oauthBusy.value || !isCloud.value) return;
  const clientId = (form.value.oauthClientId || secretForm.value.oauthClientId || '').trim();
  if (!clientId) {
    emit(
      'notify',
      tr('请先填写对应云盘应用的 OAuth Client ID', 'Please enter your OAuth Client ID first'),
      'error',
    );
    return;
  }
  oauthBusy.value = true;
  try {
    const scopes = oauthScopesInput.value
      .split(/[\s,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const tokens = await startCloudOAuthLogin({
      provider: form.value.protocol,
      clientId,
      clientSecret: secretForm.value.oauthClientSecret?.trim() || null,
      scopes: scopes.length > 0 ? scopes : undefined,
      tokenEndpointOverride: secretForm.value.oauthTokenEndpoint?.trim() || null,
    });
    form.value.oauthClientId = clientId;
    secretForm.value.oauthClientId = clientId;
    secretForm.value.accessToken = tokens.accessToken;
    if (tokens.refreshToken) {
      secretForm.value.refreshToken = tokens.refreshToken;
    }
    secretForm.value.tokenExpiresAtMs = tokens.expiresAtMs ?? null;
    emit(
      'notify',
      tr('浏览器 OAuth 授权登录成功，已自动填入访问令牌与刷新令牌', 'Browser OAuth sign-in succeeded; access and refresh tokens filled automatically'),
      'success',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(formatUserError(err)), 'error');
  } finally {
    oauthBusy.value = false;
  }
}

async function handleCloudOAuthRefresh() {
  if (oauthRefreshBusy.value || !isCloud.value) return;
  const clientId = (form.value.oauthClientId || secretForm.value.oauthClientId || '').trim();
  const refreshToken = (secretForm.value.refreshToken || '').trim();
  if (!clientId || !refreshToken) {
    emit(
      'notify',
      tr('刷新令牌需要 OAuth Client ID 与 Refresh Token', 'OAuth Client ID and Refresh Token are required to refresh'),
      'error',
    );
    return;
  }
  oauthRefreshBusy.value = true;
  try {
    const tokens = await refreshCloudOAuthToken(
      form.value.protocol,
      clientId,
      refreshToken,
      secretForm.value.oauthClientSecret?.trim() || null,
      secretForm.value.oauthTokenEndpoint?.trim() || null,
    );
    secretForm.value.accessToken = tokens.accessToken;
    if (tokens.refreshToken) {
      secretForm.value.refreshToken = tokens.refreshToken;
    }
    secretForm.value.tokenExpiresAtMs = tokens.expiresAtMs ?? null;
    emit(
      'notify',
      tr('OAuth 访问令牌已刷新', 'OAuth access token refreshed'),
      'success',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(formatUserError(err)), 'error');
  } finally {
    oauthRefreshBusy.value = false;
  }
}

async function refreshProfiles() {
  loading.value = true;
  try {
    const list = await listRemoteProfiles();
    profiles.value = Array.isArray(list) ? list : [];
    const eligible = r2rEligibleProfiles.value;
    if (eligible.length >= 1 && !eligible.some((p) => p.id === r2rSourceId.value)) {
      r2rSourceId.value = eligible[0].id;
    }
    if (eligible.length >= 2 && !eligible.some((p) => p.id === r2rTargetId.value)) {
      r2rTargetId.value = eligible[1].id;
    } else if (eligible.length === 1 && !r2rTargetId.value) {
      r2rTargetId.value = eligible[0].id;
    }
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    loading.value = false;
  }
}

watch(
  () => props.open,
  async (val) => {
    if (!val) return;
    if (!props.enterprisePolicy) {
      fetchedPolicy.value = await getEnterprisePolicy().catch(() => null);
    }
    if (cloudDrivesDisabled.value && isCloudProtocol(form.value.protocol)) {
      onProtocolChange(isHarmony.value ? 'webdav' : 'sftp');
    } else if (isHarmony.value && !form.value.id && !isHarmonySupportedProtocol(form.value.protocol)) {
      onProtocolChange('webdav');
    }
    void refreshProfiles();
  },
  { immediate: true },
);

watch(cloudDrivesDisabled, (blocked) => {
  if (blocked && isCloudProtocol(form.value.protocol)) {
    onProtocolChange(isHarmony.value ? 'webdav' : 'sftp');
  }
});

function selectProfile(p: RemoteProfile) {
  form.value = {
    ...makeBlankProfile(),
    ...p,
    driveId: p.driveId ?? '',
    apiEndpoint: p.apiEndpoint ?? '',
    oauthClientId: p.oauthClientId ?? '',
    sshProxyJump: p.sshProxyJump ?? '',
    sshUseAgent: Boolean(p.sshUseAgent),
  };
  secretForm.value = {
    ...makeBlankSecret(),
    oauthClientId: p.oauthClientId ?? '',
  };
  sshProxyJumpHint.value = '';
  if (dirBrowserOpen.value && dirBrowserProfileId.value !== p.id) {
    dirBrowserOpen.value = false;
  }
}

function resetNew() {
  form.value = makeBlankProfile();
  secretForm.value = makeBlankSecret();
  sshProxyJumpHint.value = '';
  dirBrowserOpen.value = false;
}

function onProtocolChange(proto: RemoteProtocol) {
  if (cloudDrivesDisabled.value && isCloudProtocol(proto)) {
    const fallback: RemoteProtocol = isHarmony.value ? 'webdav' : 'sftp';
    form.value.protocol = fallback;
    form.value.port = fallback === 'webdav' ? 443 : 22;
    form.value.useTls = true;
    return;
  }
  form.value.protocol = proto;
  sshProxyJumpHint.value = '';
  if (proto === 'ftp' || proto === 'ftps') {
    form.value.port = 21;
    form.value.useTls = proto === 'ftps';
  } else if (proto === 'sftp') {
    form.value.port = 22;
    form.value.useTls = true;
  } else if (proto === 'smb') {
    form.value.port = 445;
    form.value.useTls = false;
  } else if (proto === 'svn') {
    form.value.port = 3690;
    form.value.useTls = false;
  } else {
    form.value.port = 443;
    form.value.useTls = true;
  }
}

async function browseSshKey() {
  const picked = await pickFile(t('remoteSshKeyLabel'));
  if (picked) form.value.privateKeyPath = picked;
}

async function handleSave() {
  if (isCurrentProtocolDesktopOnly.value) {
    emit(
      'notify',
      tr(
        '当前协议仅支持桌面客户端；鸿蒙 PC 请选用 WebDAV 或 5 大云盘协议。',
        'This protocol requires the desktop client; on HarmonyOS PC please use WebDAV or one of the 5 Cloud Drives.',
      ),
      'info',
    );
    return;
  }
  saving.value = true;
  try {
    const payload: RemoteProfile = {
      ...form.value,
      sshProxyJump: (form.value.sshProxyJump ?? '').trim(),
      sshUseAgent: Boolean(form.value.sshUseAgent),
    };
    const saved = await saveRemoteProfile(payload, secretForm.value);
    form.value = {
      ...makeBlankProfile(),
      ...saved,
      driveId: saved.driveId ?? '',
      apiEndpoint: saved.apiEndpoint ?? '',
      oauthClientId: saved.oauthClientId ?? '',
      sshProxyJump: saved.sshProxyJump ?? '',
      sshUseAgent: Boolean(saved.sshUseAgent),
    };
    secretForm.value = makeBlankSecret();
    await refreshProfiles();
    emit('notify', t('remoteSavedOk'), 'success');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    saving.value = false;
  }
}

async function handleRunR2rSync() {
  if (r2rBusy.value || !r2rSourceId.value || !r2rTargetId.value) return;
  r2rBusy.value = true;
  r2rResult.value = null;
  try {
    const res = await syncRemoteToRemote(
      r2rSourceId.value,
      r2rSourceSub.value.trim(),
      r2rTargetId.value,
      r2rTargetSub.value.trim(),
      r2rDirection.value,
      r2rDryRun.value,
      true,
    );
    r2rResult.value = res;
    const summaryMsg = t('remote.cloud.r2rDone', {
      transferred: res.filesTransferred,
      skipped: res.filesSkippedResumed,
      failed: res.errors.length,
    });
    emit('notify', summaryMsg, res.errors.length > 0 ? 'error' : 'success');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    r2rBusy.value = false;
  }
}

async function handleTest() {
  if (isCurrentProtocolDesktopOnly.value) {
    emit(
      'notify',
      tr(
        '当前协议仅支持桌面客户端；鸿蒙 PC 请选用 WebDAV 或 5 大云盘协议。',
        'This protocol requires the desktop client; on HarmonyOS PC please use WebDAV or one of the 5 Cloud Drives.',
      ),
      'info',
    );
    return;
  }
  testing.value = true;
  try {
    const payload: RemoteProfile = {
      ...form.value,
      sshProxyJump: (form.value.sshProxyJump ?? '').trim(),
      sshUseAgent: Boolean(form.value.sshUseAgent),
    };
    const res = await testRemoteProfile(payload, secretForm.value);
    emit('notify', res.summary, res.ok ? 'success' : 'error');
  } catch (err) {
    const raw = String(err);
    const untrustedMatch = raw.match(/\[CLEARDIFF_SFTP_UNTRUSTED_HOST\|([^|\]]+)\|([^|\]]+)\|([^|\]]+)\|([^|\]]+)\]/);
    if (untrustedMatch) {
      const [, host, port, alg, fp] = untrustedMatch;
      const ok = await appConfirm(
        t('msg.remote.sftpTrustPrompt', { host, port, alg, fp }),
        {
          title: tr('确认 SFTP 主机指纹 (TOFU)', 'Verify SFTP Host Key Fingerprint'),
          confirmText: tr('信任并记住指纹', 'Trust & Save Fingerprint'),
          cancelText: t('cancel'),
        },
      );
      if (ok) {
        form.value.hostFingerprint = fp;
        if (form.value.name.trim()) {
          try {
            const saved = await saveRemoteProfile(form.value, secretForm.value);
            form.value = {
              ...makeBlankProfile(),
              ...saved,
              driveId: saved.driveId ?? '',
              apiEndpoint: saved.apiEndpoint ?? '',
              oauthClientId: saved.oauthClientId ?? '',
              sshProxyJump: saved.sshProxyJump ?? '',
              sshUseAgent: Boolean(saved.sshUseAgent),
            };
            await refreshProfiles();
          } catch {
            // Still re-test with pinned fingerprint in memory even if profile wasn't saved yet
          }
        }
        testing.value = false;
        await handleTest();
        return;
      }
      emit('notify', tr('已取消连接（未信任未知 SFTP 主机指纹）', 'Connection cancelled (untrusted SFTP host key)'), 'info');
      return;
    }
    const mismatchMatch = raw.match(
      /\[CLEARDIFF_SFTP_HOST_KEY_MISMATCH\|([^|\]]+)\|([^|\]]+)\|([^|\]]+)\|([^|\]]+)\|([^|\]]+)\]/,
    );
    if (mismatchMatch) {
      const [, host, port, alg, expected, actual] = mismatchMatch;
      emit(
        'notify',
        t('msg.remote.sftpMitmWarning', { host, port, alg, expected, actual }),
        'error',
      );
      return;
    }
    emit('notify', formatUserError(err), 'error');
  } finally {
    testing.value = false;
  }
}

async function handleDelete(id: string) {
  const target = profiles.value.find((p) => p.id === id);
  const label = target?.name?.trim() || id;
  const ok = await appConfirm(
    t('msg.remote.deleteProfileConfirm', { label }),
    {
      title: t('remoteDeleteBtn'),
      confirmText: t('remoteDeleteBtn'),
      danger: true,
    },
  );
  if (!ok) return;
  try {
    await deleteRemoteProfile(id);
    if (form.value.id === id) resetNew();
    await refreshProfiles();
    emit('notify', t('remoteDeletedOk'), 'info');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

async function handleCompareWithLocal(profile: RemoteProfile, remoteOnRight: boolean) {
  const localDir = await pickFolder(t('folderCompare'));
  if (!localDir) return;
  const uri = `remote://${profile.id}`;
  if (remoteOnRight) {
    emit('open-remote-compare', localDir, uri);
  } else {
    emit('open-remote-compare', uri, localDir);
  }
  emit('close');
}

async function handleCopyUri(profile: RemoteProfile) {
  await writeClipboardText(`remote://${profile.id}`);
  emit('notify', `${t('remoteUriCopied')}: remote://${profile.id}`, 'success');
}
</script>

<template>
  <div v-if="open" class="cd-rem-mask" @mousedown.self="emit('close')">
    <div class="cd-rem-card" role="dialog" :aria-label="t('remoteConnectTitle')">
      <header class="cd-rem-head">
        <div>
          <h3>{{ t('remoteConnectTitle') }}</h3>
          <p class="cd-rem-sub">{{ t('remoteConnectSubtitle') }}</p>
        </div>
        <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="emit('close')">
          ✕
        </button>
      </header>

      <div class="cd-rem-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          class="cd-rem-tab"
          :class="{ active: activeTab === 'profiles' }"
          :aria-selected="activeTab === 'profiles'"
          data-testid="btn-remote-profiles-tab"
          @click="activeTab = 'profiles'"
        >
          {{ t('remoteSavedProfiles') }}
        </button>
        <button
          type="button"
          role="tab"
          class="cd-rem-tab"
          :class="{ active: activeTab === 'r2r' }"
          :aria-selected="activeTab === 'r2r'"
          data-testid="btn-r2r-sync-tab"
          @click="activeTab = 'r2r'"
        >
          {{ t('remote.cloud.r2rSync') }}
        </button>
      </div>

      <div v-if="activeTab === 'profiles'" class="cd-rem-body">
        <aside class="cd-rem-list">
          <div class="cd-rem-list-head">
            <strong>{{ t('remoteSavedProfiles') }}</strong>
            <button type="button" class="btn sm primary" @click="resetNew">
              + {{ t('remoteNewProfile') }}
            </button>
          </div>
          <div v-if="profiles.length === 0 && !loading" class="cd-rem-empty">
            {{ t('remoteNoProfiles') }}
          </div>
          <div
            v-for="p in profiles"
            :key="p.id"
            class="cd-rem-item"
            :class="{ active: form.id === p.id }"
            @click="selectProfile(p)"
          >
            <div class="cd-rem-item-top">
              <strong>{{ p.name }}</strong>
              <span class="stat-pill blue">{{ protocolDisplayLabel(p.protocol) }}</span>
            </div>
            <div class="cd-rem-item-meta mono">
              remote://{{ p.id }} ·
              {{
                isCloudProtocol(p.protocol)
                  ? p.driveId || p.apiEndpoint || p.basePath || '/'
                  : p.protocol === 's3'
                    ? p.bucket
                    : p.protocol === 'smb'
                      ? `${p.host}${p.bucket ? '/' + p.bucket : ''}`
                      : p.host
              }}
            </div>
            <div class="cd-rem-item-actions" @click.stop>
              <button
                type="button"
                class="btn sm primary"
                :disabled="(cloudDrivesDisabled && isCloudProtocol(p.protocol)) || (isHarmony && !isHarmonySupportedProtocol(p.protocol))"
                @click="handleCompareWithLocal(p, true)"
              >
                {{ t('remoteCompareLocalLeft') }}
              </button>
              <button
                type="button"
                class="btn sm"
                :disabled="(cloudDrivesDisabled && isCloudProtocol(p.protocol)) || (isHarmony && !isHarmonySupportedProtocol(p.protocol))"
                @click="handleCompareWithLocal(p, false)"
              >
                {{ t('remoteCompareLocalRight') }}
              </button>
              <button
                type="button"
                class="btn sm"
                :data-testid="`btn-browse-remote-${p.id}`"
                :disabled="(cloudDrivesDisabled && isCloudProtocol(p.protocol)) || (isHarmony && !isHarmonySupportedProtocol(p.protocol))"
                @click="openRemoteDirBrowser(p.id, p.name)"
              >
                {{ tr('浏览远程目录', 'Browse Remote Dir') }}
              </button>
              <button type="button" class="btn sm ghost" @click="handleCopyUri(p)">
                {{ t('remoteCopyUri') }}
              </button>
              <button type="button" class="btn sm danger" @click="handleDelete(p.id)">
                {{ t('remoteDeleteBtn') }}
              </button>
            </div>
          </div>
        </aside>

        <form class="cd-rem-form" @submit.prevent="handleSave">
          <div class="cd-rem-grid-2">
            <label class="cd-rem-field">
              <span>{{ t('remoteNameLabel') }}</span>
              <input v-model="form.name" required class="input" placeholder="Prod SFTP / Aliyun OSS" />
            </label>
            <label class="cd-rem-field">
              <span>{{ t('remoteProtocolLabel') }}</span>
              <select
                data-testid="remote-protocol-select"
                :value="form.protocol"
                class="select"
                @change="onProtocolChange(($event.target as HTMLSelectElement).value as RemoteProtocol)"
              >
                <option value="sftp">SFTP (SSH)</option>
                <option value="webdav">WebDAV (HTTP/HTTPS)</option>
                <option value="s3">S3 / OSS / COS / MinIO</option>
                <option value="smb">{{ tr('SMB / 局域网共享', 'SMB / Network Share') }}</option>
                <option value="svn">{{ tr('SVN 仓库 (只读)', 'Subversion / SVN (Read-Only)') }}</option>
                <option value="ftps">FTPS (Explicit TLS)</option>
                <option value="ftp">FTP</option>
                <template v-if="!cloudDrivesDisabled">
                  <option value="oneDrive">{{ t('remote.cloud.oneDrive') }}</option>
                  <option value="dropbox">{{ t('remote.cloud.dropbox') }}</option>
                  <option value="googleDrive">{{ t('remote.cloud.googleDrive') }}</option>
                  <option value="aliyunDrive">{{ t('remote.cloud.aliyunDrive') }}</option>
                  <option value="baiduNetdisk">{{ t('remote.cloud.baiduNetdisk') }}</option>
                </template>
              </select>
            </label>
          </div>

          <!-- HarmonyOS Desktop-Only Socket Protocol Notice -->
          <div
            v-if="isCurrentProtocolDesktopOnly"
            class="cd-rem-harmony-notice"
            data-testid="harmony-desktop-only-hint"
            role="status"
          >
            {{
              tr(
                '当前所选协议（SFTP / FTP / S3 / SMB / SVN）需要桌面客户端原生套接字支持；鸿蒙 PC 版已完整支持 WebDAV 与 5 大云盘（OneDrive、Dropbox、Google Drive、阿里云盘、百度网盘）的测试、保存与远程目录浏览。',
                'This protocol (SFTP / FTP / S3 / SMB / SVN) requires native desktop sockets. HarmonyOS PC supports WebDAV and all 5 Cloud Drives (OneDrive, Dropbox, Google Drive, Aliyun Drive, Baidu Netdisk) for testing, saving, and remote browsing.',
              )
            }}
          </div>

          <template v-if="isCloud">
            <!-- Cloud OAuth 2.0 PKCE Sign-In & Refresh Box -->
            <div class="cd-rem-helper-card" data-testid="cloud-oauth-panel">
              <div class="cd-rem-helper-head">
                <strong>{{ tr('浏览器 OAuth 2.0 授权登录', 'Browser OAuth 2.0 Sign-In') }}</strong>
                <span v-if="secretForm.tokenExpiresAtMs" class="stat-pill green">
                  {{ tr('有效期至', 'Expires') }}: {{ formatLocaleDateTime(secretForm.tokenExpiresAtMs) }}
                </span>
              </div>
              <div v-if="isHarmony" class="cd-rem-hint" data-testid="harmony-cloud-token-hint">
                {{
                  tr(
                    '鸿蒙 PC 版可直接在下方填入访问令牌（Access Token），通过原生 HTTP 通道完成云盘测试、保存与目录浏览。',
                    'On HarmonyOS PC, enter your Access Token below to test, save, and browse cloud drives directly via native HTTP.',
                  )
                }}
              </div>
              <div class="cd-rem-grid-2">
                <label class="cd-rem-field">
                  <span>{{ tr('OAuth Client ID', 'OAuth Client ID') }}</span>
                  <input
                    v-model="form.oauthClientId"
                    data-testid="remote-oauth-client-id"
                    class="input mono"
                    placeholder="app-client-id"
                  />
                </label>
                <label class="cd-rem-field">
                  <span>{{ tr('OAuth Client Secret（可选）', 'OAuth Client Secret (Optional)') }}</span>
                  <input
                    v-model="secretForm.oauthClientSecret"
                    data-testid="remote-oauth-client-secret"
                    type="password"
                    class="input mono"
                    placeholder="optional"
                  />
                </label>
              </div>
              <label class="cd-rem-field">
                <span>{{ tr('自定义 Scopes（留空使用云盘默认权限）', 'Custom Scopes (leave blank for defaults)') }}</span>
                <input
                  v-model="oauthScopesInput"
                  class="input mono"
                  placeholder="files.readwrite offline_access"
                />
              </label>
              <div class="cd-rem-helper-actions">
                <button
                  type="button"
                  class="btn sm primary"
                  data-testid="btn-cloud-oauth-login"
                  :disabled="oauthBusy"
                  @click="handleCloudOAuthLogin"
                >
                  {{ oauthBusy ? t('fbBusy') : tr('浏览器一键授权登录 (OAuth)', 'Sign in via Browser (OAuth)') }}
                </button>
                <button
                  v-if="secretForm.refreshToken"
                  type="button"
                  class="btn sm"
                  data-testid="btn-cloud-oauth-refresh"
                  :disabled="oauthRefreshBusy"
                  @click="handleCloudOAuthRefresh"
                >
                  {{ oauthRefreshBusy ? t('fbBusy') : tr('刷新令牌', 'Refresh Token') }}
                </button>
              </div>
            </div>

            <div class="cd-rem-grid-2">
              <label class="cd-rem-field">
                <span>{{ t('remote.cloud.accessToken') }}</span>
                <input
                  v-model="secretForm.accessToken"
                  data-testid="remote-cloud-access-token"
                  type="password"
                  class="input mono"
                  :placeholder="form.hasSecret ? '••••••••' : ''"
                />
              </label>
              <label class="cd-rem-field">
                <span>{{ tr('刷新令牌 (Refresh Token)', 'Refresh Token') }}</span>
                <input
                  v-model="secretForm.refreshToken"
                  data-testid="remote-cloud-refresh-token"
                  type="password"
                  class="input mono"
                  :placeholder="form.hasSecret ? '••••••••' : ''"
                />
              </label>
            </div>

            <div class="cd-rem-grid-2">
              <label class="cd-rem-field">
                <span>{{ t('remote.cloud.apiEndpoint') }}</span>
                <input
                  v-model="form.apiEndpoint"
                  data-testid="remote-cloud-api-endpoint"
                  class="input mono"
                  placeholder="https://..."
                />
              </label>
              <label class="cd-rem-field">
                <span>{{ t('remote.cloud.driveId') }}</span>
                <input
                  v-model="form.driveId"
                  data-testid="remote-cloud-drive-id"
                  class="input mono"
                />
              </label>
            </div>
          </template>

          <template v-else>
            <!-- SFTP Quick Import Bar (~/.ssh/config & known_hosts) -->
            <div v-if="form.protocol === 'sftp'" class="cd-rem-helper-card" data-testid="sftp-import-bar">
              <div class="cd-rem-helper-row">
                <input
                  v-model="sshConfigAlias"
                  class="input mono"
                  style="flex: 1"
                  :placeholder="tr('输入 ~/.ssh/config 主机别名（如 prod-web）', 'Host alias in ~/.ssh/config (e.g. prod-web)')"
                  @keydown.enter.prevent="handleImportSshConfig"
                />
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-import-ssh-config"
                  :disabled="sshImportBusy"
                  @click="handleImportSshConfig"
                >
                  {{ tr('导入 ~/.ssh/config', 'Import ~/.ssh/config') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-import-known-hosts"
                  :disabled="sshImportBusy"
                  @click="handleImportKnownHosts"
                >
                  {{ tr('导入 known_hosts', 'Import known_hosts') }}
                </button>
              </div>
              <div v-if="sshProxyJumpHint" class="cd-rem-hint mono">
                ProxyJump: {{ sshProxyJumpHint }}
              </div>
              <div v-if="knownHosts.length > 0" class="cd-rem-helper-row">
                <select class="select mono" style="flex: 1" @change="applyKnownHostEntry">
                  <option value="-1">
                    {{ tr('从已导入的 known_hosts 选择主机指纹...', 'Select host fingerprint from known_hosts...') }} ({{ knownHosts.length }})
                  </option>
                  <option v-for="(kh, idx) in knownHosts.slice(0, 100)" :key="`${kh.hostPattern}-${idx}`" :value="idx">
                    {{ kh.hostPattern }}{{ kh.port ? `:${kh.port}` : '' }} · {{ kh.keyType }} · {{ kh.fingerprintSha256.slice(0, 22) }}
                  </option>
                </select>
              </div>
            </div>

            <!-- S3 Quick Import Bar (AWS Profile) -->
            <div v-if="form.protocol === 's3'" class="cd-rem-helper-card" data-testid="aws-import-bar">
              <div class="cd-rem-helper-row">
                <input
                  v-model="awsProfileInput"
                  class="input mono"
                  style="flex: 1"
                  placeholder="default"
                  @keydown.enter.prevent="handleLoadAwsProfile"
                />
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-load-aws-profile"
                  :disabled="awsImportBusy"
                  @click="handleLoadAwsProfile"
                >
                  {{ tr('读取 AWS 配置', 'Load AWS Profile') }}
                </button>
              </div>
            </div>

            <!-- SVN Read-Only Banner -->
            <div v-if="form.protocol === 'svn'" class="cd-rem-hint">
              {{ tr('SVN 连接以只读模式浏览与对比仓库内容，支持 svn://、svn+ssh://、http:// 与 https:// 地址。', 'SVN connects in read-only browse & compare mode (supports svn://, svn+ssh://, http://, and https://).') }}
            </div>

            <div class="cd-rem-grid-2">
              <label class="cd-rem-field">
                <span>
                  {{
                    form.protocol === 'svn'
                      ? tr('SVN 仓库地址', 'SVN Repository URL')
                      : form.protocol === 'smb'
                        ? tr('SMB 主机或共享地址', 'SMB Host or Share URI')
                        : t('remoteHostLabel')
                  }}
                </span>
                <input
                  v-model="form.host"
                  required
                  class="input"
                  :placeholder="
                    form.protocol === 's3'
                      ? 'https://oss-cn-beijing.aliyuncs.com'
                      : form.protocol === 'webdav'
                        ? 'https://dav.example.com'
                        : form.protocol === 'smb'
                          ? 'smb://192.168.1.10/shared'
                          : form.protocol === 'svn'
                            ? 'https://svn.example.com/repos/app/trunk'
                            : '192.168.1.10'
                  "
                />
              </label>
              <label class="cd-rem-field">
                <span>{{ t('remotePortLabel') }}</span>
                <input v-model.number="form.port" type="number" min="1" max="65535" class="input" />
              </label>
            </div>

            <div v-if="form.protocol === 'smb'" class="cd-rem-field">
              <span>{{ tr('共享名 (若主机未写 smb://host/share 时必填)', 'Share Name (required when host is not smb://host/share)') }}</span>
              <input v-model="form.bucket" class="input mono" placeholder="shared" />
            </div>

            <div v-if="form.protocol === 's3'" class="cd-rem-grid-2">
              <label class="cd-rem-field">
                <span>{{ t('remoteBucketLabel') }}</span>
                <input v-model="form.bucket" required class="input" placeholder="my-releases-bucket" />
              </label>
              <label class="cd-rem-field">
                <span>{{ t('remoteRegionLabel') }}</span>
                <input v-model="form.region" class="input" placeholder="cn-beijing / us-east-1" />
              </label>
            </div>

            <div class="cd-rem-grid-2">
              <label class="cd-rem-field">
                <span>{{ t('remoteUserLabel') }}</span>
                <input v-model="form.username" class="input" />
              </label>
              <label class="cd-rem-field">
                <span>{{ t('remotePasswordLabel') }}</span>
                <input
                  v-model="secretForm.password"
                  type="password"
                  class="input"
                  :placeholder="form.hasSecret ? '••••••••' : ''"
                />
              </label>
            </div>
          </template>

          <label class="cd-rem-field">
            <span>{{ t('remoteBasePathLabel') }}</span>
            <div style="display: flex; gap: 6px">
              <input
                v-model="form.basePath"
                class="input"
                style="flex: 1"
                :placeholder="t('trRemotePathExample')"
              />
              <button
                type="button"
                class="btn sm"
                data-testid="btn-browse-remote-dir"
                :disabled="!form.id || isCurrentProtocolDesktopOnly"
                :title="form.id ? tr('浏览远程目录树', 'Browse Remote Directory Tree') : tr('请先保存连接后再浏览远程目录', 'Save profile first to browse remote directories')"
                @click="openRemoteDirBrowser(form.id, form.name)"
              >
                {{ tr('浏览远程目录', 'Browse Remote Dir') }}
              </button>
            </div>
          </label>

          <!-- Collapsible Remote Directory Browser Drawer -->
          <div v-if="dirBrowserOpen" class="cd-rem-browser" data-testid="remote-dir-browser">
            <div class="cd-rem-browser-head">
              <div class="cd-rem-browser-crumbs">
                <strong>{{ dirBrowserProfileName }}</strong>
                <button type="button" class="btn ghost sm" @click="loadRemoteDirLevel('')">/</button>
                <template v-for="crumb in dirBrowserBreadcrumbs" :key="crumb.path">
                  <span>/</span>
                  <button type="button" class="btn ghost sm mono" @click="loadRemoteDirLevel(crumb.path)">
                    {{ crumb.name }}
                  </button>
                </template>
              </div>
              <div class="cd-rem-helper-actions">
                <button
                  type="button"
                  class="btn sm"
                  :disabled="!dirBrowserPath || dirBrowserLoading"
                  @click="navigateDirBrowserUp"
                >
                  ..
                </button>
                <button
                  type="button"
                  class="btn sm primary"
                  data-testid="btn-remote-dir-use-current"
                  @click="applyPickedRemoteDir(dirBrowserPath)"
                >
                  {{ tr('选用当前路径', 'Use Current Path') }}
                </button>
                <button type="button" class="btn ghost sm" @click="dirBrowserOpen = false">✕</button>
              </div>
            </div>
            <div v-if="dirBrowserLoading" class="cd-rem-hint">
              {{ tr('正在读取远程目录...', 'Loading remote directory...') }}
            </div>
            <div v-else-if="dirBrowserError" class="cd-rem-r2r-errors">
              {{ dirBrowserError }}
            </div>
            <div v-else-if="sortedDirEntries.length === 0" class="cd-rem-hint">
              {{ tr('此目录为空', 'Directory is empty') }}
            </div>
            <div v-else class="cd-rem-browser-list">
              <div
                v-for="entry in sortedDirEntries"
                :key="entry.relPath"
                class="cd-rem-browser-row"
              >
                <button
                  type="button"
                  class="cd-rem-browser-name mono"
                  :disabled="!entry.isDir"
                  @click="entry.isDir && loadRemoteDirLevel(joinBrowserPath(dirBrowserPath, entry.relPath))"
                >
                  <span>{{ entry.isDir ? '▸ ' : '  ' }}{{ entryDisplayName(entry.relPath) }}</span>
                </button>
                <span class="cd-rem-browser-size mono">
                  {{ entry.isDir ? tr('目录', 'DIR') : formatBytes(entry.size) }}
                </span>
                <button
                  v-if="entry.isDir"
                  type="button"
                  class="btn sm"
                  @click="applyPickedRemoteDir(joinBrowserPath(dirBrowserPath, entry.relPath))"
                >
                  {{ tr('选用', 'Select') }}
                </button>
              </div>
            </div>
          </div>

          <div v-if="form.protocol === 'sftp'" class="cd-rem-grid-2">
            <label class="cd-rem-field">
              <span>{{ t('remoteSshKeyLabel') }}</span>
              <div style="display: flex; gap: 6px">
                <input v-model="form.privateKeyPath" class="input" style="flex: 1" placeholder="~/.ssh/id_ed25519" />
                <button type="button" class="btn sm" @click="browseSshKey">...</button>
              </div>
            </label>
            <label class="cd-rem-field">
              <span>{{ t('remoteSshPassphraseLabel') }}</span>
              <input v-model="secretForm.privateKeyPassphrase" type="password" class="input" />
            </label>
          </div>

          <label v-if="form.protocol === 'sftp'" class="cd-rem-field">
            <span>{{ tr('SSH 跳板机 (ProxyJump)', 'SSH Bastion (ProxyJump)') }}</span>
            <input
              v-model="form.sshProxyJump"
              data-testid="input-sftp-proxy-jump"
              class="input mono"
              autocorrect="off"
              autocapitalize="none"
              spellcheck="false"
              placeholder="user@bastion:22"
            />
            <span class="cd-rem-hint">
              {{
                tr(
                  '可选，支持多级跳板机（以逗号分隔，如 jump1@bastion1:22, jump2@bastion2:2222）',
                  'Optional; supports multi-hop comma-separated jumps (e.g. jump1@bastion1:22, jump2@bastion2:2222)',
                )
              }}
            </span>
          </label>

          <label v-if="form.protocol === 'sftp'" class="form-check">
            <input
              v-model="form.sshUseAgent"
              data-testid="chk-sftp-use-agent"
              type="checkbox"
            />
            {{ tr('使用系统 ssh-agent 认证', 'Authenticate via ssh-agent') }}
          </label>

          <label v-if="form.protocol === 'sftp'" class="cd-rem-field">
            <span>{{ t('trPinnedSshFingerprint') }}</span>
            <div style="display: flex; gap: 6px">
              <input
                v-model="form.hostFingerprint"
                class="input mono"
                style="flex: 1"
                placeholder="SHA256:..."
              />
              <button
                v-if="form.hostFingerprint"
                type="button"
                class="btn sm danger"
                @click="form.hostFingerprint = ''"
              >
                {{ t('trReset') }}
              </button>
            </div>
          </label>

          <div v-if="!isCloud" class="cd-rem-checks">
            <label v-if="form.protocol !== 'sftp' && form.protocol !== 'ftp' && form.protocol !== 'smb'" class="form-check">
              <input v-model="form.useTls" type="checkbox" />
              {{ t('remoteUseTls') }}
            </label>
            <label v-if="form.protocol === 's3'" class="form-check">
              <input v-model="form.pathStyle" type="checkbox" />
              {{ t('remotePathStyle') }}
            </label>
          </div>

          <div class="cd-rem-footer">
            <button type="button" class="btn" :disabled="testing || isCurrentProtocolDesktopOnly" @click="handleTest">
              {{ testing ? t('fbBusy') : t('remoteTestBtn') }}
            </button>
            <button type="submit" class="btn primary" :disabled="saving || isCurrentProtocolDesktopOnly">
              {{ saving ? t('fbBusy') : t('remoteSaveBtn') }}
            </button>
          </div>
        </form>
      </div>

      <div v-else class="cd-rem-r2r" data-testid="r2r-sync-panel">
        <div v-if="isHarmony" class="cd-rem-harmony-notice" role="status">
          {{
            tr(
              '跨协议远程直连同步（R2R）仅在桌面客户端提供；鸿蒙 PC 版可在上方「已保存配置」中浏览并与本地对比 WebDAV 及 5 大云盘。',
              'Remote-to-remote sync is available on desktop clients only. On HarmonyOS PC, use Saved Profiles to browse and compare WebDAV and all 5 Cloud Drives.',
            )
          }}
        </div>
        <div v-if="r2rEligibleProfiles.length === 0" class="cd-rem-empty">
          {{ t('remoteNoProfiles') }}
        </div>
        <template v-else>
          <div class="cd-rem-grid-2">
            <label class="cd-rem-field">
              <span>{{ t('remote.cloud.r2rSource') }}</span>
              <select v-model="r2rSourceId" data-testid="r2r-source-select" class="select">
                <option v-for="p in r2rEligibleProfiles" :key="`src-${p.id}`" :value="p.id">
                  {{ p.name }} ({{ protocolDisplayLabel(p.protocol) }})
                </option>
              </select>
            </label>
            <label class="cd-rem-field">
              <span>{{ t('remote.cloud.r2rTarget') }}</span>
              <select v-model="r2rTargetId" data-testid="r2r-target-select" class="select">
                <option v-for="p in r2rEligibleProfiles" :key="`dst-${p.id}`" :value="p.id">
                  {{ p.name }} ({{ protocolDisplayLabel(p.protocol) }})
                </option>
              </select>
            </label>
          </div>

          <div class="cd-rem-grid-2">
            <label class="cd-rem-field">
              <span>{{ t('remoteBasePathLabel') }} ({{ t('leftSide') }})</span>
              <input v-model="r2rSourceSub" class="input mono" :placeholder="t('trRemotePathExample')" />
            </label>
            <label class="cd-rem-field">
              <span>{{ t('remoteBasePathLabel') }} ({{ t('rightSide') }})</span>
              <input v-model="r2rTargetSub" class="input mono" :placeholder="t('trRemotePathExample')" />
            </label>
          </div>

          <div class="cd-rem-grid-2" style="align-items: end">
            <label class="cd-rem-field">
              <span>{{ t('remote.cloud.r2rDirection') }}</span>
              <select v-model="r2rDirection" data-testid="r2r-direction-select" class="select">
                <option value="leftToRight">{{ t('presetUpdateLR') }}</option>
                <option value="rightToLeft">{{ t('presetUpdateRL') }}</option>
                <option value="mirrorLeftToRight">{{ t('presetMirrorLR') }}</option>
                <option value="bidirectional">{{ t('presetTwoWay') }}</option>
              </select>
            </label>
            <label class="form-check" style="padding-bottom: 6px">
              <input v-model="r2rDryRun" data-testid="r2r-dry-run" type="checkbox" />
              {{ t('remote.cloud.r2rDryRun') }}
            </label>
          </div>

          <div class="cd-rem-footer">
            <button
              type="button"
              class="btn primary"
              data-testid="btn-r2r-start"
              :disabled="r2rBusy || isHarmony || !r2rSourceId || !r2rTargetId"
              @click="handleRunR2rSync"
            >
              {{ r2rBusy ? t('fbBusy') : t('remote.cloud.r2rStart') }}
            </button>
          </div>

          <div v-if="r2rResult" class="cd-rem-r2r-result" data-testid="r2r-sync-result">
            <div class="cd-rem-r2r-summary">
              <span>
                {{
                  t('remote.cloud.r2rDone', {
                    transferred: r2rResult.filesTransferred,
                    skipped: r2rResult.filesSkippedResumed,
                    failed: r2rResult.errors.length,
                  })
                }}
              </span>
              <span class="stat-pill">{{ formatBytes(r2rResult.bytesTransferred) }}</span>
            </div>
            <div v-if="r2rResult.errors.length > 0" class="cd-rem-r2r-errors">
              <div v-for="(errMsg, idx) in r2rResult.errors.slice(0, 10)" :key="idx" class="mono">
                {{ errMsg }}
              </div>
            </div>
            <div v-if="r2rResult.plannedItems.length > 0" class="cd-rem-r2r-plan">
              <table class="cd-rem-plan-table">
                <thead>
                  <tr>
                    <th>{{ t('reportColPath') }}</th>
                    <th>{{ t('trAction') }}</th>
                    <th style="text-align: right">{{ t('trSize') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="item in r2rResult.plannedItems.slice(0, 50)" :key="`${item.op}:${item.relPath}`">
                    <td class="mono">{{ item.relPath }}</td>
                    <td><span class="stat-pill">{{ item.op }}</span></td>
                    <td class="mono" style="text-align: right">{{ item.isDir ? '—' : formatBytes(item.size) }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.cd-rem-mask {
  position: fixed;
  inset: 0;
  z-index: 90;
  background: rgba(15, 23, 42, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
}
.cd-rem-card {
  width: min(920px, 100%);
  max-height: 88vh;
  background: var(--bg-panel, #fff);
  color: var(--text-primary, #111827);
  border: 1px solid var(--border, #d1d5db);
  border-radius: 10px;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  box-shadow: 0 22px 55px rgba(0, 0, 0, 0.35);
}
.cd-rem-head {
  padding: 12px 16px;
  border-bottom: 1px solid var(--border-subtle, #e5e7eb);
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}
.cd-rem-head h3 {
  margin: 0;
  font-size: 14.5px;
}
.cd-rem-sub {
  margin: 3px 0 0;
  font-size: 12px;
  color: var(--text-secondary);
}
.cd-rem-tabs {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 6px 16px 0;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.cd-rem-tab {
  padding: 7px 12px;
  border: none;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 12.5px;
  font-weight: 500;
  cursor: pointer;
  border-radius: 6px 6px 0 0;
}
.cd-rem-tab:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
}
.cd-rem-tab:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
.cd-rem-tab.active {
  color: var(--accent);
  border-bottom-color: var(--accent);
  font-weight: 600;
}
.cd-rem-r2r {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 14px 16px;
  overflow-y: auto;
}
.cd-rem-r2r-result {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.cd-rem-r2r-summary {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 12px;
  font-weight: 600;
  flex-wrap: wrap;
}
.cd-rem-r2r-errors {
  font-size: 11.5px;
  color: var(--diff-red);
  padding: 6px 8px;
  border-radius: 6px;
  background: var(--diff-red-bg);
}
.cd-rem-r2r-plan {
  max-height: 220px;
  overflow: auto;
}
.cd-rem-plan-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.5px;
}
.cd-rem-plan-table th,
.cd-rem-plan-table td {
  text-align: left;
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  word-break: break-all;
}
.cd-rem-body {
  display: grid;
  grid-template-columns: 320px 1fr;
  gap: 14px;
  padding: 14px 16px;
  overflow-y: auto;
}
.cd-rem-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  border-right: 1px solid var(--border-subtle);
  padding-right: 12px;
}
.cd-rem-list-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12.5px;
}
.cd-rem-empty {
  font-size: 12px;
  color: var(--text-muted);
  padding: 16px 4px;
}
.cd-rem-item {
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 8px 10px;
  background: var(--bg-surface);
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.cd-rem-item.active {
  border-color: var(--accent, #2563eb);
}
.cd-rem-item-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  font-size: 12.5px;
}
.cd-rem-item-meta {
  font-size: 11px;
  color: var(--text-secondary);
  word-break: break-all;
}
.cd-rem-item-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  margin-top: 2px;
}
.cd-rem-form {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.cd-rem-grid-2 {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
}
.cd-rem-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
  color: var(--text-secondary);
}
.cd-rem-checks {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.cd-rem-footer {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 6px;
}
.cd-rem-helper-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 9px 10px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.cd-rem-helper-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12px;
}
.cd-rem-helper-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.cd-rem-helper-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.cd-rem-hint {
  font-size: 11.5px;
  color: var(--text-secondary);
  line-height: 1.45;
}
.cd-rem-harmony-notice {
  font-size: 12px;
  line-height: 1.5;
  padding: 8px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  color: var(--text-secondary);
}
.cd-rem-browser {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.cd-rem-browser-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  padding-bottom: 6px;
  border-bottom: 1px solid var(--border-subtle);
}
.cd-rem-browser-crumbs {
  display: flex;
  align-items: center;
  gap: 3px;
  flex-wrap: wrap;
  font-size: 12px;
}
.cd-rem-browser-list {
  max-height: 180px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.cd-rem-browser-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 6px;
  border-radius: 5px;
}
.cd-rem-browser-row:hover {
  background: var(--bg-hover);
}
.cd-rem-browser-name {
  flex: 1;
  min-width: 0;
  border: none;
  background: transparent;
  color: var(--text-primary);
  text-align: left;
  cursor: pointer;
  font-size: 11.8px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  padding: 0;
}
.cd-rem-browser-name:disabled {
  cursor: default;
  color: var(--text-secondary);
}
.cd-rem-browser-size {
  font-size: 11px;
  color: var(--text-muted);
  flex-shrink: 0;
}
@media (max-width: 780px) {
  .cd-rem-body {
    grid-template-columns: 1fr;
  }
  .cd-rem-list {
    border-right: none;
    border-bottom: 1px solid var(--border-subtle);
    padding-right: 0;
    padding-bottom: 12px;
  }
}
</style>
