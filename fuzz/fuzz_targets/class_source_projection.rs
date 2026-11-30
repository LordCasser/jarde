#![no_main]

//! Bounded S5 class-level recovery & projection fuzz entry (`tasks.md` 6.8 / A5.3–A5.4).
//!
//! Treats the entire fuzz input as a class or JAR artifact, derives a target class definition
//! from the bytes themselves, and drives `Engine::class_source_with_evidence` across fixed
//! evidence modes (`essential`, `SourceMap`, `all`) and input-seeded tight stop budgets
//! (`OutputBytes`, `IrItems`, `MethodBodies`, `Cancelled` / `ElapsedMillis`). Never compiles
//! or executes mutated targets.

use jarde_fuzz::exercise_class_source_projection;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    exercise_class_source_projection(data, |_, _, _| {});
});
