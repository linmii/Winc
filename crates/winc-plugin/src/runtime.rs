//! Compile once on loading, execute on a worker with a fresh scope for every invocation.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rhai::grain::{Compiler, Program, Vm};
use rhai::{Dynamic, Engine, EvalAltResult, ImmutableString, Map, Scope};

use crate::Error;

pub(crate) type Resources = Arc<BTreeMap<String, ImmutableString>>;

/// Maximum UTF-8 bytes accepted or returned by one text transformation (64 MiB).
/// Count decoded text, rather than the source file's size in its original encoding.
pub const MAX_TEXT_BYTES: usize = 64 * 1024 * 1024;

/// Time budget for an operation, including all its selections (5 seconds plus 3 per input MiB).
/// Large text still runs with a finite deadline; cancellation is checked at VM checkpoints.
pub fn execution_timeout(bytes: usize) -> Duration {
    let mib = bytes.min(MAX_TEXT_BYTES).div_ceil(1024 * 1024) as u64;
    Duration::from_secs(5 + 3 * mib)
}

/// Immutable invocation data. Positions and document identities stay in the application.
#[derive(Debug, Clone)]
pub struct Input {
    /// Selected text, or the whole document when there is no selection.
    pub text: String,
    /// Document line ending: `\n`, `\r\n` or `\r`.
    pub line_ending: String,
    /// Command name declared in the plugin manifest.
    pub command: String,
}

fn engine(cancel: Arc<AtomicBool>, resources: Resources, bytes: usize) -> Engine {
    let mut engine = Engine::new();
    // Dictionary initialization needs a baseline; per-character scripts need budget that grows
    // with the input. Clamp both budgets even when this function is used without input validation.
    engine.set_max_operations(5_000_000 + 64 * bytes.min(MAX_TEXT_BYTES) as u64);
    engine.set_max_call_levels(32);
    engine.set_max_expr_depths(64, 32);
    engine.set_max_string_size(MAX_TEXT_BYTES);
    engine.set_max_array_size(200_000);
    engine.set_max_map_size(200_000);
    engine.set_max_variables(256);
    engine.disable_symbol("eval");
    // No filesystem, network, process or module resolver is exposed to scripts.
    engine.on_print(|_| {});
    engine.on_debug(|_, _, _| {});
    let started = Instant::now();
    let timeout = execution_timeout(bytes);
    // Resources are validated UTF-8 snapshots. Scripts never read arbitrary filesystem paths.
    engine.register_fn(
        "read_resource",
        move |name: ImmutableString| -> Result<ImmutableString, Box<EvalAltResult>> {
            resources
                .get(name.as_str())
                .cloned()
                .ok_or_else(|| format!("Undeclared plugin resource: {name}").into())
        },
    );
    engine.on_progress(move |_| {
        if cancel.load(Ordering::Relaxed) {
            Some(Dynamic::from("Plugin cancelled"))
        } else if started.elapsed() > timeout {
            Some(Dynamic::from("Plugin timed out"))
        } else {
            None
        }
    });
    engine
}

pub(crate) fn compile(source: &str) -> Result<Program<'static>, Error> {
    let engine = engine(Arc::default(), Arc::default(), 0);
    // Avoid constant-folding user expressions during loading; runtime limits govern execution.
    let mut engine = engine;
    engine.set_optimization_level(rhai::OptimizationLevel::None);
    let ast = engine.compile(source).map_err(|e| Error(e.to_string()))?;
    Ok(Compiler::new().compile(&ast))
}

pub(crate) fn execute(
    program: &Program,
    input: Input,
    options: &std::collections::BTreeMap<String, serde_json::Value>,
    cancel: Arc<AtomicBool>,
    resources: Resources,
) -> Result<String, Error> {
    if input.text.len() > MAX_TEXT_BYTES {
        return Err(Error(format!(
            "Plugin input is {} UTF-8 bytes; the limit is {} MiB",
            input.text.len(),
            MAX_TEXT_BYTES / (1024 * 1024)
        )));
    }
    let mut settings = Map::new();
    for (key, value) in options {
        let value = match value {
            serde_json::Value::Bool(value) => Dynamic::from(*value),
            serde_json::Value::String(value) => Dynamic::from(value.clone()),
            serde_json::Value::Number(value) => {
                value.as_i64().map(Dynamic::from).ok_or_else(|| {
                    Error("Plugin options must contain integers, strings or booleans".into())
                })?
            }
            _ => {
                return Err(Error(
                    "Plugin options must contain integers, strings or booleans".into(),
                ));
            }
        };
        settings.insert(key.into(), value);
    }
    let mut scope = Scope::new();
    let bytes = input.text.len();
    scope.push("text", input.text);
    scope.push_constant("line_ending", input.line_ending);
    scope.push_constant("command", input.command);
    scope.push_constant("options", settings);
    let engine = engine(cancel, resources, bytes);
    let value = Vm::new(&engine)
        .eval_with_scope(&mut scope, program)
        .map_err(|e| Error(e.to_string()))?;
    let result = value
        .try_cast::<ImmutableString>()
        .ok_or_else(|| Error("A text plugin must return a string".into()))?;
    if result.len() > MAX_TEXT_BYTES {
        return Err(Error(format!(
            "Plugin output is {} UTF-8 bytes; the limit is {} MiB",
            result.len(),
            MAX_TEXT_BYTES / (1024 * 1024)
        )));
    }
    Ok(result.to_string())
}
