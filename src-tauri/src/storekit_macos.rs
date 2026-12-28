//! Mac App Store StoreKit 2 & local `_MASReceipt/receipt` verification bridge.
//!
//! Designed to compile cleanly with zero warnings across all targets:
//! - Windows (`not(target_os = "macos")`)
//! - Linux (`not(target_os = "macos")`)
//! - macOS Direct (`target_os = "macos"`, without `mac-app-store` feature)
//! - Mac App Store (`all(target_os = "macos", feature = "mac-app-store")`)
//!
//! On non-MAS builds every entry point returns a structured `is_mas_build: false` stub.
//! On MAS builds it inspects `Contents/_MASReceipt/receipt` and bridges async StoreKit 2
//! product queries, purchases, and restores through either a registered native FFI hook
//! or a signed helper bundled strictly inside the `.app/Contents` directory, gracefully
//! returning `status: "store_unavailable"` when executed unsigned outside the App Store.

use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PRO_YEARLY_PRODUCT_ID: &str = "cn.fwpt.cleardiff.pro.yearly";
pub const PRO_LIFETIME_PRODUCT_ID: &str = "cn.fwpt.cleardiff.pro.lifetime";
pub const MAS_BUNDLE_IDENTIFIER: &str = "cn.fwpt.cleardiff";
pub const STOREKIT_PRODUCT_IDS: [&str; 2] = [PRO_YEARLY_PRODUCT_ID, PRO_LIFETIME_PRODUCT_ID];

const MIN_RECEIPT_BYTES: u64 = 64;
const MAX_RECEIPT_BYTES: u64 = 8 * 1024 * 1024;

/// Optional native FFI bridge callback (`action`, `optional_product_id`) -> JSON payload string.
/// Supported actions: `"products"`, `"purchase"`, `"restore"`, `"entitlements"`.
pub type StoreKit2BridgeHookFn = fn(&str, Option<&str>) -> Result<String, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreKitProduct {
    pub product_id: String,
    pub display_name: String,
    pub description: String,
    pub display_price: String,
    pub currency_code: String,
    /// `"autoRenewable"` | `"nonConsumable"`
    pub product_type: String,
    pub is_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreKitPurchaseResult {
    pub ok: bool,
    pub is_mas_build: bool,
    /// `"purchased"` | `"restored"` | `"pending"` | `"cancelled"` | `"store_unavailable"`
    /// | `"not_mas_build"` | `"invalid_product"` | `"error"`
    pub status: String,
    pub product_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transaction_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_transaction_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jws_representation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreKitEntitlementStatus {
    pub is_mas_build: bool,
    pub store_available: bool,
    pub receipt_present: bool,
    pub receipt_valid_format: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_sha256: Option<String>,
    pub entitled: bool,
    pub is_lifetime: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_product_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_transaction_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// `"active"` | `"not_purchased"` | `"store_unavailable"` | `"not_mas_build"`
    pub status: String,
    #[serde(default)]
    pub products: Vec<StoreKitProduct>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasReceiptInspection {
    pub receipt_path: Option<String>,
    pub receipt_present: bool,
    pub receipt_valid_format: bool,
    pub byte_len: u64,
    pub receipt_sha256: Option<String>,
}

/// Returns `true` only when compiled for macOS with `--features mac-app-store`.
pub const fn is_mas_build() -> bool {
    cfg!(all(target_os = "macos", feature = "mac-app-store"))
}

/// Returns `true` when `product_id` is one of ClearDiff's registered Mac App Store IAP identifiers.
pub fn is_known_product_id(product_id: &str) -> bool {
    STOREKIT_PRODUCT_IDS.contains(&product_id.trim())
}

/// Default catalog metadata for ClearDiff Pro Mac App Store in-app purchases.
pub fn default_storekit_catalog(is_available: bool) -> Vec<StoreKitProduct> {
    vec![
        StoreKitProduct {
            product_id: PRO_YEARLY_PRODUCT_ID.to_string(),
            display_name: "明镜比对 ClearDiff 商业专业版（按年） / Pro Yearly".to_string(),
            description: "个人商业授权，按年自动续订 / Personal commercial annual subscription"
                .to_string(),
            display_price: "¥29 / 年".to_string(),
            currency_code: "CNY".to_string(),
            product_type: "autoRenewable".to_string(),
            is_available,
        },
        StoreKitProduct {
            product_id: PRO_LIFETIME_PRODUCT_ID.to_string(),
            display_name: "明镜比对 ClearDiff 商业专业版（永久买断） / Pro Lifetime".to_string(),
            description: "一次买断永久商用 / One-time purchase for perpetual commercial use"
                .to_string(),
            display_price: "¥79".to_string(),
            currency_code: "CNY".to_string(),
            product_type: "nonConsumable".to_string(),
            is_available,
        },
    ]
}

/// Resolves `<Bundle>.app/Contents/_MASReceipt/receipt` from an executable path inside
/// `<Bundle>.app/Contents/MacOS/<Binary>`.
pub fn resolve_mas_receipt_path_from_exe(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    let is_macos_dir = macos_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("MacOS"));
    if !is_macos_dir {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    let is_contents_dir = contents_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("Contents"));
    if !is_contents_dir {
        return None;
    }
    let app_bundle = contents_dir.parent()?;
    let is_app_bundle = app_bundle
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".app"));
    if !is_app_bundle {
        return None;
    }
    Some(contents_dir.join("_MASReceipt").join("receipt"))
}

