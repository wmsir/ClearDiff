import { common } from '@kit.AbilityKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { util } from '@kit.ArkTS';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffIapBridge';

/**
 * Compile-time feature gate for Huawei IAP Kit commercial purchases on HarmonyOS PC.
 *
 * Keep `false` while the AppGallery Connect listing is published as a free, no-IAP,
 * zero-network-permission edition so store compliance checks remain 100% clean.
 * Flip to `true` only when preparing the commercial IAP release after configuring
 * products in AppGallery Connect, declaring `ohos.permission.INTERNET`, and registering
 * the `@kit.IAPKit` runtime adapter documented in `harmony-pc/README.md`.
 */
export const ENABLE_HUAWEI_IAP: boolean = false;

export const HUAWEI_IAP_PRO_YEARLY_ID: string = 'cn.fwpt.cleardiff.pro.yearly';
export const HUAWEI_IAP_PRO_LIFETIME_ID: string = 'cn.fwpt.cleardiff.pro.lifetime';

/**
 * Mirrors `@kit.IAPKit` `iap.ProductType` numeric values for API 12-15 compatibility.
 */
export enum HuaweiIapProductType {
  CONSUMABLE = 0,
  NONCONSUMABLE = 1,
  AUTORENEWABLE = 2
}

export interface HuaweiIapProduct {
  productId: string;
  productType: HuaweiIapProductType;
  name: string;
  description: string;
  localPrice: string;
  currency: string;
  isAvailable: boolean;
}

export interface HuaweiIapQueryResult {
  ok: boolean;
  enabled: boolean;
  status: string;
  products: HuaweiIapProduct[];
  message: string;
}

export interface HuaweiIapPurchaseResult {
  ok: boolean;
  enabled: boolean;
  status: string;
  productId: string;
  purchaseToken: string;
  purchaseOrderId: string;
  jwsPurchaseOrder: string;
  jwsSubscriptionStatus: string;
  message: string;
}

export interface HuaweiIapRestoreResult {
  ok: boolean;
  enabled: boolean;
  status: string;
  restoredProductIds: string[];
  jwsReceipts: string[];
  message: string;
}

export interface HuaweiIapJwsPayload {
  applicationId: string;
  productId: string;
  purchaseOrderId: string;
  purchaseToken: string;
  purchaseTime: number;
  expiresDate: number;
  environment: string;
}

export interface HuaweiIapJwsVerificationResult {
  ok: boolean;
  enabled: boolean;
  verifiedOnServer: boolean;
  status: string;
  productId: string;
  purchaseOrderId: string;
  jwsCompact: string;
  payload: HuaweiIapJwsPayload | null;
  message: string;
}

/**
 * Runtime adapter contract matching HarmonyOS `@kit.IAPKit` APIs:
 * - `iap.queryProducts`
 * - `iap.createPurchase`
 * - `iap.queryPurchases`
 * - `iap.finishPurchase`
 *
 * Kept decoupled behind an adapter interface while `ENABLE_HUAWEI_IAP === false` so the
 * free offline AppGallery build never statically links payment SDK symbols.
 */
export interface HuaweiIapKitAdapter {
  queryProducts(
    context: common.UIAbilityContext,
    productIds: string[],
    productType: HuaweiIapProductType
  ): Promise<HuaweiIapProduct[]>;
  createPurchase(
    context: common.UIAbilityContext,
    productId: string,
    productType: HuaweiIapProductType,
    developerPayload: string
  ): Promise<HuaweiIapPurchaseResult>;
  queryPurchases(
    context: common.UIAbilityContext,
    productType: HuaweiIapProductType
  ): Promise<string[]>;
  finishPurchase(
    context: common.UIAbilityContext,
    productId: string,
    purchaseToken: string,
    purchaseOrderId: string
  ): Promise<void>;
}

interface JwsHeaderDto {
  alg?: string;
  typ?: string;
  x5c?: string[];
}

interface JwsRawPayloadDto {
  applicationId?: string;
  productId?: string;
  purchaseOrderId?: string;
  purchaseToken?: string;
  purchaseTime?: number;
  expiresDate?: number;
  environment?: string;
}

