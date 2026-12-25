<script setup lang="ts">
import { ref, watch } from 'vue';
import { t } from '../i18n';
import {
  deleteFwptAccount,
  getFwptAccount,
  listMyFeedbacks,
  loginFwptAccount,
  logoutFwptAccount,
  markFeedbackRead,
  registerFwptAccount,
  submitAppFeedback,
  type FeedbackTicketItem,
  type FwptAccountView,
} from '../api/account';
import { openExternalUrl } from '../api/ipc';
import { formatUserError } from '../utils/errors';

const props = defineProps<{
  open: boolean;
  appVersion: string;
  platform: string;
  isMacAppStore?: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'unread-change', count: number): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const account = ref<FwptAccountView>({ loggedIn: false, sub: '', name: '', email: '', role: '' });
const authTab = ref<'login' | 'register'>('login');
const viewTab = ref<'submit' | 'mine' | 'account'>('submit');

const accInput = ref('');
const pwdInput = ref('');
const emailInput = ref('');
const authBusy = ref(false);

const category = ref<'bug' | 'feature' | 'ux' | 'license' | 'other'>('feature');
const rating = ref(5);
const title = ref('');
const content = ref('');
const contact = ref('');
const includeDiag = ref(true);
const submitting = ref(false);

const tickets = ref<FeedbackTicketItem[]>([]);
const unread = ref(0);
const loadingTickets = ref(false);

const deletePwd = ref('');
const deleting = ref(false);
let refreshSeq = 0;

async function refreshState() {
  const seq = ++refreshSeq;
  try {
    const acc = await getFwptAccount();
    if (seq !== refreshSeq) return;
    account.value = acc;
    if (acc.loggedIn) {
      if (!contact.value && acc.email) contact.value = acc.email;
      loadingTickets.value = true;
      try {
        const res = await listMyFeedbacks();
        if (seq !== refreshSeq) return;
        tickets.value = res.items || [];
        unread.value = res.unread_count || 0;
        emit('unread-change', unread.value);
      } catch {
        // ignore offline
      } finally {
        if (seq === refreshSeq) loadingTickets.value = false;
      }
    } else {
      tickets.value = [];
      unread.value = 0;
      emit('unread-change', 0);
    }
  } catch {
    // ignore
  }
}

watch(
  () => props.open,
  (val) => {
    if (val) {
      void refreshState();
    } else {
      pwdInput.value = '';
      deletePwd.value = '';
    }
  },
  { immediate: true },
);

watch([authTab, viewTab], () => {
  pwdInput.value = '';
  deletePwd.value = '';
});

async function handleAuth() {
  authBusy.value = true;
  try {
    const next =
      authTab.value === 'login'
        ? await loginFwptAccount(accInput.value.trim(), pwdInput.value)
        : await registerFwptAccount(accInput.value.trim(), pwdInput.value, emailInput.value.trim());
    account.value = next;
    pwdInput.value = '';
    emit('notify', `${t('fbWelcome')} ${next.name}`, 'success');
    await refreshState();
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    authBusy.value = false;
  }
}

