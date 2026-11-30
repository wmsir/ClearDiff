pub mod merge;
pub mod report;
pub mod text;

pub use merge::{
    merge_three_way, MergeHunk, MergeHunkKind, MergeResolution, ThreeWayMergeResult,
};
pub use report::{export_text_diff_html, export_unified_patch};
pub use text::{
    compute_inline_spans, diff_texts, AlignedDiffRow, DiffAlgorithmKind, DiffHunkSummary,
    DiffRowKind, InlineSpan, TextDiffOptions, TextDiffResult, TextDiffStats, WhitespaceRule,
};
