use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("输入参数无效: {0}")]
    InvalidInput(String),

    #[error("权限受限: {0}")]
    PermissionDenied(String),

    #[error("文件或目录不存在: {0}")]
    NotFound(String),

    #[error("文件过大: {0}")]
    FileTooLarge(String),

    #[error("格式解析失败: {0}")]
    ParseError(String),

    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    #[error("序列化错误: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("内部错误: {0}")]
    Internal(String),

    #[error("不支持的操作: {0}")]
    Unsupported(String),

    #[error("[CLEARDIFF_CANCELLED] 操作已取消 / Operation cancelled")]
    Cancelled,
}

pub type CoreResult<T> = Result<T, CoreError>;