/// Inspects a local Mac App Store receipt file (`Contents/_MASReceipt/receipt`),
/// verifying bounded file size, ASN.1 DER PKCS#7 SEQUENCE framing (`0x30`), and SHA-256 digest.
pub fn inspect_mas_receipt(receipt_path: &Path) -> MasReceiptInspection {
    let display_path = Some(receipt_path.to_string_lossy().to_string());
    let Ok(meta) = fs::metadata(receipt_path) else {
        return MasReceiptInspection {
            receipt_path: display_path,
            receipt_present: false,
            receipt_valid_format: false,
            byte_len: 0,
            receipt_sha256: None,
        };
    };
    if !meta.is_file() {
        return MasReceiptInspection {
            receipt_path: display_path,
            receipt_present: false,
            receipt_valid_format: false,
            byte_len: 0,
            receipt_sha256: None,
        };
    }
    let byte_len = meta.len();
    if !(MIN_RECEIPT_BYTES..=MAX_RECEIPT_BYTES).contains(&byte_len) {
        return MasReceiptInspection {
            receipt_path: display_path,
            receipt_present: true,
            receipt_valid_format: false,
            byte_len,
            receipt_sha256: None,
        };
    }
    let Ok(file) = fs::File::open(receipt_path) else {
        return MasReceiptInspection {
            receipt_path: display_path,
            receipt_present: true,
            receipt_valid_format: false,
            byte_len,
            receipt_sha256: None,
        };
    };
    let mut bytes = Vec::with_capacity(byte_len as usize);
    if file
        .take(MAX_RECEIPT_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_RECEIPT_BYTES
    {
        return MasReceiptInspection {
            receipt_path: display_path,
            receipt_present: true,
            receipt_valid_format: false,
            byte_len,
            receipt_sha256: None,
        };
    }
    // Apple App Store receipts are ASN.1 DER-encoded PKCS#7 SignedData containers starting with
    // SEQUENCE tag (0x30) and a valid DER length octet (short form or 1..=4 length octets).
    let valid_der = bytes.len() >= MIN_RECEIPT_BYTES as usize
        && bytes[0] == 0x30
        && (bytes[1] < 0x80 || (0x81..=0x84).contains(&bytes[1]));
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let mut sha_hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut sha_hex, "{b:02x}");
    }
    MasReceiptInspection {
        receipt_path: display_path,
        receipt_present: true,
        receipt_valid_format: valid_der,
        byte_len: bytes.len() as u64,
        receipt_sha256: Some(sha_hex),
    }
}

/// Parses a StoreKit 2 bridge JSON payload for product queries.
pub fn parse_helper_products_json(raw_json: &str) -> Result<Vec<StoreKitProduct>, String> {
    let products: Vec<StoreKitProduct> = serde_json::from_str(raw_json.trim())
        .map_err(|e| format!("Failed to parse StoreKit 2 product catalog JSON: {e}"))?;
    let filtered: Vec<StoreKitProduct> = products
        .into_iter()
        .filter(|p| is_known_product_id(&p.product_id))
        .collect();
    if filtered.is_empty() {
        return Err("StoreKit 2 catalog returned no matching ClearDiff products".into());
    }
    Ok(filtered)
}