function buildDefaultProCatalog(isAvailable: boolean): HuaweiIapProduct[] {
  const yearly: HuaweiIapProduct = {
    productId: HUAWEI_IAP_PRO_YEARLY_ID,
    productType: HuaweiIapProductType.AUTORENEWABLE,
    name: '明镜比对 ClearDiff 商业专业版（按年） / Pro Yearly',
    description: '个人商业授权，按年订阅 / Personal commercial annual subscription',
    localPrice: '¥29 / 年',
    currency: 'CNY',
    isAvailable: isAvailable
  };
  const lifetime: HuaweiIapProduct = {
    productId: HUAWEI_IAP_PRO_LIFETIME_ID,
    productType: HuaweiIapProductType.NONCONSUMABLE,
    name: '明镜比对 ClearDiff 商业专业版（永久买断） / Pro Lifetime',
    description: '一次买断永久商用 / One-time purchase for perpetual commercial use',
    localPrice: '¥79',
    currency: 'CNY',
    isAvailable: isAvailable
  };
  return [yearly, lifetime];
}

function isKnownProProductId(productId: string): boolean {
  return productId === HUAWEI_IAP_PRO_YEARLY_ID || productId === HUAWEI_IAP_PRO_LIFETIME_ID;
}

function productTypeForId(productId: string): HuaweiIapProductType {
  if (productId === HUAWEI_IAP_PRO_YEARLY_ID) {
    return HuaweiIapProductType.AUTORENEWABLE;
  }
  return HuaweiIapProductType.NONCONSUMABLE;
}

function decodeBase64UrlSegment(segment: string): string | null {
  const cleaned = segment.trim();
  if (!cleaned || !/^[A-Za-z0-9_-]+$/.test(cleaned)) {
    return null;
  }
  const normalized = cleaned.replace(/-/g, '+').replace(/_/g, '/');
  const padLen = (4 - (normalized.length % 4)) % 4;
  const padded = normalized + '='.repeat(padLen);
  try {
    const helper = new util.Base64Helper();
    const bytes = helper.decodeSync(padded);
    const decoder = util.TextDecoder.create('utf-8');
    return decoder.decodeToString(bytes);
  } catch {
    return null;
  }
}

export class HuaweiIapBridge {
  private static kitAdapter: HuaweiIapKitAdapter | null = null;

  static isEnabled(): boolean {
    return ENABLE_HUAWEI_IAP;
  }

  isEnabled(): boolean {
    return HuaweiIapBridge.isEnabled();
  }

  async queryProProducts(context: common.UIAbilityContext | null): Promise<HuaweiIapQueryResult> {
    return HuaweiIapBridge.queryProProducts(context);
  }

  async purchaseProProduct(
    context: common.UIAbilityContext | null,
    productId: string,
    developerPayload: string = ''
  ): Promise<HuaweiIapPurchaseResult> {
    return HuaweiIapBridge.purchaseProProduct(context, productId, developerPayload);
  }

  async restorePurchases(context: common.UIAbilityContext | null): Promise<HuaweiIapRestoreResult> {
    return HuaweiIapBridge.restorePurchases(context);
  }

  verifyJwsReceiptHandoff(jwsCompact: string): HuaweiIapJwsVerificationResult {
    return HuaweiIapBridge.verifyJwsReceiptHandoff(jwsCompact);
  }

  static registerKitAdapter(adapter: HuaweiIapKitAdapter | null): void {
    HuaweiIapBridge.kitAdapter = adapter;
  }

