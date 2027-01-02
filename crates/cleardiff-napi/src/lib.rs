//! Standalone HarmonyOS native bridge for ClearDiff core engines.
//!
//! Exposes both panic-safe C-ABI JSON entrypoints (`extern "C"`) and optional
//! `ohos-rs` `#[napi]` bindings (behind `--features ohos-napi`) delegating directly
//! to `cleardiff-core`, `cleardiff-diff`, `cleardiff-fs`, `cleardiff-table`,
//! `cleardiff-hex`, and `cleardiff-media`.

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use cleardiff_core::{
    compare_registry_sources, extract_document_bytes_with_options, DocumentExtractOptions,
    MAX_REGISTRY_MAX_DEPTH,
};
use cleardiff_diff::{
    apply_patch_text, compare_semantic, diff_texts, merge_three_way_structured,
    merge_three_way_with_options, MergeOptions, PatchApplyOptions, StructuredFormat,
    TextDiffOptions,
};
use cleardiff_fs::{
    analyze_folder_insights, apply_archive_batch_ops_any, compare_folders, plan_folder_sync,
    FolderCompareOptions, FolderCompareResult, SyncPreset, ZipBatchOp,
};
use cleardiff_hex::scan_hex_diff;
use cleardiff_media::{compare_images_with_options, ImageCompareOptions};
use cleardiff_table::{
    compare_table_files, compare_tables, load_table_from_text, TableCompareOptions,
};
use serde::{Deserialize, Serialize};

/// Semantic ABI version incremented on breaking JSON payload schema changes.
pub const CLEARDIFF_BRIDGE_ABI_VERSION: u32 = 112;