async function handleLogout() {
  try {
    await logoutFwptAccount();
    account.value = { loggedIn: false, sub: '', name: '', email: '', role: '' };
    tickets.value = [];
    unread.value = 0;
    emit('unread-change', 0);
    emit('notify', t('fbLoggedOut'), 'info');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

async function handleDeleteAccount() {
  if (!deletePwd.value) {
    emit('notify', t('fbDeletePwdRequired'), 'error');
    return;
  }
  deleting.value = true;
  try {
    const msg = await deleteFwptAccount(deletePwd.value);
    deletePwd.value = '';
    account.value = { loggedIn: false, sub: '', name: '', email: '', role: '' };
    tickets.value = [];
    unread.value = 0;
    emit('unread-change', 0);
    emit('notify', msg || t('fbDeletedOk'), 'success');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    deleting.value = false;
  }
}

async function handleSubmit() {
  if (content.value.trim().length < 4) {
    emit('notify', t('fbContentTooShort'), 'error');
    return;
  }
  submitting.value = true;
  try {
    const res = await submitAppFeedback({
      category: category.value,
      rating: rating.value,
      title: title.value.trim(),
      content: content.value.trim(),
      contact: contact.value.trim(),
      includeDiagnostics: includeDiag.value,
      diagnosticsSummary: includeDiag.value
        ? { app: 'ClearDiff', version: props.appVersion, platform: props.platform }
        : undefined,
    });
    const no = res?.data?.ticket_no || '';
    emit('notify', no ? `${t('fbSubmittedOk')} (${no})` : t('fbSubmittedOk'), 'success');
    title.value = '';
    content.value = '';
    viewTab.value = 'mine';
    await refreshState();
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    submitting.value = false;
  }
}

async function handleMarkAllRead() {
  try {
    await markFeedbackRead(null, true);
    tickets.value = tickets.value.map((it) => ({ ...it, user_read: true }));
    unread.value = 0;
    emit('unread-change', 0);
    emit('notify', t('fbMarkedRead'), 'success');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}
</script>

<template>
  <div v-if="open" class="cd-fb-mask" @mousedown.self="emit('close')">
    <div class="cd-fb-card" role="dialog" :aria-label="t('fbModalTitle')">
      <header class="cd-fb-head">
        <h3>{{ t('fbModalTitle') }}</h3>
        <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="emit('close')">
          ✕
        </button>
      </header>

      <div class="cd-fb-body">
        <template v-if="!account.loggedIn">
          <p class="cd-fb-hint">{{ t('fbLoginGateHint') }}</p>
          <div class="cd-fb-tabs">
            <button
              type="button"
              class="btn sm"
              :class="{ primary: authTab === 'login' }"
              @click="authTab = 'login'"
            >
              {{ t('fbSignIn') }}
            </button>
            <button
              type="button"
              class="btn sm"
              :class="{ primary: authTab === 'register' }"
              @click="authTab = 'register'"
            >
              {{ t('fbRegister') }}
            </button>
          </div>
          <form class="cd-fb-form" @submit.prevent="handleAuth">
            <label class="cd-fb-field">
              <span>{{ authTab === 'login' ? t('fbAccountLabel') : t('fbUsernameLabel') }}</span>
              <input v-model="accInput" required class="cd-fb-input" />
            </label>
            <label v-if="authTab === 'register'" class="cd-fb-field">
              <span>{{ t('fbEmailLabel') }}</span>
              <input v-model="emailInput" type="email" class="cd-fb-input" />
            </label>
            <label class="cd-fb-field">
              <span>{{ t('fbPasswordLabel') }}</span>
              <input v-model="pwdInput" type="password" required class="cd-fb-input" />
            </label>
            <div class="cd-fb-row">
              <span class="cd-fb-legal">
                <a href="#" @click.prevent="openExternalUrl('https://fwpt.cn/cleardiff-terms.html')">
                  {{ t('fbTermsLink') }}
                </a>
                ·
                <a href="#" @click.prevent="openExternalUrl('https://fwpt.cn/cleardiff-privacy.html')">
                  {{ t('fbPrivacyLink') }}
                </a>
              </span>
              <button type="submit" class="btn primary sm" :disabled="authBusy">
                {{ authBusy ? t('fbBusy') : authTab === 'login' ? t('fbSignIn') : t('fbRegister') }}
              </button>
            </div>
          </form>
        </template>

        <template v-else>
          <div class="cd-fb-userbar">
            <strong>{{ account.name || account.sub }}</strong>
            <div class="cd-fb-tabs">
              <button
                type="button"
                class="btn sm"
                :class="{ primary: viewTab === 'submit' }"
                @click="viewTab = 'submit'"
              >
                {{ t('fbTabSubmit') }}
              </button>
              <button
                type="button"
                class="btn sm"
                :class="{ primary: viewTab === 'mine' }"
                @click="
                  viewTab = 'mine';
                  refreshState();
                "
              >
                {{ t('fbTabMine') }}
                <span v-if="unread > 0" class="cd-fb-badge">{{ unread }}</span>
              </button>
              <button
                type="button"
                class="btn sm"
                :class="{ primary: viewTab === 'account' }"
                @click="viewTab = 'account'"
              >
                {{ t('fbTabAccount') }}
              </button>
            </div>
          </div>

          <form v-if="viewTab === 'submit'" class="cd-fb-form" @submit.prevent="handleSubmit">
            <div class="cd-fb-row">
              <select v-model="category" class="cd-fb-input" style="max-width: 170px">
                <option value="feature">{{ t('fbCatFeature') }}</option>
                <option value="bug">{{ t('fbCatBug') }}</option>
                <option value="ux">{{ t('fbCatUx') }}</option>
                <option v-if="!props.isMacAppStore" value="license">{{ t('fbCatLicense') }}</option>
                <option value="other">{{ t('fbCatOther') }}</option>
              </select>
              <div class="cd-fb-stars">
                <button
                  v-for="n in 5"
                  :key="n"
                  type="button"
                  class="cd-fb-star"
                  :class="{ on: n <= rating }"
                  @click="rating = n"
                >
                  ★
                </button>
              </div>
            </div>
            <input
              v-model="title"
              maxlength="120"
              :placeholder="t('fbTitlePlaceholder')"
              class="cd-fb-input"
            />
            <textarea
              v-model="content"
              rows="4"
              maxlength="2000"
              required
              :placeholder="t('fbContentPlaceholder')"
              class="cd-fb-input"
            />
            <input
              v-model="contact"
              maxlength="120"
              :placeholder="t('fbContactPlaceholder')"
              class="cd-fb-input"
            />
            <label class="cd-fb-check">
              <input v-model="includeDiag" type="checkbox" />
              <span>{{ t('fbIncludeDiag') }}</span>
            </label>
            <div class="cd-fb-row" style="justify-content: flex-end">
              <button type="submit" class="btn primary sm" :disabled="submitting">
                {{ submitting ? t('fbBusy') : t('fbSubmitBtn') }}
              </button>
            </div>
          </form>

          <div v-else-if="viewTab === 'mine'" class="cd-fb-list-wrap">
            <div class="cd-fb-row">
              <span class="cd-fb-legal">{{ t('fbTotalCount', { count: tickets.length }) }}</span>
              <div class="cd-fb-tabs">
                <button v-if="unread > 0" type="button" class="btn sm" @click="handleMarkAllRead">
                  {{ t('fbMarkAllRead') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  :disabled="loadingTickets"
                  @click="refreshState"
                >
                  {{ t('fbRefresh') }}
                </button>
              </div>
            </div>
            <div v-if="tickets.length === 0" class="cd-fb-empty">{{ t('fbEmpty') }}</div>
            <div v-else class="cd-fb-list">
              <div v-for="item in tickets" :key="item.id" class="cd-fb-ticket">
                <div class="cd-fb-row">
                  <span class="cd-fb-meta">{{ item.ticket_no }} · {{ item.created_at }}</span>
                  <span class="cd-fb-status">{{ item.status }}</span>
                </div>
                <div v-if="item.title" class="cd-fb-t-title">{{ item.title }}</div>
                <p class="cd-fb-t-body">{{ item.content }}</p>
                <div v-if="item.admin_reply" class="cd-fb-reply">
                  <div class="cd-fb-reply-head">
                    {{ t('fbOfficialReply') }}
                    <span v-if="!item.user_read"> · NEW</span>
                    <span class="cd-fb-meta" style="margin-left: auto">{{ item.replied_at }}</span>
                  </div>
                  <p class="cd-fb-t-body">{{ item.admin_reply }}</p>
                </div>
              </div>
            </div>
          </div>

          <div v-else class="cd-fb-form">
            <div class="cd-fb-ticket">
              <div class="cd-fb-row">
                <span>{{ account.name || account.sub }} ({{ account.email || '—' }})</span>
                <button type="button" class="btn sm" @click="handleLogout">
                  {{ t('fbLogout') }}
                </button>
              </div>
              <div
                v-if="account.storageMode && account.storageMode !== 'none'"
                class="cd-fb-meta"
                style="margin-top: 6px"
              >
                {{
                  account.storageMode === 'memoryPortable'
                    ? t('fbStoragePortableRam')
                    : account.storageMode === 'encryptedFallback'
                      ? t('fbStorageEncryptedFallback')
                      : t('fbStorageOsKeyring')
                }}
              </div>
            </div>
            <div class="cd-fb-danger">
              <strong>{{ t('fbDeleteTitle') }}</strong>
              <p class="cd-fb-hint" style="margin: 6px 0">{{ t('fbDeleteWarn') }}</p>
              <div class="cd-fb-row">
                <input
                  v-model="deletePwd"
                  type="password"
                  :placeholder="t('fbDeletePwdPlaceholder')"
                  class="cd-fb-input"
                  style="flex: 1"
                />
                <button
                  type="button"
                  class="btn sm cd-fb-danger-btn"
                  :disabled="deleting"
                  @click="handleDeleteAccount"
                >
                  {{ deleting ? t('fbBusy') : t('fbDeleteConfirmBtn') }}
                </button>
              </div>
            </div>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.cd-fb-mask {
  position: fixed;
  inset: 0;
  z-index: 90;
  background: rgba(15, 23, 42, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
}
.cd-fb-card {
  width: min(580px, 100%);
  max-height: 86vh;
  background: var(--bg-panel, #fff);
  color: var(--text-primary, #111827);
  border: 1px solid var(--border-subtle, #d1d5db);
  border-radius: 10px;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  box-shadow: 0 20px 50px rgba(0, 0, 0, 0.35);
}
.cd-fb-head {
  padding: 12px 16px;
  border-bottom: 1px solid var(--border-subtle, #e5e7eb);
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.cd-fb-head h3 {
  margin: 0;
  font-size: 14px;
}
.cd-fb-body {
  padding: 14px 16px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 12px;
  font-size: 12.5px;
}
.cd-fb-hint {
  margin: 0;
  color: var(--text-secondary, #64748b);
  line-height: 1.5;
}
.cd-fb-tabs {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
}
.cd-fb-userbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--bg-surface, #f8fafc);
  border: 1px solid var(--border-subtle, #e2e8f0);
}
.cd-fb-form {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.cd-fb-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.cd-fb-input {
  width: 100%;
  padding: 7px 10px;
  border-radius: 6px;
  border: 1px solid var(--border-subtle, #cbd5e1);
  background: var(--bg-canvas, #fff);
  color: var(--text-primary, #111827);
  font-size: 12.5px;
  box-sizing: border-box;
}
.cd-fb-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.cd-fb-stars {
  display: flex;
  gap: 2px;
}
.cd-fb-star {
  border: none;
  background: transparent;
  font-size: 18px;
  cursor: pointer;
  color: #94a3b8;
  padding: 0 2px;
}
.cd-fb-star.on {
  color: #f59e0b;
}
.cd-fb-check {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--text-secondary, #64748b);
  font-size: 12px;
}
.cd-fb-badge {
  display: inline-block;
  margin-left: 4px;
  padding: 1px 6px;
  border-radius: 999px;
  background: #b91c1c;
  color: #fff;
  font-size: 11px;
  font-weight: 600;
}
.cd-fb-list-wrap {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.cd-fb-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 300px;
  overflow-y: auto;
}
.cd-fb-ticket {
  padding: 10px;
  border-radius: 8px;
  border: 1px solid var(--border-subtle, #e2e8f0);
  background: var(--bg-surface, #f8fafc);
}
.cd-fb-meta {
  font-size: 11px;
  color: var(--text-secondary, #64748b);
}
.cd-fb-status {
  font-size: 11px;
  padding: 1px 6px;
  border-radius: 4px;
  background: rgba(59, 130, 246, 0.14);
  color: var(--diff-blue, #2563eb);
}
.cd-fb-t-title {
  font-weight: 600;
  margin-top: 4px;
}
.cd-fb-t-body {
  margin: 4px 0 0;
  white-space: pre-wrap;
  line-height: 1.5;
}
.cd-fb-reply {
  margin-top: 8px;
  padding: 8px;
  border-radius: 6px;
  border: 1px solid rgba(59, 130, 246, 0.35);
  background: rgba(59, 130, 246, 0.08);
}
.cd-fb-reply-head {
  display: flex;
  align-items: center;
  font-weight: 600;
  font-size: 11.5px;
  color: var(--diff-blue, #2563eb);
}
.cd-fb-empty {
  padding: 24px;
  text-align: center;
  color: var(--text-secondary, #64748b);
}
.cd-fb-legal {
  font-size: 11.5px;
  color: var(--text-secondary, #64748b);
}
.cd-fb-danger {
  padding: 10px;
  border-radius: 8px;
  border: 1px solid rgba(239, 68, 68, 0.4);
  background: rgba(239, 68, 68, 0.07);
}
.cd-fb-danger-btn {
  background: #dc2626 !important;
  color: #fff !important;
  border-color: #dc2626 !important;
}
</style>
