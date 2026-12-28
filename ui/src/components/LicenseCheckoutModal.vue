<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import { localizeDisplayText, t, tr } from '../i18n';
import {
  activateLicense,
  getAppInfo,
  getHuaweiIapStatus,
  getLicenseStatus,
  isAppStoreBuild,
  isHarmonyRuntime,
  listHuaweiIapProducts,
  openExternalUrl,
  purchaseHuaweiIapProduct,
  restoreHuaweiIapPurchases,
  storekitEntitlementStatus,
  storekitPurchaseProduct,
  storekitQueryProducts,
  storekitRestorePurchases,
} from '../api/ipc';
import type {
  AppInfoDto,
  HuaweiIapProduct,
  HuaweiIapStatusDto,
  LicenseStatusDto,
  StoreKitEntitlementStatus,
  StoreKitProduct,
} from '../api/types';
import { renderQrSvgDataUrl } from '../utils/qrSvg';
import { formatUserError } from '../utils/errors';

const LICENSE_API_BASE = 'https://fwpt.cn/cleardiff-api';
const FETCH_TIMEOUT_MS = 15_000;
const MAX_POLL_DURATION_MS = 15 * 60 * 1000;
const POLL_FAILURE_BANNER_THRESHOLD = 3;

const props = defineProps<{
  open: boolean;
  distributionChannel?: AppInfoDto['distributionChannel'];
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'activated', status: LicenseStatusDto): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

type CheckoutCurrency = 'CNY' | 'USD';
type PlanTier = 'pro_lifetime' | 'pro_yearly' | 'team_seat';
type PayChannel = 'wechat' | 'alipay' | 'stripe' | 'paddle' | 'paypal';

interface CheckoutPlan {
  tier: PlanTier;
  planId: string;
  currency: CheckoutCurrency;
  priceMinor: number;
  minQty: number;
  maxQty: number;
}

interface SelfServiceBoundDevice {
  deviceId: string;
  deviceName: string;
  platform?: string;
  mode?: string;
  bindingType?: string;
}

interface SelfServiceLicenseItem {
  licenseId: string;
  licenseCode?: string;
  edition: string;
  licensee: string;
  seats: number;
  expiresAt: number;
  token: string;
  certificate?: Record<string, unknown> | null;
  boundDevices: SelfServiceBoundDevice[];
}

const PLANS: CheckoutPlan[] = [
  { tier: 'pro_lifetime', planId: 'pro_lifetime', currency: 'CNY', priceMinor: 7900, minQty: 1, maxQty: 1 },
  { tier: 'pro_yearly', planId: 'pro_yearly', currency: 'CNY', priceMinor: 2900, minQty: 1, maxQty: 3 },
  { tier: 'team_seat', planId: 'team_seat', currency: 'CNY', priceMinor: 19900, minQty: 1, maxQty: 200 },
  { tier: 'pro_lifetime', planId: 'pro_lifetime_usd', currency: 'USD', priceMinor: 1299, minQty: 1, maxQty: 1 },
  { tier: 'pro_yearly', planId: 'pro_yearly_usd', currency: 'USD', priceMinor: 499, minQty: 1, maxQty: 3 },
  { tier: 'team_seat', planId: 'team_seat_usd', currency: 'USD', priceMinor: 2900, minQty: 1, maxQty: 200 },
];

const detectedChannel = ref<AppInfoDto['distributionChannel'] | undefined>(undefined);
const isMacAppStoreMode = computed(
  () =>
    props.distributionChannel === 'macAppStore' ||
    detectedChannel.value === 'macAppStore' ||
    isAppStoreBuild(),
);
const isHarmonyMode = computed(
  () =>
    !isMacAppStoreMode.value &&
    (props.distributionChannel === 'harmonyos' ||
      detectedChannel.value === 'harmonyos' ||
      isHarmonyRuntime()),
);
const checkoutMode = computed<'macAppStore' | 'harmonyos' | 'direct'>(() => {
  if (isMacAppStoreMode.value) return 'macAppStore';
  if (isHarmonyMode.value) return 'harmonyos';
  return 'direct';
});

// Native StoreKit 2 state (Mac App Store)
const masLoading = ref(false);
const masBusy = ref(false);
const masProducts = shallowRef<StoreKitProduct[]>([]);
const masEntitlement = shallowRef<StoreKitEntitlementStatus | null>(null);
const masNotice = ref('');
const masVisibleProducts = computed<StoreKitProduct[]>(() =>
  masProducts.value.length > 0 ? masProducts.value : masEntitlement.value?.products ?? [],
);

// Native Huawei IAP state (HarmonyOS AppGallery)
const huaweiLoading = ref(false);
const huaweiBusy = ref(false);
const huaweiStatus = shallowRef<HuaweiIapStatusDto | null>(null);
const huaweiProducts = shallowRef<HuaweiIapProduct[]>([]);
const huaweiRestoredIds = ref<string[]>([]);
const huaweiNotice = ref('');

const activeSection = ref<'checkout' | 'selfService'>('checkout');
const currency = ref<CheckoutCurrency>('CNY');
const selectedTier = ref<PlanTier>('pro_lifetime');
const quantity = ref(1);
const payChannel = ref<PayChannel>('wechat');
const licenseeName = ref('');
const contactEmail = ref('');

const step = ref<'select' | 'paying' | 'paid'>('select');
const busy = ref(false);
const orderId = ref('');
const orderToken = ref('');
const orderCurrency = ref<CheckoutCurrency>('CNY');
const amountFen = ref(0);
const paymentMode = ref<'official_api' | 'manual_qr' | 'manual_checkout'>('manual_qr');
const qrCodeUrl = ref('');
const checkoutUrl = ref('');
const qrSvgUrl = computed(() => (qrCodeUrl.value ? renderQrSvgDataUrl(qrCodeUrl.value) : null));
const activatedLicenseId = ref('');

// Self-service recovery & device unbind state
const ssEmail = ref('');
const ssCode = ref('');
const ssSendingCode = ref(false);
const ssCodeSentMsg = ref('');
const ssRecovering = ref(false);
const ssError = ref('');
const ssLicenses = ref<SelfServiceLicenseItem[]>([]);
const ssUnbindingKey = ref('');

// Electronic invoice form state after payment
const invoiceOpen = ref(false);
const invoiceType = ref<'personal' | 'enterprise_normal' | 'enterprise_special'>('personal');
const invoiceTitle = ref('');
const invoiceTaxId = ref('');
const invoiceEmail = ref('');
const invoiceStatus = ref<'idle' | 'submitting' | 'requested'>('idle');
const invoiceRequestId = ref('');

let pollTimer: number | null = null;
let pollInFlight = false;
let pollStartedAt = 0;
let activeFetchCtrl: AbortController | null = null;
const consecutivePollFailures = ref(0);
const pollStatusError = ref('');
const pollTimedOut = ref(false);

