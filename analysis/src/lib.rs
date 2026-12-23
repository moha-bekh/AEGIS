//! `aegis-analyze`: offline analysis of Phase 02 measurement files.
//!
//! Inputs: `aegis.taskwin/v1|v2` (BPF observer), `aegis.synth/v1` (synthetic workload
//! ground truth), `aegis.procstat/v1` (procfs sampler). See `docs/phase-02-analysis.md`
//! and, for the classifier replay/evaluation (ADR 0009), `docs/phase-03-eval.md`; for the
//! burst predictor evaluation (ADR 0011), `docs/phase-05-predeval.md`.

pub mod changepoints;
pub mod classeval;
pub mod classify;
pub mod cli;
pub mod crosscheck;
pub mod hist;
pub mod input;
pub mod learn;
pub mod learned_tree_gen;
pub mod predeval;
pub mod separation;
pub mod tasks;
pub mod util;