  static async queryProProducts(context: common.UIAbilityContext | null): Promise<HuaweiIapQueryResult> {
    if (!ENABLE_HUAWEI_IAP) {
      const disabledResult: HuaweiIapQueryResult = {
        ok: false,
        enabled: false,
        status: 'iap_disabled',
        products: buildDefaultProCatalog(false),
        message: '当前版本为免费离线无内购版，应用内购买尚未启用 / In-app purchases are disabled in this free offline build'
      };
      return disabledResult;
    }

    const adapter = HuaweiIapBridge.kitAdapter;
    if (!context || !adapter) {
      const unavailableResult: HuaweiIapQueryResult = {
        ok: false,
        enabled: true,
        status: 'iap_adapter_unavailable',
        products: buildDefaultProCatalog(false),
        message: '华为应用内支付服务尚未初始化 / Huawei IAP Kit adapter is not initialized'
      };
      return unavailableResult;
    }

    try {
      const yearlyList = await adapter.queryProducts(
        context,
        [HUAWEI_IAP_PRO_YEARLY_ID],
        HuaweiIapProductType.AUTORENEWABLE
      );
      const lifetimeList = await adapter.queryProducts(
        context,
        [HUAWEI_IAP_PRO_LIFETIME_ID],
        HuaweiIapProductType.NONCONSUMABLE
      );
      const combined: HuaweiIapProduct[] = [];
      for (let i = 0; i < yearlyList.length; i++) {
        combined.push(yearlyList[i]);
      }
      for (let i = 0; i < lifetimeList.length; i++) {
        combined.push(lifetimeList[i]);
      }
      const okResult: HuaweiIapQueryResult = {
        ok: combined.length > 0,
        enabled: true,
        status: combined.length > 0 ? 'ok' : 'empty_catalog',
        products: combined.length > 0 ? combined : buildDefaultProCatalog(false),
        message: combined.length > 0 ? 'ok' : '未查询到可售商品信息 / No purchasable products returned'
      };
      return okResult;
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      hilog.warn(DOMAIN, TAG, 'queryProProducts failed: %{private}s', reason);
      const errResult: HuaweiIapQueryResult = {
        ok: false,
        enabled: true,
        status: 'query_failed',
        products: buildDefaultProCatalog(false),
        message: '商品目录查询失败，请稍后重试 / Failed to query Huawei IAP products'
      };
      return errResult;
    }
  }

  static async purchaseProProduct(
    context: common.UIAbilityContext | null,
    productId: string,
    developerPayload: string = ''
  ): Promise<HuaweiIapPurchaseResult> {
    const trimmedId = productId.trim();
    if (!ENABLE_HUAWEI_IAP) {
      const disabledResult: HuaweiIapPurchaseResult = {
        ok: false,
        enabled: false,
        status: 'iap_disabled',
        productId: trimmedId,
        purchaseToken: '',
        purchaseOrderId: '',
        jwsPurchaseOrder: '',
        jwsSubscriptionStatus: '',
        message: '当前版本为免费离线无内购版，暂不提供应用内购买 / In-app purchases are disabled in this build'
      };
      return disabledResult;
    }

    if (!isKnownProProductId(trimmedId)) {
      const invalidResult: HuaweiIapPurchaseResult = {
        ok: false,
        enabled: true,
        status: 'invalid_product',
        productId: trimmedId,
        purchaseToken: '',
        purchaseOrderId: '',
        jwsPurchaseOrder: '',
        jwsSubscriptionStatus: '',
        message: '无效的商品标识 / Unknown ClearDiff Pro product identifier'
      };
      return invalidResult;
    }

    const adapter = HuaweiIapBridge.kitAdapter;
    if (!context || !adapter) {
      const unavailableResult: HuaweiIapPurchaseResult = {
        ok: false,
        enabled: true,
        status: 'iap_adapter_unavailable',
        productId: trimmedId,
        purchaseToken: '',
        purchaseOrderId: '',
        jwsPurchaseOrder: '',
        jwsSubscriptionStatus: '',
        message: '华为应用内支付服务尚未初始化 / Huawei IAP Kit adapter is not initialized'
      };
      return unavailableResult;
    }

    try {
      const pType = productTypeForId(trimmedId);
      const cleanPayload = developerPayload.trim().slice(0, 128);
      const res = await adapter.createPurchase(context, trimmedId, pType, cleanPayload);
      if (res.ok && res.purchaseToken && res.purchaseOrderId) {
        await adapter.finishPurchase(context, trimmedId, res.purchaseToken, res.purchaseOrderId);
      }
      return res;
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      hilog.warn(DOMAIN, TAG, 'purchaseProProduct failed: %{private}s', reason);
      const errResult: HuaweiIapPurchaseResult = {
        ok: false,
        enabled: true,
        status: 'purchase_failed',
        productId: trimmedId,
        purchaseToken: '',
        purchaseOrderId: '',
        jwsPurchaseOrder: '',
        jwsSubscriptionStatus: '',
        message: '支付流程未完成或已取消 / Purchase did not complete'
      };
      return errResult;
    }
  }