const currencyPlans = computed(() => PLANS.filter((p) => p.currency === currency.value));
const selectedPlan = computed(
  () => currencyPlans.value.find((p) => p.tier === selectedTier.value) ?? currencyPlans.value[0],
);
const totalMinor = computed(() => selectedPlan.value.priceMinor * quantity.value);

function formatMoney(minor: number, curr: CheckoutCurrency): string {
  const major = minor / 100;
  if (curr === 'USD') return `$${major.toFixed(2)}`;
  return Number.isInteger(major) ? `¥${major}` : `¥${major.toFixed(2)}`;
}

function selectCurrency(next: CheckoutCurrency) {
  if (currency.value === next) return;
  currency.value = next;
  if (next === 'USD' && (payChannel.value === 'wechat' || payChannel.value === 'alipay')) {
    payChannel.value = 'stripe';
  } else if (next === 'CNY' && (payChannel.value === 'paddle' || payChannel.value === 'paypal')) {
    payChannel.value = 'wechat';
  }
}

function selectPayChannel(method: PayChannel) {
  payChannel.value = method;
  if ((method === 'wechat' || method === 'alipay') && currency.value !== 'CNY') {
    currency.value = 'CNY';
  } else if ((method === 'paddle' || method === 'paypal') && currency.value === 'CNY') {
    currency.value = 'USD';
  }
}

watch(selectedPlan, (p) => {
  quantity.value = Math.max(p.minQty, Math.min(p.maxQty, quantity.value));
});

async function fetchWithTimeout(
  url: string,
  init: Parameters<typeof fetch>[1] = {},
  timeoutMs = FETCH_TIMEOUT_MS,
): Promise<Response> {
  const ctrl = new AbortController();
  activeFetchCtrl = ctrl;
  const timerId = window.setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    return await fetch(url, { ...init, signal: ctrl.signal });
  } finally {
    window.clearTimeout(timerId);
    if (activeFetchCtrl === ctrl) {
      activeFetchCtrl = null;
    }
  }
}

function stopPolling() {
  if (pollTimer !== null) {
    window.clearInterval(pollTimer);
    pollTimer = null;
  }
  if (activeFetchCtrl) {
    activeFetchCtrl.abort();
    activeFetchCtrl = null;
  }
}

async function loadNativeStoreState() {
  if (!props.distributionChannel && !detectedChannel.value) {
    const info = await getAppInfo().catch(() => null);
    if (info?.distributionChannel) {
      detectedChannel.value = info.distributionChannel;
    }
  }
  if (isMacAppStoreMode.value) {
    masLoading.value = true;
    masNotice.value = '';
    try {
      const [ent, prods] = await Promise.all([
        storekitEntitlementStatus().catch(() => null),
        storekitQueryProducts().catch(() => []),
      ]);
      masEntitlement.value = ent;
      masProducts.value = Array.isArray(prods) ? prods : [];
      if (ent?.message) masNotice.value = localizeDisplayText(ent.message);
    } finally {
      masLoading.value = false;
    }
    return;
  }
  if (isHarmonyMode.value) {
    huaweiLoading.value = true;
    huaweiNotice.value = '';
    try {
      const st = await getHuaweiIapStatus();
      huaweiStatus.value = st;
      if (st.enabled) {
        const res = await listHuaweiIapProducts();
        huaweiProducts.value = Array.isArray(res.products) ? res.products : [];
        if (res.message) huaweiNotice.value = localizeDisplayText(res.message);
      } else {
        huaweiProducts.value = [];
        if (st.message) huaweiNotice.value = localizeDisplayText(st.message);
      }
    } catch (err) {
      huaweiNotice.value = formatUserError(err);
    } finally {
      huaweiLoading.value = false;
    }
  }
}

async function handleMacStorePurchase(productId: string) {
  if (masBusy.value || !isMacAppStoreMode.value) return;
  masBusy.value = true;
  masNotice.value = '';
  try {
    const res = await storekitPurchaseProduct(productId);
    if (res.ok) {
      masEntitlement.value = await storekitEntitlementStatus().catch(() => masEntitlement.value);
      const lic = await getLicenseStatus().catch(() => null);
      if (lic) emit('activated', lic);
      emit('notify', tr('App Store 购买成功，专业版权益已激活', 'App Store purchase completed; Pro entitlement activated'), 'success');
    } else if (res.status === 'cancelled') {
      masNotice.value = tr('已取消购买', 'Purchase cancelled');
    } else {
      const msg = res.error ? localizeDisplayText(res.error) : tr('App Store 购买未完成', 'App Store purchase did not complete');
      masNotice.value = msg;
      emit('notify', msg, 'error');
    }
  } catch (err) {
    const msg = formatUserError(err);
    masNotice.value = msg;
    emit('notify', msg, 'error');
  } finally {
    masBusy.value = false;
  }
}

async function handleMacStoreRestore() {
  if (masBusy.value || !isMacAppStoreMode.value) return;
  masBusy.value = true;
  masNotice.value = '';
  try {
    const ent = await storekitRestorePurchases();
    masEntitlement.value = ent;
    if (ent.entitled) {
      const lic = await getLicenseStatus().catch(() => null);
      if (lic) emit('activated', lic);
      emit('notify', tr('已从 App Store 恢复您的购买记录', 'Purchases restored from App Store'), 'success');
    } else {
      const msg = tr('未检测到已购买的 App Store 项目', 'No previous App Store purchases found');
      masNotice.value = msg;
      emit('notify', msg, 'info');
    }
  } catch (err) {
    const msg = formatUserError(err);
    masNotice.value = msg;
    emit('notify', msg, 'error');
  } finally {
    masBusy.value = false;
  }
}

async function handleHuaweiPurchase(productId: string) {
  if (huaweiBusy.value || !isHarmonyMode.value) return;
  huaweiBusy.value = true;
  huaweiNotice.value = '';
  try {
    const res = await purchaseHuaweiIapProduct(productId);
    if (res.ok) {
      if (!huaweiRestoredIds.value.includes(res.productId)) {
        huaweiRestoredIds.value = [...huaweiRestoredIds.value, res.productId];
      }
      const lic = await getLicenseStatus().catch(() => null);
      if (lic) emit('activated', lic);
      emit('notify', tr('华为应用内购买已完成', 'AppGallery in-app purchase completed'), 'success');
    } else {
      const msg = res.message
        ? localizeDisplayText(res.message)
        : tr('应用内购买未完成', 'In-app purchase did not complete');
      huaweiNotice.value = msg;
      emit('notify', msg, res.status === 'cancelled' ? 'info' : 'error');
    }
  } catch (err) {
    const msg = formatUserError(err);
    huaweiNotice.value = msg;
    emit('notify', msg, 'error');
  } finally {
    huaweiBusy.value = false;
  }
}