/// Parses a StoreKit 2 bridge JSON payload for a purchase or restore response.
pub fn parse_helper_purchase_json(raw_json: &str) -> Result<StoreKitPurchaseResult, String> {
    let mut res: StoreKitPurchaseResult = serde_json::from_str(raw_json.trim())
        .map_err(|e| format!("Failed to parse StoreKit 2 transaction JSON: {e}"))?;
    res.is_mas_build = is_mas_build();
    Ok(res)
}

/// Parses a StoreKit 2 bridge JSON payload for entitlement queries and merges local receipt details.
pub fn parse_helper_entitlement_json(
    raw_json: &str,
    receipt: &MasReceiptInspection,
) -> Result<StoreKitEntitlementStatus, String> {
    let mut status: StoreKitEntitlementStatus = serde_json::from_str(raw_json.trim())
        .map_err(|e| format!("Failed to parse StoreKit 2 entitlement JSON: {e}"))?;
    status.is_mas_build = is_mas_build();
    status.receipt_present = receipt.receipt_present;
    status.receipt_valid_format = receipt.receipt_valid_format;
    status.receipt_sha256 = receipt.receipt_sha256.clone();
    if status.products.is_empty() {
        status.products = default_storekit_catalog(status.store_available);
    }
    Ok(status)
}

/// Registers an optional native StoreKit 2 FFI bridge function on Mac App Store builds.
/// Returns `true` if registered, `false` on non-MAS builds or if already set.
pub fn register_storekit2_hook(hook: StoreKit2BridgeHookFn) -> bool {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    {
        mas_impl::register_hook(hook)
    }
    #[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
    {
        let _ = hook;
        false
    }
}

/// Queries available Mac App Store StoreKit 2 products (`Pro Yearly` & `Pro Lifetime`).
pub fn query_storekit_products() -> Vec<StoreKitProduct> {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    {
        mas_impl::query_products()
    }
    #[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
    {
        default_storekit_catalog(false)
    }
}

/// Initiates a Mac App Store StoreKit 2 purchase for the given `product_id`.
pub fn purchase_storekit_product(product_id: &str) -> StoreKitPurchaseResult {
    let trimmed = product_id.trim();
    if !is_known_product_id(trimmed) {
        return StoreKitPurchaseResult {
            ok: false,
            is_mas_build: is_mas_build(),
            status: "invalid_product".to_string(),
            product_id: trimmed.to_string(),
            transaction_id: None,
            original_transaction_id: None,
            jws_representation: None,
            expires_at: None,
            error: Some(format!(
                "未知的商品标识 ({trimmed}) / Unknown StoreKit product identifier"
            )),
        };
    }

    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    {
        mas_impl::purchase_product(trimmed)
    }
    #[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
    {
        StoreKitPurchaseResult {
            ok: false,
            is_mas_build: false,
            status: "not_mas_build".to_string(),
            product_id: trimmed.to_string(),
            transaction_id: None,
            original_transaction_id: None,
            jws_representation: None,
            expires_at: None,
            error: Some(
                "当前安装包非 Mac App Store 渠道版本 / StoreKit 2 is only available in Mac App Store builds"
                    .to_string(),
            ),
        }
    }
}

/// Restores previously completed Mac App Store StoreKit 2 purchases (`AppStore.sync()`).
pub fn restore_storekit_purchases() -> StoreKitPurchaseResult {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    {
        mas_impl::restore_purchases()
    }
    #[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
    {
        StoreKitPurchaseResult {
            ok: false,
            is_mas_build: false,
            status: "not_mas_build".to_string(),
            product_id: String::new(),
            transaction_id: None,
            original_transaction_id: None,
            jws_representation: None,
            expires_at: None,
            error: Some(
                "当前安装包非 Mac App Store 渠道版本 / StoreKit 2 restore is only available in Mac App Store builds"
                    .to_string(),
            ),
        }
    }
}