  static async restorePurchases(context: common.UIAbilityContext | null): Promise<HuaweiIapRestoreResult> {
    if (!ENABLE_HUAWEI_IAP) {
      const disabledResult: HuaweiIapRestoreResult = {
        ok: false,
        enabled: false,
        status: 'iap_disabled',
        restoredProductIds: [],
        jwsReceipts: [],
        message: '当前版本为免费离线无内购版，无需恢复购买 / In-app purchases are disabled in this build'
      };
      return disabledResult;
    }

    const adapter = HuaweiIapBridge.kitAdapter;
    if (!context || !adapter) {
      const unavailableResult: HuaweiIapRestoreResult = {
        ok: false,
        enabled: true,
        status: 'iap_adapter_unavailable',
        restoredProductIds: [],
        jwsReceipts: [],
        message: '华为应用内支付服务尚未初始化 / Huawei IAP Kit adapter is not initialized'
      };
      return unavailableResult;
    }

    try {
      const nonConsumableJws = await adapter.queryPurchases(
        context,
        HuaweiIapProductType.NONCONSUMABLE
      );
      const subscriptionJws = await adapter.queryPurchases(
        context,
        HuaweiIapProductType.AUTORENEWABLE
      );
      const receipts: string[] = [];
      const restoredIds: string[] = [];

      const allJws: string[] = [];
      for (let i = 0; i < nonConsumableJws.length; i++) {
        allJws.push(nonConsumableJws[i]);
      }
      for (let i = 0; i < subscriptionJws.length; i++) {
        allJws.push(subscriptionJws[i]);
      }

      for (let i = 0; i < allJws.length; i++) {
        const handoff = HuaweiIapBridge.verifyJwsReceiptHandoff(allJws[i]);
        if (handoff.ok && handoff.productId) {
          receipts.push(handoff.jwsCompact);
          if (restoredIds.indexOf(handoff.productId) < 0) {
            restoredIds.push(handoff.productId);
          }
        }
      }

      const okResult: HuaweiIapRestoreResult = {
        ok: restoredIds.length > 0,
        enabled: true,
        status: restoredIds.length > 0 ? 'restored_pending_server_verify' : 'no_purchases',
        restoredProductIds: restoredIds,
        jwsReceipts: receipts,
        message: restoredIds.length > 0
          ? '已获取已购凭证，请提交至授权服务端完成 JWS 证书链验签 / Found purchase receipts ready for server JWS verification'
          : '当前华为账号下未查询到历史购买记录 / No previous purchases found'
      };
      return okResult;
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      hilog.warn(DOMAIN, TAG, 'restorePurchases failed: %{private}s', reason);
      const errResult: HuaweiIapRestoreResult = {
        ok: false,
        enabled: true,
        status: 'restore_failed',
        restoredProductIds: [],
        jwsReceipts: [],
        message: '恢复购买记录失败 / Failed to restore purchases'
      };
      return errResult;
    }
  }

