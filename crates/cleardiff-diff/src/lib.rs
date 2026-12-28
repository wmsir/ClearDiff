pub mod merge;
pub mod patch;
pub mod report;
pub mod semantic;
pub mod text;
pub mod transform;

pub use merge::{
    merge_three_way, merge_three_way_with_options, MergeHunk, MergeHunkKind, MergeOptions,
    MergeResolution, ThreeWayMergeResult,
};
pub use patch::{
    apply_patch_text, apply_patch_to_directory, apply_unified_patch, apply_unified_patch_with,
    parse_unified_patch, AppliedHunk, DirectoryPatchAction, DirectoryPatchFileStatus,
    DirectoryPatchResult, FilePatch, PatchApplyOptions, PatchApplyResult, PatchHunk, PatchLine,
    PatchLineKind, PatchParseError, PatchRejectReason, RejectedHunk, UnifiedPatch,
};
pub use report::{
    export_text_diff_html, export_text_diff_html_localized,
    export_three_way_merge_html_localized, export_unified_patch,
};
pub use semantic::{
    compare_semantic, extract_semantic_symbols, normalize_semantic_language, SemanticChangeKind,
    SemanticDiffEntry, SemanticDiffResult, SemanticDiffSummary, SemanticLineRange, SemanticSymbol,
    SemanticSymbolKind,
};
pub use text::{
    compute_inline_spans, compute_word_inline_spans, diff_texts, AlignedDiffRow, DiffAlgorithmKind,
    DiffHunkSummary, DiffRowKind, InlineSpan, MovedBlock, ReplacementRule, TextDiffOptions,
    TextDiffResult, TextDiffStats, WhitespaceRule,
};
pub use transform::{
    format_ini, format_json, format_structured_text, format_toml, format_xml,
    format_xml_sorted_attrs, format_yaml, remove_blank_lines, reverse_lines, sort_lines,
    trim_trailing_whitespace,
};