/// Checks current Mac App Store receipt presence and StoreKit 2 verified entitlements.
pub fn get_storekit_entitlement_status() -> StoreKitEntitlementStatus {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    {
        mas_impl::get_entitlement_status()
    }
    #[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
    {
        StoreKitEntitlementStatus {
            is_mas_build: false,
            store_available: false,
            receipt_present: false,
            receipt_valid_format: false,
            receipt_sha256: None,
            entitled: false,
            is_lifetime: false,
            active_product_id: None,
            original_transaction_id: None,
            expires_at: None,
            status: "not_mas_build".to_string(),
            products: default_storekit_catalog(false),
            message: Some(
                "非 Mac App Store 构建，使用标准离线数字证书授权 / Non-MAS build uses standard offline license certificates"
                    .to_string(),
            ),
        }
    }
}

#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
mod mas_impl {
    use super::*;
    use std::process::Command;
    use std::sync::OnceLock;

    static STOREKIT2_HOOK: OnceLock<StoreKit2BridgeHookFn> = OnceLock::new();

    pub fn register_hook(hook: StoreKit2BridgeHookFn) -> bool {
        STOREKIT2_HOOK.set(hook).is_ok()
    }

    fn inspect_current_bundle_receipt() -> MasReceiptInspection {
        let Ok(exe) = std::env::current_exe() else {
            return MasReceiptInspection {
                receipt_path: None,
                receipt_present: false,
                receipt_valid_format: false,
                byte_len: 0,
                receipt_sha256: None,
            };
        };
        let Some(receipt_path) = resolve_mas_receipt_path_from_exe(&exe) else {
            return MasReceiptInspection {
                receipt_path: None,
                receipt_present: false,
                receipt_valid_format: false,
                byte_len: 0,
                receipt_sha256: None,
            };
        };
        inspect_mas_receipt(&receipt_path)
    }

