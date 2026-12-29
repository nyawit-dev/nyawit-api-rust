//! Sandbox limits enforced by the interpreter.
//!
//! A value of `0` in a field disables that limit, except for
//! `max_call_depth`, which stays hard-capped internally to protect the
//! host process stack. The defaults are conservative and suit short
//! pre-request/test scripts.

/// Resource limits for one [`crate::Engine::run`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum number of steps. One step is roughly one statement or one
    /// expression evaluation; loops and function calls count too.
    pub max_steps: u64,
    /// Wall-clock time limit in milliseconds, checked periodically while running.
    pub timeout_ms: u64,
    /// Cumulative estimate of string/list/map allocations, in bytes. This
    /// is a conservative estimate (freed allocations still count), not a
    /// measurement of actual process memory.
    pub max_memory_bytes: usize,
    /// Maximum user-function call depth (recursion).
    pub max_call_depth: usize,
    /// Maximum length of a single string, in bytes.
    pub max_string_len: usize,
    /// Maximum number of elements in a single list or map.
    pub max_collection_len: usize,
    /// Maximum script source size in bytes; checked before the
    /// lexer/parser run.
    pub max_source_bytes: usize,
    /// Maximum nesting depth of a single list/map value (globals,
    /// builtin/host results, literals, concatenation results). Exceeding
    /// it is a limit error, not unbounded recursion when the value is
    /// displayed, serialized, or dropped.
    pub max_value_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_steps: 1_000_000,
            timeout_ms: 5_000,
            max_memory_bytes: 16 * 1024 * 1024,
            max_call_depth: 128,
            max_string_len: 1_000_000,
            max_collection_len: 100_000,
            max_source_bytes: 1_000_000,
            max_value_depth: 100,
        }
    }
}

impl Limits {
    /// Loose limits for interactive/test use, still bounded.
    pub fn relaxed() -> Self {
        Self {
            max_steps: 100_000_000,
            timeout_ms: 60_000,
            max_memory_bytes: 256 * 1024 * 1024,
            max_call_depth: 512,
            max_string_len: 16 * 1024 * 1024,
            max_collection_len: 1_000_000,
            max_source_bytes: 16 * 1024 * 1024,
            max_value_depth: 256,
        }
    }
}