  /**
   * Structurally validates a Huawei IAP JWS compact receipt (`header.payload.signature`)
   * and packages it for server-side Huawei AGC root-CA X.509 (`x5c`) cryptographic verification.
   *
   * Security note: Client-side parsing NEVER grants commercial entitlement on its own;
   * `verifiedOnServer` remains `false` until the license server validates the JWS signature
   * chain against Huawei's official root certificate and mints a signed `CLEARDIFF1` token.
   */
  static verifyJwsReceiptHandoff(jwsCompact: string): HuaweiIapJwsVerificationResult {
    const trimmed = jwsCompact.trim();
    if (!ENABLE_HUAWEI_IAP) {
      const disabledResult: HuaweiIapJwsVerificationResult = {
        ok: false,
        enabled: false,
        verifiedOnServer: false,
        status: 'iap_disabled',
        productId: '',
        purchaseOrderId: '',
        jwsCompact: '',
        payload: null,
        message: '应用内购买尚未启用 / Huawei IAP is disabled'
      };
      return disabledResult;
    }

    const segments = trimmed.split('.');
    if (segments.length !== 3 || !segments[0] || !segments[1] || !segments[2]) {
      const badFormat: HuaweiIapJwsVerificationResult = {
        ok: false,
        enabled: true,
        verifiedOnServer: false,
        status: 'invalid_jws_format',
        productId: '',
        purchaseOrderId: '',
        jwsCompact: '',
        payload: null,
        message: 'JWS 收据格式无效 / Malformed JWS compact serialization'
      };
      return badFormat;
    }

    const headerStr = decodeBase64UrlSegment(segments[0]);
    const payloadStr = decodeBase64UrlSegment(segments[1]);
    if (!headerStr || !payloadStr) {
      const decodeFail: HuaweiIapJwsVerificationResult = {
        ok: false,
        enabled: true,
        verifiedOnServer: false,
        status: 'invalid_jws_encoding',
        productId: '',
        purchaseOrderId: '',
        jwsCompact: '',
        payload: null,
        message: 'JWS 收据编码解析失败 / Failed to decode JWS base64url segments'
      };
      return decodeFail;
    }

    let headerObj: JwsHeaderDto | null = null;
    let payloadObj: JwsRawPayloadDto | null = null;
    try {
      headerObj = JSON.parse(headerStr) as JwsHeaderDto;
      payloadObj = JSON.parse(payloadStr) as JwsRawPayloadDto;
    } catch {
      const parseFail: HuaweiIapJwsVerificationResult = {
        ok: false,
        enabled: true,
        verifiedOnServer: false,
        status: 'invalid_jws_json',
        productId: '',
        purchaseOrderId: '',
        jwsCompact: '',
        payload: null,
        message: 'JWS 收据 JSON 内容损坏 / Corrupted JWS JSON payload'
      };
      return parseFail;
    }

    const alg = headerObj && typeof headerObj.alg === 'string' ? headerObj.alg.trim() : '';
    const productId = payloadObj && typeof payloadObj.productId === 'string' ? payloadObj.productId.trim() : '';
    const purchaseOrderId =
      payloadObj && typeof payloadObj.purchaseOrderId === 'string' ? payloadObj.purchaseOrderId.trim() : '';

    if (!alg || alg.toLowerCase() === 'none') {
      const badAlg: HuaweiIapJwsVerificationResult = {
        ok: false,
        enabled: true,
        verifiedOnServer: false,
        status: 'invalid_jws_alg',
        productId: productId,
        purchaseOrderId: purchaseOrderId,
        jwsCompact: '',
        payload: null,
        message: '拒绝未签名的 JWS 算法 / Unsigned JWS algorithm rejected'
      };
      return badAlg;
    }

    if (!isKnownProProductId(productId)) {
      const badProduct: HuaweiIapJwsVerificationResult = {
        ok: false,
        enabled: true,
        verifiedOnServer: false,
        status: 'unknown_product',
        productId: productId,
        purchaseOrderId: purchaseOrderId,
        jwsCompact: '',
        payload: null,
        message: 'JWS 收据中的商品标识不属于本软件 / JWS productId does not belong to ClearDiff'
      };
      return badProduct;
    }

    const cleanPayload: HuaweiIapJwsPayload = {
      applicationId: payloadObj && typeof payloadObj.applicationId === 'string' ? payloadObj.applicationId : '',
      productId: productId,
      purchaseOrderId: purchaseOrderId,
      purchaseToken: payloadObj && typeof payloadObj.purchaseToken === 'string' ? payloadObj.purchaseToken : '',
      purchaseTime: payloadObj && typeof payloadObj.purchaseTime === 'number' ? payloadObj.purchaseTime : 0,
      expiresDate: payloadObj && typeof payloadObj.expiresDate === 'number' ? payloadObj.expiresDate : 0,
      environment: payloadObj && typeof payloadObj.environment === 'string' ? payloadObj.environment : ''
    };

    const handoffReady: HuaweiIapJwsVerificationResult = {
      ok: true,
      enabled: true,
      verifiedOnServer: false,
      status: 'pending_server_verification',
      productId: productId,
      purchaseOrderId: purchaseOrderId,
      jwsCompact: trimmed,
      payload: cleanPayload,
      message: 'JWS 收据预校验通过，待提交服务端完成华为根证书链验签 / JWS receipt structured for server X.509 chain verification'
    };
    return handoffReady;
  }
}

export async function queryProProducts(
  context: common.UIAbilityContext | null
): Promise<HuaweiIapQueryResult> {
  return HuaweiIapBridge.queryProProducts(context);
}

export async function purchaseProProduct(
  context: common.UIAbilityContext | null,
  productId: string,
  developerPayload: string = ''
): Promise<HuaweiIapPurchaseResult> {
  return HuaweiIapBridge.purchaseProProduct(context, productId, developerPayload);
}

export async function restorePurchases(
  context: common.UIAbilityContext | null
): Promise<HuaweiIapRestoreResult> {
  return HuaweiIapBridge.restorePurchases(context);
}

export function verifyJwsReceiptHandoff(jwsCompact: string): HuaweiIapJwsVerificationResult {
  return HuaweiIapBridge.verifyJwsReceiptHandoff(jwsCompact);
}