    fn resolve_bundled_helper_binary() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let macos_dir = exe.parent()?;
        let contents_dir = macos_dir.parent()?;
        let is_contents = contents_dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Contents"));
        if !is_contents {
            return None;
        }
        let candidates = [
            contents_dir
                .join("Helpers")
                .join("ClearDiffStoreKitHelper"),
            macos_dir.join("cleardiff-storekit-helper"),
        ];
        candidates.into_iter().find(|p| p.is_file())
    }

    fn invoke_storekit_bridge(action: &str, product_id: Option<&str>) -> Option<Result<String, String>> {
        if let Some(hook) = STOREKIT2_HOOK.get() {
            return Some(hook(action, product_id));
        }
        let helper = resolve_bundled_helper_binary()?;
        let mut cmd = Command::new(helper);
        cmd.arg(action);
        if let Some(pid) = product_id {
            cmd.arg(pid);
        }
        match cmd.output() {
            Ok(out) if out.status.success() => {
                Some(String::from_utf8(out.stdout).map_err(|e| e.to_string()))
            }
            Ok(out) => {
                let err_txt = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Some(Err(if err_txt.is_empty() {
                    format!("StoreKit 2 helper exited with status {}", out.status)
                } else {
                    err_txt
                }))
            }
            Err(e) => Some(Err(format!("Failed to invoke StoreKit 2 helper: {e}"))),
        }
    }

    pub fn query_products() -> Vec<StoreKitProduct> {
        if let Some(list) = invoke_storekit_bridge("products", None)
            .and_then(Result::ok)
            .and_then(|json| parse_helper_products_json(&json).ok())
        {
            return list;
        }
        let receipt = inspect_current_bundle_receipt();
        default_storekit_catalog(receipt.receipt_present && receipt.receipt_valid_format)
    }

    pub fn purchase_product(product_id: &str) -> StoreKitPurchaseResult {
        if let Some(res) = invoke_storekit_bridge("purchase", Some(product_id)) {
            return match res.and_then(|raw| parse_helper_purchase_json(&raw)) {
                Ok(parsed) => parsed,
                Err(err) => StoreKitPurchaseResult {
                    ok: false,
                    is_mas_build: true,
                    status: "error".to_string(),
                    product_id: product_id.to_string(),
                    transaction_id: None,
                    original_transaction_id: None,
                    jws_representation: None,
                    expires_at: None,
                    error: Some(err),
                },
            };
        }
        StoreKitPurchaseResult {
            ok: false,
            is_mas_build: true,
            status: "store_unavailable".to_string(),
            product_id: product_id.to_string(),
            transaction_id: None,
            original_transaction_id: None,
            jws_representation: None,
            expires_at: None,
            error: Some(
                "Mac App Store 内购服务当前不可用（请在通过 App Store 签名的正式包中运行） / StoreKit 2 service unavailable outside a signed Mac App Store bundle"
                    .to_string(),
            ),
        }
    }

    pub fn restore_purchases() -> StoreKitPurchaseResult {
        if let Some(res) = invoke_storekit_bridge("restore", None) {
            return match res.and_then(|raw| parse_helper_purchase_json(&raw)) {
                Ok(parsed) => parsed,
                Err(err) => StoreKitPurchaseResult {
                    ok: false,
                    is_mas_build: true,
                    status: "error".to_string(),
                    product_id: String::new(),
                    transaction_id: None,
                    original_transaction_id: None,
                    jws_representation: None,
                    expires_at: None,
                    error: Some(err),
                },
            };
        }
        StoreKitPurchaseResult {
            ok: false,
            is_mas_build: true,
            status: "store_unavailable".to_string(),
            product_id: String::new(),
            transaction_id: None,
            original_transaction_id: None,
            jws_representation: None,
            expires_at: None,
            error: Some(
                "无法连接 Mac App Store 恢复购买记录 / StoreKit 2 restore unavailable outside a signed Mac App Store bundle"
                    .to_string(),
            ),
        }
    }

    pub fn get_entitlement_status() -> StoreKitEntitlementStatus {
        let receipt = inspect_current_bundle_receipt();
        if let Some(parsed) = invoke_storekit_bridge("entitlements", None)
            .and_then(Result::ok)
            .and_then(|raw| parse_helper_entitlement_json(&raw, &receipt).ok())
        {
            return parsed;
        }
        let store_available = receipt.receipt_present && receipt.receipt_valid_format;
        StoreKitEntitlementStatus {
            is_mas_build: true,
            store_available,
            receipt_present: receipt.receipt_present,
            receipt_valid_format: receipt.receipt_valid_format,
            receipt_sha256: receipt.receipt_sha256,
            entitled: false,
            is_lifetime: false,
            active_product_id: None,
            original_transaction_id: None,
            expires_at: None,
            status: "store_unavailable".to_string(),
            products: default_storekit_catalog(store_available),
            message: Some(if store_available {
                "已检测到本地 App Store 收据，等待 StoreKit 2 事务桥接初始化 / Local App Store receipt detected; StoreKit 2 transaction bridge unavailable"
                    .to_string()
            } else {
                "未检测到有效的 Mac App Store 收据（非商店签名环境） / No valid Mac App Store receipt found (unsigned or non-MAS runtime)"
                    .to_string()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn catalog_contains_pro_yearly_and_pro_lifetime() {
        let products = default_storekit_catalog(true);
        assert_eq!(products.len(), 2);
        assert!(is_known_product_id(PRO_YEARLY_PRODUCT_ID));
        assert!(is_known_product_id(PRO_LIFETIME_PRODUCT_ID));
        assert!(!is_known_product_id("cn.fwpt.cleardiff.unknown"));
        assert_eq!(products[0].product_id, PRO_YEARLY_PRODUCT_ID);
        assert_eq!(products[1].product_id, PRO_LIFETIME_PRODUCT_ID);
    }

    #[test]
    fn resolves_and_inspects_mas_receipt_safely() {
        let exe = Path::new("/Applications/ClearDiff.app/Contents/MacOS/ClearDiff");
        let receipt = resolve_mas_receipt_path_from_exe(exe).unwrap();
        assert_eq!(
            receipt,
            Path::new("/Applications/ClearDiff.app/Contents")
                .join("_MASReceipt")
                .join("receipt")
        );
        assert!(resolve_mas_receipt_path_from_exe(Path::new("/usr/local/bin/cleardiff")).is_none());

        let tmp = std::env::temp_dir().join(format!("cd-mas-rcpt-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let rcpt_file = tmp.join("receipt");

        // Missing file -> receipt_present: false
        let missing = inspect_mas_receipt(&rcpt_file);
        assert!(!missing.receipt_present);
        assert!(!missing.receipt_valid_format);

        // Valid ASN.1 DER SEQUENCE header (0x30 0x82 ...) >= 64 bytes
        let mut fake_der = vec![0x30u8, 0x82, 0x00, 0x7c];
        fake_der.resize(128, 0xab);
        fs::write(&rcpt_file, &fake_der).unwrap();
        let valid = inspect_mas_receipt(&rcpt_file);
        assert!(valid.receipt_present);
        assert!(valid.receipt_valid_format);
        assert_eq!(valid.byte_len, 128);
        assert_eq!(valid.receipt_sha256.as_deref().map(str::len), Some(64));

        // Corrupt non-DER bytes -> receipt_present: true, receipt_valid_format: false
        fs::write(&rcpt_file, vec![0x00u8; 128]).unwrap();
        let invalid = inspect_mas_receipt(&rcpt_file);
        assert!(invalid.receipt_present);
        assert!(!invalid.receipt_valid_format);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn non_mas_stubs_and_invalid_products_return_clean_results() {
        let bad = purchase_storekit_product("cn.fwpt.invalid");
        assert!(!bad.ok);
        assert_eq!(bad.status, "invalid_product");

        let status = get_storekit_entitlement_status();
        assert_eq!(status.is_mas_build, is_mas_build());
        if !is_mas_build() {
            assert_eq!(status.status, "not_mas_build");
            assert!(!status.entitled);
            let p = purchase_storekit_product(PRO_LIFETIME_PRODUCT_ID);
            assert_eq!(p.status, "not_mas_build");
            let r = restore_storekit_purchases();
            assert_eq!(r.status, "not_mas_build");
        }
    }

    #[test]
    fn parses_storekit2_helper_json_responses() {
        let products_json = r#"[
            {
                "productId": "cn.fwpt.cleardiff.pro.yearly",
                "displayName": "Pro Yearly",
                "description": "Annual",
                "displayPrice": "$4.99",
                "currencyCode": "USD",
                "productType": "autoRenewable",
                "isAvailable": true
            },
            {
                "productId": "cn.fwpt.cleardiff.pro.lifetime",
                "displayName": "Pro Lifetime",
                "description": "Perpetual",
                "displayPrice": "$11.99",
                "currencyCode": "USD",
                "productType": "nonConsumable",
                "isAvailable": true
            }
        ]"#;
        let list = parse_helper_products_json(products_json).unwrap();
        assert_eq!(list.len(), 2);

        let purchase_json = r#"{
            "ok": true,
            "isMasBuild": true,
            "status": "purchased",
            "productId": "cn.fwpt.cleardiff.pro.lifetime",
            "transactionId": "2000000123456789",
            "originalTransactionId": "2000000123456789",
            "jwsRepresentation": "eyJhbGciOiJFUzI1NiJ9.eyJwcm9kdWN0SWQiOiJjbi5md3B0LmNsZWFyZGlmZi5wcm8ubGlmZXRpbWUifQ.sig"
        }"#;
        let pr = parse_helper_purchase_json(purchase_json).unwrap();
        assert!(pr.ok);
        assert_eq!(pr.status, "purchased");
        assert_eq!(pr.transaction_id.as_deref(), Some("2000000123456789"));

        let receipt = MasReceiptInspection {
            receipt_path: Some("/Applications/ClearDiff.app/Contents/_MASReceipt/receipt".into()),
            receipt_present: true,
            receipt_valid_format: true,
            byte_len: 1024,
            receipt_sha256: Some("a".repeat(64)),
        };
        let ent_json = r#"{
            "isMasBuild": true,
            "storeAvailable": true,
            "receiptPresent": false,
            "receiptValidFormat": false,
            "entitled": true,
            "isLifetime": true,
            "activeProductId": "cn.fwpt.cleardiff.pro.lifetime",
            "originalTransactionId": "2000000123456789",
            "status": "active",
            "products": []
        }"#;
        let ent = parse_helper_entitlement_json(ent_json, &receipt).unwrap();
        assert!(ent.entitled);
        assert!(ent.is_lifetime);
        assert!(ent.receipt_present);
        assert!(ent.receipt_valid_format);
        assert_eq!(ent.products.len(), 2);
    }
}
