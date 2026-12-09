//! Error codes that the tree baker reports to its callers and on the command line.

use std::fmt;

/// Stable code of a refused or failed bake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    InvalidSpec,
    BudgetExceeded,
    LimitExceeded,
    Io,
}

impl ErrorCode {
    /// The code as written in error output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidSpec => "INVALID_SPEC",
            Self::BudgetExceeded => "BUDGET_EXCEEDED",
            Self::LimitExceeded => "LIMIT_EXCEEDED",
            Self::Io => "IO",
        }
    }
}

/// A refused or failed bake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BakeError {
    pub code: ErrorCode,
    pub message: String,
}

impl BakeError {
    /// Malformed or out-of-range input.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::InvalidSpec,
            message: message.into(),
        }
    }

    /// A mesh over its triangle cap while the budget file enforces caps.
    pub fn budget(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::BudgetExceeded,
            message: message.into(),
        }
    }

    /// Input over a size limit.
    pub fn limit(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::LimitExceeded,
            message: message.into(),
        }
    }

    /// A file system failure.
    pub fn io(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::Io,
            message: message.into(),
        }
    }
}

impl fmt::Display for BakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for BakeError {}