async function handleHuaweiRestore() {
  if (huaweiBusy.value || !isHarmonyMode.value) return;
  huaweiBusy.value = true;
  huaweiNotice.value = '';
  try {
    const res = await restoreHuaweiIapPurchases();
    huaweiRestoredIds.value = Array.isArray(res.restoredProductIds) ? res.restoredProductIds : [];
    if (res.ok && huaweiRestoredIds.value.length > 0) {
      const lic = await getLicenseStatus().catch(() => null);
      if (lic) emit('activated', lic);
      emit('notify', tr('已恢复华为应用市场购买权益', 'Restored AppGallery purchases'), 'success');
    } else {
      const msg = res.message
        ? localizeDisplayText(res.message)
        : tr('未找到可恢复的购买记录', 'No restorable purchases found');
      huaweiNotice.value = msg;
      emit('notify', msg, 'info');
    }
  } catch (err) {
    const msg = formatUserError(err);
    huaweiNotice.value = msg;
    emit('notify', msg, 'error');
  } finally {
    huaweiBusy.value = false;
  }
}

watch(
  () => props.open,
  (val) => {
    if (!val) {
      stopPolling();
      pollInFlight = false;
    } else {
      activeSection.value = 'checkout';
      step.value = 'select';
      invoiceOpen.value = false;
      invoiceStatus.value = 'idle';
      consecutivePollFailures.value = 0;
      pollStatusError.value = '';
      pollTimedOut.value = false;
      ssError.value = '';
      ssCodeSentMsg.value = '';
      void loadNativeStoreState();
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  stopPolling();
});

async function createOrder() {
  if (busy.value) return;
  if (!licenseeName.value.trim() && !contactEmail.value.trim()) {
    emit(
      'notify',
      tr('请填写授权持有人姓名/企业名称或联系邮箱', 'Please enter licensee name or contact email'),
      'error',
    );
    return;
  }
  busy.value = true;
  try {
    const plan = selectedPlan.value;
    const resp = await fetchWithTimeout(`${LICENSE_API_BASE}/api/v1/checkout`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        planId: plan.planId,
        currency: plan.currency,
        quantity: quantity.value,
        paymentMethod: payChannel.value,
        payChannel: payChannel.value,
        licenseeName: licenseeName.value.trim(),
        contactEmail: contactEmail.value.trim(),
      }),
    });
    const data = (await resp.json().catch(() => ({}))) as {
      ok?: boolean;
      error?: string;
      order?: { orderId: string; amountFen?: number; amountMinor?: number; currency?: string; checkoutUrl?: string | null };
      payment?: { mode: 'official_api' | 'manual_qr' | 'manual_checkout'; qrCodeUrl?: string | null; checkoutUrl?: string | null; approveUrl?: string | null };
      orderToken?: string;
    };
    if (!resp.ok || !data.ok || !data.order || !data.orderToken) {
      throw new Error(data.error || `HTTP ${resp.status}`);
    }
    orderId.value = data.order.orderId;
    orderToken.value = data.orderToken;
    orderCurrency.value = data.order.currency === 'USD' ? 'USD' : 'CNY';
    amountFen.value = data.order.amountMinor ?? data.order.amountFen ?? totalMinor.value;
    paymentMode.value =
      data.payment?.mode === 'official_api'
        ? 'official_api'
        : data.payment?.mode === 'manual_checkout'
          ? 'manual_checkout'
          : 'manual_qr';
    qrCodeUrl.value = data.payment?.qrCodeUrl || '';
    checkoutUrl.value = data.payment?.checkoutUrl || data.payment?.approveUrl || data.order.checkoutUrl || '';
    invoiceTitle.value = licenseeName.value.trim();
    invoiceEmail.value = contactEmail.value.trim();
    consecutivePollFailures.value = 0;
    pollStatusError.value = '';
    pollTimedOut.value = false;
    step.value = 'paying';
    startPolling();
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    busy.value = false;
  }
}

async function openGatewayCheckout() {
  if (!checkoutUrl.value) return;
  try {
    await openExternalUrl(checkoutUrl.value);
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

async function requestRecoveryCode() {
  if (ssSendingCode.value) return;
  const email = ssEmail.value.trim();
  if (!email) {
    ssError.value = t('fbEmailLabel');
    return;
  }
  ssSendingCode.value = true;
  ssError.value = '';
  ssCodeSentMsg.value = '';
  try {
    const resp = await fetchWithTimeout(`${LICENSE_API_BASE}/api/v1/self-service/request-code`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email }),
    });
    const data = (await resp.json().catch(() => ({}))) as { ok?: boolean; error?: string; message?: string };
    if (!resp.ok || !data.ok) {
      throw new Error(data.error || data.message || `HTTP ${resp.status}`);
    }
    ssCodeSentMsg.value = data.message || t('license.global.sendCode');
    emit('notify', ssCodeSentMsg.value, 'success');
  } catch (err) {
    ssError.value = formatUserError(err);
    emit('notify', ssError.value, 'error');
  } finally {
    ssSendingCode.value = false;
  }
}

async function verifyAndRecoverLicenses() {
  if (ssRecovering.value) return;
  const email = ssEmail.value.trim();
  const code = ssCode.value.trim();
  if (!email || !code) return;
  ssRecovering.value = true;
  ssError.value = '';
  try {
    const resp = await fetchWithTimeout(`${LICENSE_API_BASE}/api/v1/self-service/recover`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email, code }),
    });
    const data = (await resp.json().catch(() => ({}))) as {
      ok?: boolean;
      error?: string;
      message?: string;
      licenses?: SelfServiceLicenseItem[];
    };
    if (!resp.ok || !data.ok) {
      throw new Error(data.message || data.error || `HTTP ${resp.status}`);
    }
    ssLicenses.value = Array.isArray(data.licenses) ? data.licenses : [];
    emit('notify', `${t('license.global.verifyRecover')}: ${ssLicenses.value.length}`, 'success');
  } catch (err) {
    ssError.value = formatUserError(err);
    emit('notify', ssError.value, 'error');
  } finally {
    ssRecovering.value = false;
  }
}

