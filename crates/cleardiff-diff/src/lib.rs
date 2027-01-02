pub mod cross_format;
pub mod merge;
pub mod patch;
pub mod report;
pub mod semantic;
pub mod semantic_merge;
pub mod text;
pub mod transform;

pub use cross_format::{
    compare_cross_format_configs, detect_config_format, parse_config_value, render_canonical_json,
    ConfigValue, CrossFormatChangeKind, CrossFormatCompareResult, CrossFormatDiffEntry,
};
pub use merge::{
    apply_two_way_merge_choice, merge_three_way, merge_three_way_with_anchors,
    merge_three_way_with_options, merge_two_way_lines, render_two_way_merged_text,
    try_merge_line_word_level, MergeHunk, MergeHunkKind, MergeOptions, MergeRegexRule,
    MergeResolution, ThreeWayAlignmentAnchor, ThreeWayMergeOptions, ThreeWayMergeResult,
    TwoWayMergeChoice, TwoWayMergeHunk, TwoWayMergeHunkKind, TwoWayMergeResult,
};
pub use patch::{
    apply_patch_text, apply_patch_to_directory, apply_unified_patch, apply_unified_patch_with,
    build_patch_side_by_side_preview, parse_unified_patch, AppliedHunk, DirectoryPatchAction,
    DirectoryPatchFileStatus, DirectoryPatchResult, FilePatch, PatchApplyOptions, PatchApplyResult,
    PatchHunk, PatchLine, PatchLineKind, PatchParseError, PatchRejectReason, PatchVisualFile,
    PatchVisualHunk, PatchVisualPreview, PatchVisualRow, RejectedHunk, UnifiedPatch,
};
pub use report::{
    export_document_redline_html, export_document_redline_html_localized,
    export_document_redline_html_with_comments, export_text_diff_html,
    export_text_diff_html_localized, export_text_diff_html_with_comments,
    export_three_way_merge_html_localized, export_unified_patch, ReportReviewComment,
};
pub use semantic::{
    compare_semantic, extract_semantic_symbols, normalize_semantic_language, SemanticChangeKind,
    SemanticDiffEntry, SemanticDiffResult, SemanticDiffSummary, SemanticLineRange, SemanticSymbol,
    SemanticSymbolKind,
};
pub use semantic_merge::{
    detect_structured_format, merge_three_way_structured, StructuredFormat,
    StructuredMergeConflict, StructuredMergeResult,
};
pub use text::{
    compute_inline_spans, compute_line_detail_alignment, compute_word_inline_spans, diff_texts,
    normalize_grammar_elements, normalize_grammar_elements_stateful, AlignedDiffRow,
    DelimitedIgnoreRule, DiffAlgorithmKind, DiffHunkSummary, DiffRowKind, GrammarLexerState,
    InlineSpan, LineDetailAlignment, LineDetailByte, LineDetailChar, MovedBlock, ReplacementRule,
    TextDiffOptions, TextDiffResult, TextDiffStats, WhitespaceRule,
};
pub use transform::{
    dedupe_lines, format_ini, format_json, format_structured_text, format_toml, format_xml,
    format_xml_sorted_attrs, format_yaml, remove_blank_lines, replace_text_with_captures,
    reverse_lines, sort_lines, trim_trailing_whitespace, RegexReplaceResult,
};
