//! What the runtime lets a mod change about a run: the whole of a player's run (`set_run_hook`), with a second VM per
//! player to run on (`Vms::Shadow`), and what each eval and Function source of a run meets (`CodegenHook`).
//! `mods/anti-eval` uses all three.
//!
//! A mod sets these from its `register`, which runs once per server process for the mods that world enables.

use crate::natives_world::WorldAccess;
use crate::{host, Runtime};
use engine::runner::{RunInput, RunJob, RunOutput};
use engine::world::{UserIdx, World};
use std::sync::OnceLock;

/// What a `CodegenHook` decides for one source.
pub enum CodegenVerdict {
    Allow,
    /// V8 throws an EvalError.
    Deny,
    /// V8 compiles this in its place. `Function` and its async and generator kinds take only a function literal.
    Replace(&'static str),
}

/// Asked for each eval and Function source of one run, with the source (lone surrogates lost), after the size cap
/// (ENV-CODEGEN) passed it. It runs on the run's thread and no JS of this VM runs while it does, so it may take its time:
/// wait for another thread, or run another VM there. It may borrow from the caller of `Runner::run`, which drops it
/// before returning.
pub type CodegenHook<'h> = Box<dyn FnMut(&str) -> CodegenVerdict + 'h>;

/// Which of a player's VMs a run uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vms {
    /// The player's own VM, whose runs everything else (CPU, resets, memory stats) is about.
    Players,
    /// A second VM per player for a mod to run on, never billed and left out of the heap totals. It lives apart from the
    /// player's own: made by its first run, reset by its own runs' errors, a code change, idle eviction or a world reset,
    /// never because the player's own VM was. What a run on it returns is the mod's to keep or drop.
    Shadow,
}

/// Runs prepared inputs on the calling thread for a run hook.
pub struct Runner<'a> {
    rt: &'a Runtime,
    world: &'a dyn WorldAccess,
}

impl<'a> Runner<'a> {
    pub(crate) fn new(rt: &'a Runtime, world: &'a dyn WorldAccess) -> Runner<'a> {
        Runner { rt, world }
    }

    pub fn world(&self) -> &'a dyn WorldAccess {
        self.world
    }

    /// The runtime, for a runner of its own on another thread (`Runtime::runner`).
    pub fn runtime(&self) -> &'a Runtime {
        self.rt
    }

    /// One run of `input` on the user's VM of `vms` (created or reset as needed), `codegen` deciding every eval and
    /// Function source.
    pub fn run(&self, input: RunInput, vms: Vms, codegen: Option<CodegenHook<'_>>) -> RunOutput {
        // SAFETY: only the lifetime is erased. The hook lives in the run context, which `run_in` drops before it
        // returns, so it never outlives what it borrows.
        let codegen = codegen.map(|h| unsafe { std::mem::transmute::<CodegenHook<'_>, CodegenHook<'static>>(h) });
        host::run_in(self.rt, self.world, input, self.rt.vm_map(vms), codegen)
    }

    /// Whether the user has a VM of `vms` now; without one, the next run there boots one.
    pub fn has_vm(&self, user: UserIdx, vms: Vms) -> bool {
        self.rt.vm_map(vms).lock().unwrap_or_else(|e| e.into_inner()).contains_key(&user)
    }

    /// Disposes the user's VM of `vms`, if any.
    pub fn drop_vm(&self, user: UserIdx, vms: Vms) {
        let vm = self.rt.vm_map(vms).lock().unwrap_or_else(|e| e.into_inner()).remove(&user);
        vm.into_iter().for_each(host::dispose);
    }
}

/// Runs one job in place of the runtime: `input` is `engine::runner::build_input` of `job`, and the hook returns what the
/// player's run returns, normally `runner.run(input, Vms::Players, …)`.
pub type RunHook = fn(runner: &Runner, w: &World, job: &RunJob, input: RunInput) -> RunOutput;

static RUN_HOOK: OnceLock<RunHook> = OnceLock::new();

/// Puts `hook` in place of the runtime's own run for every player. The first call decides; a later one returns false.
pub fn set_run_hook(hook: RunHook) -> bool {
    RUN_HOOK.set(hook).is_ok()
}

pub(crate) fn run_hook() -> Option<RunHook> {
    RUN_HOOK.get().copied()
}
