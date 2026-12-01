pub mod merge;
pub mod report;
pub mod text;
pub mod transform;

pub use merge::{
    merge_three_way, MergeHunk, MergeHunkKind, MergeResolution, ThreeWayMergeResult,
};
pub use report::{export_text_diff_html, export_unified_patch};
pub use text::{
    compute_inline_spans, compute_word_inline_spans, diff_texts, AlignedDiffRow,
    DiffAlgorithmKind, DiffHunkSummary, DiffRowKind, InlineSpan, TextDiffOptions, TextDiffResult,
    TextDiffStats, WhitespaceRule,
};
pub use transform::{
    format_json, format_structured_text, format_xml, sort_lines, trim_trailing_whitespace,
};
