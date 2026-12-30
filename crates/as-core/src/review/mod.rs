//! A review of an agent's changes by another CLI, which may read the project and nothing else.
//! The diff comes from `git::review_diff`, the process is a headless run.

mod invocation;
mod output;
mod prompt;
mod types;

pub use invocation::{Invocation, invocation};
pub use output::{Answer, NO_ANSWER, parse_report, read_answer};
pub use prompt::{label, prompt};
pub use types::*;