async function activateRecoveredLicense(lic: SelfServiceLicenseItem) {
  try {
    const rawCert = lic.certificate ? JSON.stringify(lic.certificate, null, 2) : lic.token;
    const status = await activateLicense(rawCert);
    emit('activated', status);
    emit(
      'notify',
      t('licenseActivatedToast', { licensee: status.licensee || '-', edition: status.edition }),
      'success',
    );
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

async function unbindRecoveredDevice(lic: SelfServiceLicenseItem, device: SelfServiceBoundDevice) {
  const key = `${lic.licenseId}:${device.deviceId}`;
  if (ssUnbindingKey.value) return;
  ssUnbindingKey.value = key;
  ssError.value = '';
  try {
    const resp = await fetchWithTimeout(`${LICENSE_API_BASE}/api/v1/self-service/unbind-device`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        email: ssEmail.value.trim(),
        code: ssCode.value.trim(),
        licenseId: lic.licenseId,
        deviceId: device.deviceId,
      }),
    });
    const data = (await resp.json().catch(() => ({}))) as {
      ok?: boolean;
      error?: string;
      message?: string;
    };
    if (!resp.ok || !data.ok) {
      throw new Error(data.message || data.error || `HTTP ${resp.status}`);
    }
    ssLicenses.value = ssLicenses.value.map((item) =>
      item.licenseId === lic.licenseId
        ? { ...item, boundDevices: item.boundDevices.filter((d) => d.deviceId !== device.deviceId) }
        : item,
    );
    ssCode.value = '';
    emit('notify', `${t('license.global.unbindDevice')}: ${device.deviceName || device.deviceId}`, 'success');
  } catch (err) {
    ssError.value = formatUserError(err);
    emit('notify', ssError.value, 'error');
  } finally {
    ssUnbindingKey.value = '';
  }
}

