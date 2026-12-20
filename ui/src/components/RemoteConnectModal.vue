<script setup lang="ts">
import { ref, watch } from 'vue';
import { t, tr } from '../i18n';
import { appConfirm } from '../composables/useAppDialog';
import { formatUserError } from '../utils/errors';
import {
  deleteRemoteProfile,
  listRemoteProfiles,
  pickFile,
  pickFolder,
  saveRemoteProfile,
  testRemoteProfile,
  writeClipboardText,
} from '../api/ipc';
import type { RemoteProfile, RemoteProtocol, RemoteSecret } from '../api/types';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'open-remote-compare', leftPath: string, rightPath: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const profiles = ref<RemoteProfile[]>([]);
const loading = ref(false);
const saving = ref(false);
const testing = ref(false);

function makeBlankProfile(): RemoteProfile {
  return {
    id: '',
    name: '',
    protocol: 'sftp',
    host: '',
    port: 22,
    username: '',
    basePath: '',
    bucket: '',
    region: 'us-east-1',
    useTls: true,
    pathStyle: true,
    privateKeyPath: '',
    hostFingerprint: '',
    hasSecret: false,
  };
}

const form = ref<RemoteProfile>(makeBlankProfile());
const secretForm = ref<RemoteSecret>({ password: '', privateKeyPassphrase: '', sessionToken: '' });

async function refreshProfiles() {
  loading.value = true;
  try {
    profiles.value = await listRemoteProfiles();
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    loading.value = false;
  }
}

watch(
  () => props.open,
  (val) => {
    if (val) void refreshProfiles();
  },
  { immediate: true },
);

function selectProfile(p: RemoteProfile) {
  form.value = { ...p };
  secretForm.value = { password: '', privateKeyPassphrase: '', sessionToken: '' };
}

function resetNew() {
  form.value = makeBlankProfile();
  secretForm.value = { password: '', privateKeyPassphrase: '', sessionToken: '' };
}

function onProtocolChange(proto: RemoteProtocol) {
  form.value.protocol = proto;
  if (proto === 'ftp' || proto === 'ftps') {
    form.value.port = 21;
    form.value.useTls = proto === 'ftps';
  } else if (proto === 'sftp') {
    form.value.port = 22;
    form.value.useTls = true;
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
  saving.value = true;
  try {
    const saved = await saveRemoteProfile(form.value, secretForm.value);
    form.value = { ...saved };
    secretForm.value = { password: '', privateKeyPassphrase: '', sessionToken: '' };
    await refreshProfiles();
    emit('notify', t('remoteSavedOk'), 'success');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    saving.value = false;
  }
}

async function handleTest() {
  testing.value = true;
  try {
    const res = await testRemoteProfile(form.value, secretForm.value);
    emit('notify', res.summary, res.ok ? 'success' : 'error');
  } catch (err) {
    const raw = String(err);
    const untrustedMatch = raw.match(/\[CLEARDIFF_SFTP_UNTRUSTED_HOST\|([^|\]]+)\|([^|\]]+)\|([^|\]]+)\|([^|\]]+)\]/);
    if (untrustedMatch) {
      const [, host, port, alg, fp] = untrustedMatch;
      const ok = await appConfirm(
        tr(
          `首次连接 SFTP 主机 ${host}:${port}，请向服务器管理员核对主机密钥指纹：\n\n算法：${alg}\n指纹：${fp}\n\n确认信任并记住此主机指纹吗？`,
          `First connection to SFTP host ${host}:${port}. Please verify the server host key fingerprint:\n\nAlgorithm: ${alg}\nFingerprint: ${fp}\n\nTrust and pin this host key fingerprint?`,
        ),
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
            form.value = { ...saved };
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
        tr(
          `安全警告：${host}:${port} (${alg}) 主机指纹已变更！已保存：${expected}，实际：${actual}。为防范中间人攻击已拒绝连接；如确认服务器已重装，请先在下方重置指纹。`,
          `SECURITY WARNING: Host key for ${host}:${port} (${alg}) CHANGED! Expected ${expected}, got ${actual}. Connection blocked to prevent MITM; reset the pinned fingerprint below only if the server was legitimately rebuilt.`,
        ),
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
    tr(
      `确定删除远程连接配置「${label}」及其已保存的凭据吗？此操作无法撤销。`,
      `Delete remote profile "${label}" and its stored credentials? This action cannot be undone.`,
    ),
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

      <div class="cd-rem-body">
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
              <span class="stat-pill blue">{{ p.protocol.toUpperCase() }}</span>
            </div>
            <div class="cd-rem-item-meta mono">
              remote://{{ p.id }} · {{ p.protocol === 's3' ? p.bucket : p.host }}
            </div>
            <div class="cd-rem-item-actions" @click.stop>
              <button type="button" class="btn sm primary" @click="handleCompareWithLocal(p, true)">
                {{ t('remoteCompareLocalLeft') }}
              </button>
              <button type="button" class="btn sm" @click="handleCompareWithLocal(p, false)">
                {{ t('remoteCompareLocalRight') }}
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
                :value="form.protocol"
                class="select"
                @change="onProtocolChange(($event.target as HTMLSelectElement).value as RemoteProtocol)"
              >
                <option value="sftp">SFTP (SSH)</option>
                <option value="webdav">WebDAV (HTTP/HTTPS)</option>
                <option value="s3">S3 / OSS / COS / MinIO</option>
                <option value="ftps">FTPS (Explicit TLS)</option>
                <option value="ftp">FTP</option>
              </select>
            </label>
          </div>

          <div class="cd-rem-grid-2">
            <label class="cd-rem-field">
              <span>{{ t('remoteHostLabel') }}</span>
              <input
                v-model="form.host"
                required
                class="input"
                :placeholder="
                  form.protocol === 's3'
                    ? 'https://oss-cn-beijing.aliyuncs.com'
                    : form.protocol === 'webdav'
                      ? 'https://dav.example.com'
                      : '192.168.1.10'
                "
              />
            </label>
            <label class="cd-rem-field">
              <span>{{ t('remotePortLabel') }}</span>
              <input v-model.number="form.port" type="number" min="1" max="65535" class="input" />
            </label>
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

          <label class="cd-rem-field">
            <span>{{ t('remoteBasePathLabel') }}</span>
            <input v-model="form.basePath" class="input" :placeholder="tr('/var/www 或 releases/', '/var/www or releases/')" />
          </label>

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
            <span>{{ tr('已信任的 SSH 主机指纹（SHA-256，首次测试连接自动核对锁定）', 'Pinned SSH Host Key Fingerprint (SHA-256, verified on first connect)') }}</span>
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
                {{ tr('重置指纹', 'Reset') }}
              </button>
            </div>
          </label>

          <div class="cd-rem-checks">
            <label v-if="form.protocol !== 'sftp' && form.protocol !== 'ftp'" class="form-check">
              <input v-model="form.useTls" type="checkbox" />
              {{ t('remoteUseTls') }}
            </label>
            <label v-if="form.protocol === 's3'" class="form-check">
              <input v-model="form.pathStyle" type="checkbox" />
              {{ t('remotePathStyle') }}
            </label>
          </div>

          <div class="cd-rem-footer">
            <button type="button" class="btn" :disabled="testing" @click="handleTest">
              {{ testing ? t('fbBusy') : t('remoteTestBtn') }}
            </button>
            <button type="submit" class="btn primary" :disabled="saving">
              {{ saving ? t('fbBusy') : t('remoteSaveBtn') }}
            </button>
          </div>
        </form>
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