// ---------- JSON Request & Envelope DTOs ----------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BridgeEnvelope<T: Serialize> {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffTextsRequest {
    pub left: String,
    pub right: String,
    #[serde(default)]
    pub options: TextDiffOptions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredMergeRequest {
    pub left: String,
    pub base: String,
    pub right: String,
    #[serde(default)]
    pub format: StructuredFormat,
    #[serde(default)]
    pub file_hint: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareFoldersRequest {
    pub left_root: String,
    pub right_root: String,
    #[serde(default)]
    pub options: FolderCompareOptions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareRegistryRequest {
    pub left: String,
    pub right: String,
    #[serde(default = "default_registry_depth")]
    pub max_depth: usize,
}

fn default_registry_depth() -> usize {
    MAX_REGISTRY_MAX_DEPTH
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareTablesRequest {
    #[serde(default)]
    pub left_path: Option<String>,
    #[serde(default)]
    pub right_path: Option<String>,
    #[serde(default)]
    pub left_text: Option<String>,
    #[serde(default)]
    pub right_text: Option<String>,
    #[serde(default)]
    pub is_json: bool,
    #[serde(default)]
    pub options: TableCompareOptions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareImagesRequest {
    pub left_path: String,
    pub right_path: String,
    #[serde(default)]
    pub options: ImageCompareOptions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyArchiveBatchRequest {
    pub target_archive: String,
    pub ops: Vec<ZipBatchOp>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub create_bak: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanHexDiffRequest {
    pub left_path: String,
    pub right_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareSemanticRequest {
    pub left: String,
    pub right: String,
    #[serde(default)]
    pub language: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeThreeWayRequest {
    pub left: String,
    pub base: String,
    pub right: String,
    #[serde(default)]
    pub options: MergeOptions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyUnifiedPatchRequest {
    pub original: String,
    pub patch_text: String,
    #[serde(default)]
    pub file_index: usize,
    #[serde(default)]
    pub options: PatchApplyOptions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzeFolderInsightsRequest {
    pub left_root: String,
    #[serde(default)]
    pub right_root: String,
    #[serde(default)]
    pub max_files: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanFolderSyncRequest {
    pub compare: FolderCompareResult,
    #[serde(default)]
    pub preset: SyncPreset,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractDocumentTextRequest {
    pub path: String,
    #[serde(default)]
    pub options: DocumentExtractOptions,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedDocumentDto {
    pub format_id: String,
    pub note: String,
    pub text: String,
}

// ---------- Envelope Serialization Helpers ----------

fn encode_ok<T: Serialize>(value: T) -> String {
    serde_json::to_string(&BridgeEnvelope {
        ok: true,
        data: Some(value),
        error: None,
    })
    .unwrap_or_else(|err| encode_err(format!("response serialization failed: {err}")))
}

fn encode_err(message: impl Into<String>) -> String {
    serde_json::to_string(&BridgeEnvelope::<()> {
        ok: false,
        data: None,
        error: Some(message.into()),
    })
    .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"envelope serialization failed\"}".to_string())
}

fn run_json_bridge<F>(f: F) -> String
where
    F: FnOnce() -> Result<String, String>,
{
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(json)) => json,
        Ok(Err(err)) => encode_err(err),
        Err(_) => encode_err("unexpected internal panic in native engine"),
    }
}

fn into_c_string_ptr(s: String) -> *mut c_char {
    let clean = s.replace('\0', "");
    match CString::new(clean) {
        Ok(cs) => cs.into_raw(),
        Err(_) => CString::new("{\"ok\":false,\"error\":\"invalid C string response\"}")
            .expect("static CString literal")
            .into_raw(),
    }
}

unsafe fn read_c_str_arg(ptr: *const c_char) -> Result<String, String> {
    if ptr.is_null() {
        return Err("null JSON payload pointer".to_string());
    }
    CStr::from_ptr(ptr)
        .to_str()
        .map(ToOwned::to_owned)
        .map_err(|err| format!("invalid UTF-8 JSON payload: {err}"))
}

// ---------- Safe JSON Engine Dispatchers ----------

pub fn dispatch_diff_texts(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: DiffTextsRequest =
            serde_json::from_str(payload_json).map_err(|e| format!("invalid diff request: {e}"))?;
        let result = diff_texts(&req.left, &req.right, &req.options);
        Ok(encode_ok(result))
    })
}

pub fn dispatch_merge_three_way_structured(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: StructuredMergeRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid structured merge request: {e}"))?;
        let result = merge_three_way_structured(
            &req.left,
            &req.base,
            &req.right,
            req.format,
            req.file_hint.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_compare_folders(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: CompareFoldersRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid folder compare request: {e}"))?;
        let result = compare_folders(
            Path::new(&req.left_root),
            Path::new(&req.right_root),
            &req.options,
        )
        .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_compare_registry(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: CompareRegistryRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid registry compare request: {e}"))?;
        let result = compare_registry_sources(&req.left, &req.right, req.max_depth)
            .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_compare_tables(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: CompareTablesRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid table compare request: {e}"))?;
        if let (Some(left_text), Some(right_text)) = (&req.left_text, &req.right_text) {
            let left_tbl = load_table_from_text(
                left_text,
                req.is_json,
                req.options.delimiter.as_deref(),
                req.options.has_header,
            )
            .map_err(|e| e.to_string())?;
            let right_tbl = load_table_from_text(
                right_text,
                req.is_json,
                req.options.delimiter.as_deref(),
                req.options.has_header,
            )
            .map_err(|e| e.to_string())?;
            let result = compare_tables(&left_tbl, &right_tbl, &req.options);
            return Ok(encode_ok(result));
        }
        let left_path = req
            .left_path
            .as_deref()
            .ok_or_else(|| "leftPath or leftText is required".to_string())?;
        let right_path = req
            .right_path
            .as_deref()
            .ok_or_else(|| "rightPath or rightText is required".to_string())?;
        let result =
            compare_table_files(Path::new(left_path), Path::new(right_path), &req.options)
                .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_compare_images(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: CompareImagesRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid image compare request: {e}"))?;
        let result = compare_images_with_options(
            Path::new(&req.left_path),
            Path::new(&req.right_path),
            &req.options,
        )
        .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_apply_archive_batch(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: ApplyArchiveBatchRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid archive batch request: {e}"))?;
        let result = apply_archive_batch_ops_any(
            Path::new(&req.target_archive),
            &req.ops,
            req.password.as_deref(),
            req.create_bak,
        )
        .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_scan_hex_diff(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: ScanHexDiffRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid hex scan request: {e}"))?;
        let result = scan_hex_diff(Path::new(&req.left_path), Path::new(&req.right_path))
            .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_compare_semantic(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: CompareSemanticRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid semantic compare request: {e}"))?;
        let result = compare_semantic(&req.left, &req.right, &req.language);
        Ok(encode_ok(result))
    })
}

pub fn dispatch_merge_three_way(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: MergeThreeWayRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid three-way merge request: {e}"))?;
        let result = merge_three_way_with_options(&req.left, &req.base, &req.right, &req.options);
        Ok(encode_ok(result))
    })
}

pub fn dispatch_apply_unified_patch(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: ApplyUnifiedPatchRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid patch apply request: {e}"))?;
        let result = apply_patch_text(
            &req.original,
            &req.patch_text,
            req.file_index,
            &req.options,
        )
        .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_analyze_folder_insights(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: AnalyzeFolderInsightsRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid folder insights request: {e}"))?;
        let result = analyze_folder_insights(&req.left_root, &req.right_root, req.max_files)
            .map_err(|e| e.to_string())?;
        Ok(encode_ok(result))
    })
}

pub fn dispatch_plan_folder_sync(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: PlanFolderSyncRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid folder sync plan request: {e}"))?;
        let result = plan_folder_sync(&req.compare, req.preset);
        Ok(encode_ok(result))
    })
}

pub fn dispatch_extract_document_text(payload_json: &str) -> String {
    run_json_bridge(|| {
        let req: ExtractDocumentTextRequest = serde_json::from_str(payload_json)
            .map_err(|e| format!("invalid document extract request: {e}"))?;
        let doc_path = Path::new(&req.path);
        cleardiff_core::validate_path(doc_path).map_err(|e| e.to_string())?;
        let raw = std::fs::read(doc_path).map_err(|e| format!("failed to read document: {e}"))?;
        let extracted = extract_document_bytes_with_options(&req.path, &raw, &req.options)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "unsupported document format".to_string())?;
        Ok(encode_ok(ExtractedDocumentDto {
            format_id: extracted.format_id.to_string(),
            note: extracted.note,
            text: extracted.text,
        }))
    })
}

// ---------- C-ABI Exported Entrypoints ----------

#[no_mangle]
pub extern "C" fn cleardiff_napi_abi_version() -> u32 {
    CLEARDIFF_BRIDGE_ABI_VERSION
}

/// Releases a heap string pointer returned by any `napi_*` C-ABI entrypoint.
///
/// # Safety
/// `ptr` must be null or a pointer previously returned by this library and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn cleardiff_napi_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_diff_texts(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_diff_texts(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_merge_three_way_structured(
    payload_json: *const c_char,
) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_merge_three_way_structured(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_compare_folders(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_compare_folders(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_compare_registry(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_compare_registry(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_compare_tables(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_compare_tables(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_compare_images(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_compare_images(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_apply_archive_batch(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_apply_archive_batch(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_scan_hex_diff(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_scan_hex_diff(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_compare_semantic(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_compare_semantic(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_merge_three_way(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_merge_three_way(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_apply_unified_patch(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_apply_unified_patch(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_analyze_folder_insights(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_analyze_folder_insights(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_plan_folder_sync(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_plan_folder_sync(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

/// # Safety
/// `payload_json` must be a valid NUL-terminated UTF-8 C string pointer.
#[no_mangle]
pub unsafe extern "C" fn napi_extract_document_text(payload_json: *const c_char) -> *mut c_char {
    let out = match read_c_str_arg(payload_json) {
        Ok(s) => dispatch_extract_document_text(&s),
        Err(e) => encode_err(e),
    };
    into_c_string_ptr(out)
}

// ---------- ohos-rs #[napi] Native Module Bindings (enabled via `--features ohos-napi`) ----------

#[cfg(feature = "ohos-napi")]
pub mod ohos_bindings {
    use napi_derive_ohos::napi;

    #[napi]
    pub fn napi_diff_texts_ohos(payload_json: String) -> String {
        crate::dispatch_diff_texts(&payload_json)
    }

    #[napi]
    pub fn napi_merge_three_way_structured_ohos(payload_json: String) -> String {
        crate::dispatch_merge_three_way_structured(&payload_json)
    }

    #[napi]
    pub fn napi_compare_folders_ohos(payload_json: String) -> String {
        crate::dispatch_compare_folders(&payload_json)
    }

    #[napi]
    pub fn napi_compare_registry_ohos(payload_json: String) -> String {
        crate::dispatch_compare_registry(&payload_json)
    }

    #[napi]
    pub fn napi_compare_tables_ohos(payload_json: String) -> String {
        crate::dispatch_compare_tables(&payload_json)
    }

    #[napi]
    pub fn napi_compare_images_ohos(payload_json: String) -> String {
        crate::dispatch_compare_images(&payload_json)
    }

    #[napi]
    pub fn napi_apply_archive_batch_ohos(payload_json: String) -> String {
        crate::dispatch_apply_archive_batch(&payload_json)
    }

    #[napi]
    pub fn napi_scan_hex_diff_ohos(payload_json: String) -> String {
        crate::dispatch_scan_hex_diff(&payload_json)
    }

    #[napi]
    pub fn napi_compare_semantic_ohos(payload_json: String) -> String {
        crate::dispatch_compare_semantic(&payload_json)
    }

    #[napi]
    pub fn napi_merge_three_way_ohos(payload_json: String) -> String {
        crate::dispatch_merge_three_way(&payload_json)
    }

    #[napi]
    pub fn napi_apply_unified_patch_ohos(payload_json: String) -> String {
        crate::dispatch_apply_unified_patch(&payload_json)
    }

    #[napi]
    pub fn napi_analyze_folder_insights_ohos(payload_json: String) -> String {
        crate::dispatch_analyze_folder_insights(&payload_json)
    }

    #[napi]
    pub fn napi_plan_folder_sync_ohos(payload_json: String) -> String {
        crate::dispatch_plan_folder_sync(&payload_json)
    }

    #[napi]
    pub fn napi_extract_document_text_ohos(payload_json: String) -> String {
        crate::dispatch_extract_document_text(&payload_json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_and_structured_merge_roundtrip() {
        let diff_res = dispatch_diff_texts(r#"{"left":"a\nb","right":"a\nc"}"#);
        let diff_val: serde_json::Value = serde_json::from_str(&diff_res).unwrap();
        assert_eq!(diff_val["ok"], true);
        assert_eq!(diff_val["data"]["stats"]["changedLines"], 1);

        let merge_req = serde_json::json!({
            "base": "{\"a\":1,\"b\":2}",
            "left": "{\"b\":2,\"a\":10}",
            "right": "{\"a\":1,\"b\":20}",
            "format": "json"
        });
        let merge_res = dispatch_merge_three_way_structured(&merge_req.to_string());
        let merge_val: serde_json::Value = serde_json::from_str(&merge_res).unwrap();
        assert_eq!(merge_val["ok"], true);
        assert_eq!(merge_val["data"]["conflictCount"], 0);
        assert_eq!(merge_val["data"]["usedStructuredEngine"], true);
    }

    #[test]
    fn table_text_compare_roundtrip() {
        let req = serde_json::json!({
            "leftText": "k,v\n1,a\n2,b\n",
            "rightText": "k,v\n1,a\n2,c\n",
            "isJson": false
        });
        let res = dispatch_compare_tables(&req.to_string());
        let val: serde_json::Value = serde_json::from_str(&res).unwrap();
        assert_eq!(val["ok"], true);
        assert_eq!(val["data"]["stats"]["diffRows"], 1);
    }

    #[test]
    fn v112_semantic_three_way_merge_and_patch_roundtrips() {
        assert_eq!(cleardiff_napi_abi_version(), 112);

        let sem_req = serde_json::json!({
            "left": "function alpha() { return 1; }\n",
            "right": "function alpha() { return 2; }\nfunction beta() { return 3; }\n",
            "language": "javascript"
        });
        let sem_res = dispatch_compare_semantic(&sem_req.to_string());
        let sem_val: serde_json::Value = serde_json::from_str(&sem_res).unwrap();
        assert_eq!(sem_val["ok"], true);
        assert!(sem_val["data"]["summary"]["added"].as_u64().unwrap() >= 1);

        let merge_req = serde_json::json!({
            "base": "line 1\nline 2\nline 3\n",
            "left": "line 1 left\nline 2\nline 3\n",
            "right": "line 1\nline 2\nline 3 right\n"
        });
        let merge_res = dispatch_merge_three_way(&merge_req.to_string());
        let merge_val: serde_json::Value = serde_json::from_str(&merge_res).unwrap();
        assert_eq!(merge_val["ok"], true);
        assert_eq!(merge_val["data"]["conflictCount"], 0);
        assert!(merge_val["data"]["mergedText"]
            .as_str()
            .unwrap()
            .contains("line 1 left"));

        let patch_req = serde_json::json!({
            "original": "a\nb\nc\n",
            "patchText": "--- a/file.txt\n+++ b/file.txt\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n"
        });
        let patch_res = dispatch_apply_unified_patch(&patch_req.to_string());
        let patch_val: serde_json::Value = serde_json::from_str(&patch_res).unwrap();
        assert_eq!(patch_val["ok"], true);
        assert_eq!(patch_val["data"]["output"], "a\nB\nc\n");
        assert_eq!(patch_val["data"]["clean"], true);
    }
}