async function pollOrderOnce(manual = false) {
  if (!orderId.value || !orderToken.value || step.value !== 'paying') return;
  if (pollInFlight) return;
  if (!manual && pollStartedAt > 0 && Date.now() - pollStartedAt >= MAX_POLL_DURATION_MS) {
    stopPolling();
    pollTimedOut.value = true;
    pollStatusError.value = tr(
      '自动状态轮询已超过 15 分钟并暂停。如已完成付款，请点击下方「重试检查」。',
      'Automatic status polling paused after 15 minutes. If you have completed payment, click "Retry Check" below.',
    );
    return;
  }
  pollInFlight = true;
  try {
    const resp = await fetchWithTimeout(
      `${LICENSE_API_BASE}/api/v1/orders/${encodeURIComponent(orderId.value)}`,
      {
        headers: { 'X-Order-Token': orderToken.value },
      },
    );
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status}`);
    }
    const data = (await resp.json().catch(() => ({}))) as {
      ok?: boolean;
      order?: {
        status: string;
        licenseId?: string | null;
        licenseToken?: string | null;
        certificate?: Record<string, unknown> | null;
      };
    };
    consecutivePollFailures.value = 0;
    pollStatusError.value = '';
    pollTimedOut.value = false;
    const ord = data.order;
    if (!ord) return;
    if (ord.status === 'paid' && ord.licenseToken) {
      stopPolling();
      const rawCert = ord.certificate ? JSON.stringify(ord.certificate, null, 2) : ord.licenseToken;
      const status = await activateLicense(rawCert);
      activatedLicenseId.value = ord.licenseId || status.licenseId || '';
      step.value = 'paid';
      emit('activated', status);
      emit(
        'notify',
        tr(
          '支付已确认！已自动签发并导入数字签名离线商业授权证书',
          'Payment confirmed! Digitally signed offline commercial license automatically activated',
        ),
        'success',
      );
    } else if (ord.status === 'expired') {
      stopPolling();
      emit('notify', tr('订单已过期，请重新下单', 'Order expired; please create a new order'), 'error');
      step.value = 'select';
    }
  } catch (err) {
    if (!props.open || step.value !== 'paying') return;
    consecutivePollFailures.value += 1;
    if (manual || consecutivePollFailures.value >= POLL_FAILURE_BANNER_THRESHOLD) {
      pollStatusError.value = t('msg.license.verifyPaymentFailed', { error: formatUserError(err) });
    }
  } finally {
    pollInFlight = false;
  }
}

function startPolling() {
  stopPolling();
  pollStartedAt = Date.now();
  pollTimedOut.value = false;
  pollTimer = window.setInterval(() => {
    void pollOrderOnce(false);
  }, 3000);
}

function retryPolling() {
  consecutivePollFailures.value = 0;
  pollStatusError.value = '';
  pollTimedOut.value = false;
  if (pollTimer === null) {
    startPolling();
  }
  void pollOrderOnce(true);
}

async function submitInvoiceRequest() {
  if (invoiceStatus.value === 'submitting') return;
  invoiceStatus.value = 'submitting';
  try {
    const resp = await fetchWithTimeout(`${LICENSE_API_BASE}/api/v1/invoices/request`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'X-Order-Token': orderToken.value,
      },
      body: JSON.stringify({
        orderId: orderId.value,
        invoiceType: invoiceType.value,
        title: invoiceTitle.value.trim(),
        taxId: invoiceTaxId.value.trim(),
        receiverEmail: invoiceEmail.value.trim(),
      }),
    });
    const data = (await resp.json().catch(() => ({}))) as {
      ok?: boolean;
      error?: string;
      invoice?: { invoiceRequestId: string };
    };
    if (!resp.ok || !data.ok) {
      throw new Error(data.error || `HTTP ${resp.status}`);
    }
    invoiceRequestId.value = data.invoice?.invoiceRequestId || '';
    invoiceStatus.value = 'requested';
    emit(
      'notify',
      tr('电子发票申请已提交，开具后将发送至您的邮箱', 'Electronic invoice request submitted'),
      'success',
    );
  } catch (err) {
    invoiceStatus.value = 'idle';
    emit('notify', formatUserError(err), 'error');
  }
}

async function openPortalCheckout() {
  try {
    await openExternalUrl('https://fwpt.cn/cleardiff.html#pricing');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}
</script>

<template>
  <div v-if="open" class="cd-buy-mask" @mousedown.self="emit('close')">
    <!-- Mode A: Mac App Store Native StoreKit 2 Checkout (strict Apple Guidelines 2.4.5(vi) & 3.1.1: zero external links / .cdlic / third-party pay) -->
    <div
      v-if="checkoutMode === 'macAppStore'"
      class="cd-buy-card"
      role="dialog"
      aria-modal="true"
      data-testid="mas-iap-checkout"
    >
      <header class="cd-buy-head">
        <div>
          <h3>{{ tr('App Store 专业版升级', 'App Store Pro Upgrade') }}</h3>
          <p class="cd-buy-sub">
            {{ tr('通过 Apple App Store 安全结算与恢复购买', 'Secure billing and purchase restoration via the Apple App Store') }}
          </p>
        </div>
        <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </header>
      <div class="cd-buy-body">
        <div v-if="masEntitlement?.entitled" class="cd-ss-info" role="status" data-testid="mas-iap-entitled">
          ✓ {{ tr('当前 Apple 账号已激活专业版权益', 'Pro entitlement is active for your Apple Account') }}
          <span v-if="masEntitlement.activeProductId" class="mono"> ({{ masEntitlement.activeProductId }})</span>
        </div>

        <div v-if="masLoading" class="cd-manual-box">
          {{ tr('正在加载 App Store 商品列表...', 'Loading App Store products...') }}
        </div>
        <div v-else-if="masVisibleProducts.length === 0" class="cd-manual-box">
          {{ tr('暂未获取到可购买的 App Store 商品，请稍后重试或点击恢复购买。', 'No App Store products are currently available. Please try again later or restore previous purchases.') }}
        </div>
        <div v-else class="cd-buy-plans">
          <div v-for="prod in masVisibleProducts" :key="prod.productId" class="cd-plan-btn">
            <div class="cd-plan-top">
              <strong>{{ prod.displayName }}</strong>
              <span class="stat-pill blue">{{ prod.displayPrice }}</span>
            </div>
            <div v-if="prod.description" class="cd-plan-desc">{{ prod.description }}</div>
            <div style="display: flex; justify-content: flex-end; margin-top: 8px">
              <button
                type="button"
                class="btn sm primary"
                :data-testid="`btn-mas-iap-buy-${prod.productId}`"
                :disabled="masBusy || !prod.isAvailable"
                @click="handleMacStorePurchase(prod.productId)"
              >
                {{ masBusy ? t('fbBusy') : tr('立即购买', 'Purchase') }}
              </button>
            </div>
          </div>
        </div>

        <div v-if="masNotice" class="cd-manual-box" role="status">{{ masNotice }}</div>

        <div class="cd-buy-summary">
          <button
            type="button"
            class="btn sm"
            data-testid="btn-mas-iap-restore"
            :disabled="masBusy || masLoading"
            @click="handleMacStoreRestore"
          >
            {{ tr('恢复已购买项目', 'Restore Purchases') }}
          </button>
          <button type="button" class="btn ghost sm" @click="emit('close')">
            {{ t('close') }}
          </button>
        </div>
      </div>
    </div>

    <!-- Mode B: HarmonyOS AppGallery Native Huawei IAP Checkout (clean free/offline fallback when disabled) -->
    <div
      v-else-if="checkoutMode === 'harmonyos'"
      class="cd-buy-card"
      role="dialog"
      aria-modal="true"
      data-testid="harmony-iap-checkout"
    >
      <header class="cd-buy-head">
        <div>
          <h3>{{ tr('应用内购买与授权', 'In-App Purchases & Access') }}</h3>
          <p class="cd-buy-sub">
            {{ tr('华为应用市场官方应用内购买通道', 'Official AppGallery In-App Purchase channel') }}
          </p>
        </div>
        <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </header>
      <div class="cd-buy-body">
        <div v-if="huaweiLoading" class="cd-manual-box">
          {{ tr('正在查询应用内购买服务状态...', 'Checking in-app purchase availability...') }}
        </div>
        <template v-else-if="huaweiStatus?.enabled">
          <div v-if="huaweiRestoredIds.length > 0" class="cd-ss-info" role="status">
            ✓ {{ tr('已激活项目', 'Active items') }}: {{ huaweiRestoredIds.join(', ') }}
          </div>
          <div v-if="huaweiProducts.length === 0" class="cd-manual-box">
            {{ tr('暂未返回可购买商品列表，请稍后重试。', 'No purchasable products returned. Please try again later.') }}
          </div>
          <div v-else class="cd-buy-plans">
            <div v-for="prod in huaweiProducts" :key="prod.productId" class="cd-plan-btn">
              <div class="cd-plan-top">
                <strong>{{ prod.name }}</strong>
                <span class="stat-pill blue">{{ prod.localPrice }}</span>
              </div>
              <div v-if="prod.description" class="cd-plan-desc">{{ prod.description }}</div>
              <div style="display: flex; justify-content: flex-end; margin-top: 8px">
                <button
                  type="button"
                  class="btn sm primary"
                  :data-testid="`btn-huawei-iap-buy-${prod.productId}`"
                  :disabled="huaweiBusy || !prod.isAvailable"
                  @click="handleHuaweiPurchase(prod.productId)"
                >
                  {{ huaweiBusy ? t('fbBusy') : tr('立即购买', 'Purchase') }}
                </button>
              </div>
            </div>
          </div>
          <div v-if="huaweiNotice" class="cd-manual-box" role="status">{{ huaweiNotice }}</div>
          <div class="cd-buy-summary">
            <button
              type="button"
              class="btn sm"
              data-testid="btn-huawei-iap-restore"
              :disabled="huaweiBusy"
              @click="handleHuaweiRestore"
            >
              {{ tr('恢复购买', 'Restore Purchases') }}
            </button>
            <button type="button" class="btn ghost sm" @click="emit('close')">
              {{ t('close') }}
            </button>
          </div>
        </template>
        <template v-else>
          <div class="cd-ss-info" data-testid="harmony-free-offline-notice">
            <strong>{{ tr('当前为免费纯离线版本', 'Free 100% Offline Edition') }}</strong>
            <p style="margin: 6px 0 0">
              {{
                tr(
                  '本版本所有核心文件、文件夹、文本、表格、十六进制与图片对比合并能力均完全免费且纯本地离线运行，无需额外内购。',
                  'All core folder, text, table, hex, and image compare & merge features run 100% free and offline on this device with no purchase required.',
                )
              }}
            </p>
            <p v-if="huaweiNotice" style="margin: 6px 0 0; opacity: 0.85">{{ huaweiNotice }}</p>
          </div>
          <div class="cd-buy-summary">
            <span />
            <button type="button" class="btn primary sm" @click="emit('close')">{{ t('close') }}</button>
          </div>
        </template>
      </div>
    </div>

    <!-- Mode C: Direct Desktop Commercial License Checkout & Self-Service Recovery -->
    <div v-else class="cd-buy-card" role="dialog" aria-modal="true">
      <header class="cd-buy-head">
        <div>
          <h3>{{ tr('购买商业授权（支付后自动导入离线证书）', 'Purchase Commercial License (Auto-Activated)') }}</h3>
          <p class="cd-buy-sub">
            {{
              tr(
                '明码标价 · 微信/支付宝实时发证 · 数字签名离线证书 · 14 日缺陷退款保障',
                'Transparent pricing · Instant digitally signed offline license · 14-day refund policy',
              )
            }}
          </p>
        </div>
        <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </header>

      <div class="cd-buy-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          class="cd-buy-tab"
          data-testid="btn-checkout-tab"
          :class="{ active: activeSection === 'checkout' }"
          :aria-selected="activeSection === 'checkout'"
          @click="activeSection = 'checkout'"
        >
          {{ t('aboutLicenseTab') }}
        </button>
        <button
          type="button"
          role="tab"
          class="cd-buy-tab"
          data-testid="btn-self-service-tab"
          :class="{ active: activeSection === 'selfService' }"
          :aria-selected="activeSection === 'selfService'"
          @click="activeSection = 'selfService'"
        >
          {{ t('license.global.selfServiceTitle') }}
        </button>
      </div>

      <div class="cd-buy-body">
        <!-- Self-Service License Recovery & Device Management -->
        <section
          v-if="activeSection === 'selfService'"
          class="cd-ss-panel"
          data-testid="self-service-panel"
        >
          <div class="cd-ss-row">
            <label class="form-row" style="flex: 1">
              <span>{{ t('fbEmailLabel') }}</span>
              <input
                v-model="ssEmail"
                type="email"
                class="input"
                data-testid="self-service-email-input"
                placeholder="you@company.com"
                @keydown.enter="requestRecoveryCode"
              />
            </label>
            <button
              type="button"
              class="btn sm primary cd-ss-btn"
              data-testid="btn-self-service-send-code"
              :disabled="ssSendingCode || !ssEmail.trim()"
              @click="requestRecoveryCode"
            >
              {{ ssSendingCode ? t('fbBusy') : t('license.global.sendCode') }}
            </button>
          </div>

          <div v-if="ssCodeSentMsg" class="cd-ss-info" role="status">{{ ssCodeSentMsg }}</div>

          <div class="cd-ss-row">
            <label class="form-row" style="flex: 1">
              <span>{{ t('license.global.verifyRecover') }}</span>
              <input
                v-model="ssCode"
                type="text"
                inputmode="numeric"
                maxlength="6"
                class="input mono"
                data-testid="self-service-code-input"
                placeholder="000000"
                @keydown.enter="verifyAndRecoverLicenses"
              />
            </label>
            <button
              type="button"
              class="btn sm primary cd-ss-btn"
              data-testid="btn-self-service-recover"
              :disabled="ssRecovering || !ssEmail.trim() || ssCode.trim().length < 6"
              @click="verifyAndRecoverLicenses"
            >
              {{ ssRecovering ? t('fbBusy') : t('license.global.verifyRecover') }}
            </button>
          </div>

          <div v-if="ssError" class="cd-poll-error" role="alert">{{ ssError }}</div>

          <div v-if="ssLicenses.length > 0" class="cd-ss-list">
            <div v-for="lic in ssLicenses" :key="lic.licenseId" class="cd-ss-lic-card">
              <div class="cd-ss-lic-head">
                <div>
                  <strong class="mono">{{ lic.licenseId }}</strong>
                  <span class="stat-pill blue" style="margin-left: 6px">{{ lic.edition }}</span>
                  <span class="stat-pill" style="margin-left: 6px">
                    {{ t('licenseSeatsLabel') }}: {{ lic.seats > 0 ? lic.seats : t('licenseSeatsUnlimited') }}
                  </span>
                </div>
                <button
                  type="button"
                  class="btn sm primary"
                  data-testid="btn-self-service-activate"
                  @click="activateRecoveredLicense(lic)"
                >
                  {{ t('apply') }}
                </button>
              </div>
              <div class="cd-ss-lic-meta">{{ lic.licensee }}</div>

              <div v-if="lic.boundDevices.length > 0" class="cd-ss-devices">
                <div v-for="dev in lic.boundDevices" :key="dev.deviceId" class="cd-ss-dev-row">
                  <div class="cd-ss-dev-info">
                    <span class="cd-ss-dev-name">{{ dev.deviceName || dev.deviceId }}</span>
                    <span class="mono cd-ss-dev-id">{{ dev.deviceId }}</span>
                  </div>
                  <button
                    type="button"
                    class="btn sm danger"
                    data-testid="btn-self-service-unbind"
                    :disabled="Boolean(ssUnbindingKey) || ssCode.trim().length < 6"
                    @click="unbindRecoveredDevice(lic, dev)"
                  >
                    {{ t('license.global.unbindDevice') }}
                  </button>
                </div>
              </div>
            </div>
          </div>
        </section>

        <!-- Step 1: Select Currency, Plan, Payment Method & Licensee -->
        <template v-else-if="step === 'select'">
          <div class="cd-currency-row" role="group">
            <button
              type="button"
              class="btn sm"
              data-testid="checkout-currency-cny"
              :class="{ active: currency === 'CNY', primary: currency === 'CNY' }"
              @click="selectCurrency('CNY')"
            >
              {{ t('license.global.currencyCny') }}
            </button>
            <button
              type="button"
              class="btn sm"
              data-testid="checkout-currency-usd"
              :class="{ active: currency === 'USD', primary: currency === 'USD' }"
              @click="selectCurrency('USD')"
            >
              {{ t('license.global.currencyUsd') }}
            </button>
          </div>

          <div class="cd-buy-plans">
            <button
              v-for="plan in currencyPlans"
              :key="plan.planId"
              type="button"
              class="cd-plan-btn"
              :data-testid="`checkout-plan-${plan.planId}`"
              :class="{ active: selectedTier === plan.tier }"
              @click="selectedTier = plan.tier"
            >
              <div class="cd-plan-top">
                <strong>
                  {{
                    plan.tier === 'pro_lifetime'
                      ? t('licenseEditionProLifetime')
                      : plan.tier === 'pro_yearly'
                        ? t('licenseEditionProYearly')
                        : t('licenseEditionTeam')
                  }}
                </strong>
                <span
                  class="stat-pill"
                  :class="plan.tier === 'pro_lifetime' ? 'green' : plan.tier === 'pro_yearly' ? 'blue' : 'purple'"
                >
                  {{ formatMoney(plan.priceMinor, plan.currency) }}<template v-if="plan.tier === 'pro_yearly'"> / {{ tr('年', 'yr') }}</template><template v-else-if="plan.tier === 'team_seat'"> / {{ tr('席位', 'seat') }}</template>
                </span>
              </div>
              <div class="cd-plan-desc">
                {{
                  plan.tier === 'pro_lifetime'
                    ? tr('一次买断永久使用（个人最多 3 台设备）', 'One-time lifetime license (up to 3 personal devices)')
                    : plan.tier === 'pro_yearly'
                      ? tr('累计满 3 年自动升级为永久买断版', 'Auto-upgrades to Lifetime after 3 cumulative years')
                      : tr('永久席位，含无头 CLI 许可、企业策略与对公开票', 'Perpetual seat incl. headless CLI, IT policy & VAT invoice')
                }}
              </div>
            </button>
          </div>

          <div class="cd-buy-grid">
            <label class="form-row">
              <span>{{ tr('授权持有人 / 企业名称', 'Licensee / Organization') }}</span>
              <input v-model="licenseeName" class="input" :placeholder="tr('例：张三 / 某科技有限公司', 'e.g. Jane Doe / Acme Ltd.')" />
            </label>
            <label class="form-row">
              <span>{{ tr('接收邮箱（证书备份与电子发票）', 'Email (certificate backup & invoice)') }}</span>
              <input v-model="contactEmail" type="email" class="input" placeholder="you@company.com" />
            </label>
          </div>

          <div class="cd-pay-methods-section">
            <div class="cd-pay-methods-label">{{ tr('支付方式', 'Payment Method') }}</div>
            <div class="cd-pay-methods-grid">
              <button
                type="button"
                class="btn sm cd-pay-method-btn"
                data-testid="pay-method-wechat"
                :class="{ active: payChannel === 'wechat' }"
                @click="selectPayChannel('wechat')"
              >
                {{ tr('微信支付', 'WeChat Pay') }}
              </button>
              <button
                type="button"
                class="btn sm cd-pay-method-btn"
                data-testid="pay-method-alipay"
                :class="{ active: payChannel === 'alipay' }"
                @click="selectPayChannel('alipay')"
              >
                {{ tr('支付宝', 'Alipay') }}
              </button>
              <button
                type="button"
                class="btn sm cd-pay-method-btn"
                data-testid="pay-method-stripe"
                :class="{ active: payChannel === 'stripe' }"
                @click="selectPayChannel('stripe')"
              >
                {{ t('license.global.payStripe') }}
              </button>
              <button
                type="button"
                class="btn sm cd-pay-method-btn"
                data-testid="pay-method-paddle"
                :class="{ active: payChannel === 'paddle' }"
                @click="selectPayChannel('paddle')"
              >
                {{ t('license.global.payPaddle') }}
              </button>
              <button
                type="button"
                class="btn sm cd-pay-method-btn"
                data-testid="pay-method-paypal"
                :class="{ active: payChannel === 'paypal' }"
                @click="selectPayChannel('paypal')"
              >
                {{ t('license.global.payPaypal') }}
              </button>
            </div>
          </div>

          <div v-if="selectedPlan.maxQty > 1" class="cd-buy-grid">
            <label class="form-row">
              <span>{{ selectedTier === 'pro_yearly' ? tr('购买年数 (1-3)', 'Years (1-3)') : tr('席位数量 (1-200)', 'Seats (1-200)') }}</span>
              <input v-model.number="quantity" type="number" :min="selectedPlan.minQty" :max="selectedPlan.maxQty" class="input" />
            </label>
          </div>

          <div class="cd-buy-summary">
            <span>{{ tr('应付总额', 'Total') }}: <strong>{{ formatMoney(totalMinor, selectedPlan.currency) }}</strong></span>
            <div style="display: flex; gap: 8px">
              <button type="button" class="btn ghost sm" @click="openPortalCheckout">
                <Icon name="externalLink" :size="12" /> {{ tr('浏览器打开官网', 'Open in Browser') }}
              </button>
              <button type="button" class="btn primary" :disabled="busy" @click="createOrder">
                {{ busy ? t('fbBusy') : tr('立即生成支付订单', 'Create Checkout Order') }}
              </button>
            </div>
          </div>
        </template>

        <!-- Step 2: QR Scan / Hosted International Checkout & Automatic Polling -->
        <template v-else-if="step === 'paying'">
          <div class="cd-pay-box">
            <div class="cd-pay-meta mono">
              <span>{{ tr('订单号', 'Order') }}: {{ orderId }}</span>
              <span>{{ tr('金额', 'Amount') }}: <strong>{{ formatMoney(amountFen, orderCurrency) }}</strong></span>
            </div>

            <div v-if="paymentMode === 'official_api' && checkoutUrl" class="cd-manual-box">
              <button type="button" class="btn primary sm" @click="openGatewayCheckout">
                <Icon name="externalLink" :size="12" /> {{ t('trCompletePaymentPortal') }}
              </button>
            </div>

            <div v-else-if="paymentMode === 'official_api' && qrSvgUrl" class="cd-qr-wrap">
              <img :src="qrSvgUrl" alt="Payment QR Code" class="cd-qr-img" />
              <p class="cd-pay-hint">
                {{
                  payChannel === 'wechat'
                    ? tr('请使用微信扫一扫完成支付，成功后将自动导入证书（无需手动操作）', 'Scan with WeChat Pay — your offline license will activate automatically')
                    : tr('请使用支付宝扫一扫完成支付，成功后将自动导入证书（无需手动操作）', 'Scan with Alipay — your offline license will activate automatically')
                }}
              </p>
            </div>

            <div v-else class="cd-manual-box">
              <p>
                {{
                  tr(
                    '当前支付通道处于官网人工核验模式：请点击下方前往官网支付页完成付款并备注订单号，确认到账后本窗口将自动激活证书。',
                    'Official instant QR merchant credentials are being finalized; complete payment on the official portal with your Order ID and this window will auto-activate once confirmed.',
                  )
                }}
              </p>
              <button type="button" class="btn primary sm" @click="openPortalCheckout">
                <Icon name="externalLink" :size="12" /> {{ tr('打开官网完成付款', 'Complete Payment on Portal') }}
              </button>
            </div>

            <div v-if="pollStatusError" class="cd-poll-error" role="alert">
              <span>{{ pollStatusError }}</span>
              <button type="button" class="btn sm primary" @click="retryPolling">
                {{ tr('重试检查', 'Retry Check') }}
              </button>
            </div>

            <div class="cd-pay-actions">
              <button type="button" class="btn sm" @click="pollTimedOut ? retryPolling() : pollOrderOnce(true)">
                {{ tr('立即刷新状态', 'Check Status Now') }}
              </button>
              <button type="button" class="btn ghost sm" @click="stopPolling(); step = 'select'">
                {{ tr('返回重选方案', 'Change Plan') }}
              </button>
            </div>
          </div>
        </template>

        <!-- Step 3: Activated + Optional Electronic Invoice Request -->
        <template v-else>
          <div class="cd-paid-box">
            <div class="cd-paid-title">
              <Icon name="check" :size="18" style="color: var(--diff-green, #16a34a)" />
              <strong>{{ tr('商业授权已自动激活！', 'Commercial License Activated!') }}</strong>
            </div>
            <div class="form-meta mono">
              <div>{{ tr('订单号', 'Order ID') }}: {{ orderId }}</div>
              <div>{{ t('licenseIdLabel') }}: {{ activatedLicenseId }}</div>
            </div>

            <div v-if="!invoiceOpen && invoiceStatus !== 'requested'" style="margin-top: 10px">
              <button type="button" class="btn sm" @click="invoiceOpen = true">
                {{ tr('申请电子发票（个人 / 企业普票 / 专票）', 'Request Electronic Invoice') }}
              </button>
            </div>

            <div v-else-if="invoiceStatus === 'requested'" class="form-meta" style="margin-top: 10px; border-color: var(--diff-green, #16a34a)">
              ✓ {{ tr('电子发票申请已受理', 'Invoice request submitted') }} ({{ invoiceRequestId }}) → {{ invoiceEmail }}
            </div>

            <form v-else class="cd-invoice-form" @submit.prevent="submitInvoiceRequest">
              <div class="cd-buy-grid">
                <label class="form-row">
                  <span>{{ tr('发票类型', 'Invoice Type') }}</span>
                  <select v-model="invoiceType" class="select">
                    <option value="personal">{{ tr('个人电子普票', 'Personal Electronic') }}</option>
                    <option value="enterprise_normal">{{ tr('企业增值税普票', 'Enterprise Normal VAT') }}</option>
                    <option value="enterprise_special">{{ tr('企业增值税专票', 'Enterprise Special VAT') }}</option>
                  </select>
                </label>
                <label class="form-row">
                  <span>{{ tr('接收邮箱', 'Receiver Email') }}</span>
                  <input v-model="invoiceEmail" type="email" required class="input" />
                </label>
              </div>
              <div class="cd-buy-grid">
                <label class="form-row">
                  <span>{{ tr('发票抬头', 'Invoice Title') }}</span>
                  <input v-model="invoiceTitle" required class="input" />
                </label>
                <label v-if="invoiceType !== 'personal'" class="form-row">
                  <span>{{ tr('纳税人识别号 / 统一社会信用代码', 'Tax ID / USCC') }}</span>
                  <input v-model="invoiceTaxId" required class="input mono" />
                </label>
              </div>
              <button type="submit" class="btn primary sm" :disabled="invoiceStatus === 'submitting'">
                {{ invoiceStatus === 'submitting' ? t('fbBusy') : tr('提交开票申请', 'Submit Invoice Request') }}
              </button>
            </form>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.cd-buy-mask {
  position: fixed;
  inset: 0;
  z-index: 95;
  background: rgba(15, 23, 42, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
}
.cd-buy-card {
  width: min(640px, 100%);
  max-height: 90vh;
  overflow-y: auto;
  background: var(--bg-panel, #fff);
  color: var(--text-primary, #111827);
  border: 1px solid var(--border, #d1d5db);
  border-radius: 10px;
  box-shadow: 0 22px 55px rgba(0, 0, 0, 0.35);
}
.cd-buy-head {
  padding: 12px 16px;
  border-bottom: 1px solid var(--border-subtle, #e5e7eb);
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 12px;
}
.cd-buy-head h3 {
  margin: 0;
  font-size: 14.5px;
}
.cd-buy-sub {
  margin: 3px 0 0;
  font-size: 12px;
  color: var(--text-secondary, #6b7280);
}
.cd-buy-body {
  padding: 14px 16px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.cd-buy-tabs {
  display: flex;
  gap: 6px;
  padding: 8px 16px 0;
  border-bottom: 1px solid var(--border-subtle, #e5e7eb);
}
.cd-buy-tab {
  padding: 6px 12px;
  border: none;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--text-secondary, #6b7280);
  font-size: 12.5px;
  font-weight: 600;
  cursor: pointer;
}
.cd-buy-tab.active {
  color: var(--accent, #2563eb);
  border-bottom-color: var(--accent, #2563eb);
}
.cd-currency-row {
  display: flex;
  gap: 8px;
  align-items: center;
}
.cd-pay-methods-section {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.cd-pay-methods-label {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary, #6b7280);
}
.cd-pay-methods-grid {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.cd-pay-method-btn.active {
  border-color: var(--accent, #2563eb);
  background: var(--accent-soft, rgba(37, 99, 235, 0.1));
  color: var(--accent, #2563eb);
  font-weight: 600;
}
.cd-ss-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.cd-ss-row {
  display: flex;
  align-items: flex-end;
  gap: 8px;
}
.cd-ss-btn {
  white-space: nowrap;
  height: 30px;
}
.cd-ss-info {
  padding: 8px 10px;
  border-radius: 6px;
  background: var(--diff-green-bg, rgba(22, 163, 74, 0.1));
  color: var(--diff-green, #15803d);
  font-size: 12px;
  line-height: 1.45;
}
.cd-ss-list {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.cd-ss-lic-card {
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border, #d1d5db);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.cd-ss-lic-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.cd-ss-lic-meta {
  font-size: 12px;
  color: var(--text-secondary, #6b7280);
}
.cd-ss-devices {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding-top: 6px;
  border-top: 1px solid var(--border-subtle, #e5e7eb);
}
.cd-ss-dev-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.cd-ss-dev-info {
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.cd-ss-dev-name {
  font-size: 12px;
  font-weight: 600;
}
.cd-ss-dev-id {
  font-size: 11px;
  color: var(--text-secondary, #6b7280);
}
.cd-buy-plans {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.cd-plan-btn {
  text-align: left;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border, #d1d5db);
  background: var(--bg-elevated, transparent);
  color: inherit;
  cursor: pointer;
}
.cd-plan-btn.active {
  border-color: var(--accent, #2563eb);
  box-shadow: 0 0 0 1px var(--accent, #2563eb);
}
.cd-plan-top {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
}
.cd-plan-desc {
  margin-top: 4px;
  font-size: 12px;
  color: var(--text-secondary, #6b7280);
}
.cd-buy-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
  gap: 10px;
}
.cd-buy-summary {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding-top: 10px;
  border-top: 1px solid var(--border-subtle, #e5e7eb);
  font-size: 14px;
}
.cd-pay-box,
.cd-paid-box {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.cd-pay-meta {
  display: flex;
  justify-content: space-between;
  font-size: 12.5px;
}
.cd-qr-wrap {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 12px;
  border: 1px dashed var(--border, #d1d5db);
  border-radius: 8px;
}
.cd-qr-img {
  width: 210px;
  height: 210px;
  border-radius: 6px;
  background: #fff;
}
.cd-pay-hint {
  margin: 0;
  font-size: 12px;
  text-align: center;
  color: var(--text-secondary, #6b7280);
}
.cd-manual-box {
  padding: 12px;
  border-radius: 8px;
  background: var(--bg-subtle, rgba(59, 130, 246, 0.06));
  font-size: 12.5px;
  line-height: 1.6;
}
.cd-pay-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.cd-poll-error {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 12px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.35);
  background: var(--diff-red-bg, rgba(220, 38, 38, 0.08));
  color: var(--diff-red, #b91c1c);
  font-size: 12px;
  line-height: 1.45;
}
.cd-paid-title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 15px;
}
.cd-invoice-form {
  margin-top: 8px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 10px;
  border-radius: 8px;
  border: 1px solid var(--border-subtle, #e5e7eb);
}
</style>
